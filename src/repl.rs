// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @F49 — REPL (interactive sessions)

//! Interactive REPL and debugger session.
//!
//! Holds a parser with the stdlib loaded plus the accumulated session
//! statements.  Each [`ReplSession::eval`] appends the input to one shared
//! function scope and runs it, so a variable bound in one input is visible to
//! the next (`x = 1` then `x + 1` sees `x`).
//!
//! Each binding's right-hand side is evaluated once and snapshotted into the
//! session store so observing a bound variable reads the stored value directly
//! rather than re-running earlier statements with side effects.

use crate::data::{DefType, STD_SOURCE, Type};
#[cfg(not(target_arch = "wasm32"))]
use crate::database::Parts;
use crate::diagnostics::{DiagEntry, Level};
use crate::interp::compile;
use crate::interp::introspect::{Options, Section};
use crate::interp::state::State;
use crate::parser::Parser;
use crate::type_schema::StoreTypeOf;
#[cfg(not(target_arch = "wasm32"))]
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, Write};
use std::panic::AssertUnwindSafe;
use std::path::Path;

/// Initial word size of the session store.  It grows on demand like any store;
/// this only sets how much room the first few bindings get without a realloc.
const SESSION_STORE_WORDS: u32 = 1024;

/// Resume-image header: a magic so a foreign file is refused, and a format
/// version so an older image is refused rather than misread.
const SESSION_IMAGE_MAGIC: &[u8; 8] = b"LOFTSES1";
const SESSION_IMAGE_VERSION: u32 = 1;

/// Outcome of loading a resume image.  Every non-`Loaded` variant means the
/// session was left **untouched**, so the caller falls back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageLoad {
    /// The image was accepted; the session now holds its store-resident values.
    Loaded,
    /// No image file at that path — a first run.
    Missing,
    /// Not a session image, a different format version, truncated, or a store
    /// arena `Store::from_bytes` refused as structurally invalid.
    Malformed,
    /// A valid image from a build whose STORAGE LAYOUT differs (a changed struct,
    /// a different loft build, another endianness), or one referencing a type this
    /// session has not defined.  The values cannot be read as they were written,
    /// so they are refused rather than misread.
    SchemaMismatch,
}

/// Encode a [`SessionShape`] as two bytes for the resume image.
fn shape_tags(shape: SessionShape) -> (u8, u8) {
    match shape {
        SessionShape::Heap => (0, 0),
        SessionShape::TextInVector => (1, 0),
        SessionShape::Scalar(k) => (
            2,
            match k {
                ScalarKind::Integer => 0,
                ScalarKind::Float => 1,
                ScalarKind::Single => 2,
                ScalarKind::Boolean => 3,
                ScalarKind::Character => 4,
                ScalarKind::Text => 5,
                ScalarKind::SimpleEnum => 6,
            },
        ),
    }
}

/// Inverse of [`shape_tags`]; `None` on an unknown tag (a malformed image).
fn shape_from_tags(tag: u8, kind: u8) -> Option<SessionShape> {
    Some(match tag {
        0 => SessionShape::Heap,
        1 => SessionShape::TextInVector,
        2 => SessionShape::Scalar(match kind {
            0 => ScalarKind::Integer,
            1 => ScalarKind::Float,
            2 => ScalarKind::Single,
            3 => ScalarKind::Boolean,
            4 => ScalarKind::Character,
            5 => ScalarKind::Text,
            6 => ScalarKind::SimpleEnum,
            _ => return None,
        }),
        _ => return None,
    })
}

/// Whether a fresh session starts with store-backed observing on.
///
/// Enabled by default: observing a store-resident binding reads the session
/// store instead of replaying the accumulated body.  `LOFT_NO_STORE_OBSERVE`
/// opts out, matching the repo's default-on `LOFT_NO_*` family.
///
/// What a session prints is byte-identical either way: the store serves both
/// renderings (display and own-format), as verified by
/// `a_real_repl_session_prints_identically_with_the_flip`.
fn store_observe_default() -> bool {
    std::env::var("LOFT_NO_STORE_OBSERVE").is_err()
}

/// Path to the auto-resume session file (`~/.loft_session`), or `None` if the
/// home directory can't be located.  Shared by the interactive driver (which
/// replays it on launch and appends new state-changing inputs to it) and the
/// `--fresh` flag in `main` (which clears it).
pub fn session_file_path() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| h.join(".loft_session"))
}

/// Run the interactive `loft>` REPL.
///
/// Reads inputs (one statement per line, multi-line accumulated on
/// [`Eval::NeedMore`]) and writes the prompt, messages, and parse errors to
/// `chrome` (stderr in the CLI).  Evaluated **results** are printed by the
/// program itself to process stdout, so a terminal sees them and a piped caller
/// can capture them.  Returns when input reaches EOF or the user types `:quit`.
///
/// When the process's stdin is an interactive terminal, input is read through a
/// line editor (arrow-key history, in-line editing) and `input` is ignored.
/// Otherwise — a pipe, a file, a test harness, or a wasm build — input is read
/// plainly from `input`, so captured/piped output is byte-for-byte unchanged.
///
/// A runtime panic (failed `assert`, overflow) is caught — execution runs on a
/// throwaway clone of the database, so the session survives; the loop reports it
/// and continues.
///
/// # Errors
/// Returns an I/O error from loading the stdlib or writing to `chrome`.
pub fn run_repl<R: BufRead, W: Write>(
    ctx: &ResolutionContext,
    input: R,
    chrome: &mut W,
) -> std::io::Result<()> {
    let mut session = ReplSession::open(ctx)?;
    // The REPL is the interactive debugger surface: a breakpoint hit suspends
    // into the paused sub-mode (inspect / edit / step), rather than the
    // record-and-continue mode programmatic callers use.
    session.debug_stepping(true);
    writeln!(chrome, "loft REPL — :help for commands, :quit to exit")?;
    // A runtime error inside `eval` is caught below and reported cleanly; the CLI keeps
    // Rust's raw "thread panicked at …" report out of the way (`crash_report::quiet_panics`).
    run_loop(ctx, &mut session, input, chrome)
}

/// Run the **file-run debugger** (`loft debug prog.loft:42`).  Loads `file`
/// (parsed under its real path, so breakpoints address it by `file:line`), breaks at
/// `file:line`, auto-runs `main()` to the breakpoint, then drops into the interactive
/// `(dbg)` prompt — the same paused engine as the REPL, reading the rest from `input`.
///
/// Reports cleanly and returns without entering the loop when `file` can't be
/// read/parsed, has no `main()`, or `line` carries no breakable code (hinting the
/// breakable lines).
///
/// `lib_dirs` are the `--lib` import paths, so the debugged file resolves `use`
/// imports identically to a normal run.
///
/// # Errors
/// Returns an I/O error from the input/output streams.
pub fn run_file_debug<R: BufRead, W: Write>(
    stdlib_dir: &str,
    lib_dirs: &[String],
    file: &str,
    line: u32,
    input: R,
    chrome: &mut W,
) -> std::io::Result<()> {
    run_file_debug_as(stdlib_dir, lib_dirs, file, line, false, input, chrome)
}

/// [`run_file_debug`], with the program's own functions compiled when `native`
/// (`loft debug --native`).
///
/// # Errors
/// As [`run_file_debug`].
pub fn run_file_debug_as<R: BufRead, W: Write>(
    stdlib_dir: &str,
    lib_dirs: &[String],
    file: &str,
    line: u32,
    native: bool,
    input: R,
    chrome: &mut W,
) -> std::io::Result<()> {
    let ctx = ResolutionContext {
        stdlib_dir: stdlib_dir.to_string(),
        lib_dirs: lib_dirs.to_vec(),
    };
    let mut session = ReplSession::open(&ctx)?;
    session.set_native_program(native);
    match session.load_program(file) {
        Ok(Ok(())) => {}
        Ok(Err(diags)) => {
            for d in diags {
                writeln!(chrome, "{}", d.to_string_compact())?;
            }
            return Ok(());
        }
        Err(e) => {
            writeln!(chrome, "cannot read {file}: {e}")?;
            return Ok(());
        }
    }
    if !session.defines_function("main") {
        writeln!(chrome, "{file} has no `main()` to run under the debugger")?;
        return Ok(());
    }
    // Validate the line is breakable *before* arming, else hint the breakable lines.
    let breakable = session.breakable_lines_in_file(file);
    if !breakable.contains(&line) {
        if breakable.is_empty() {
            writeln!(chrome, "no breakable code found in {file}")?;
        } else {
            writeln!(
                chrome,
                "no breakable code at {file}:{line}. Breakable lines: {}",
                breakable
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
        }
        return Ok(());
    }
    session.debug_stepping(true);
    session.add_file_breakpoint(file, line);
    // A resumed-run panic is caught + reported below; the CLI keeps the raw report out of
    // the way (`crash_report::quiet_panics`).
    let _ = writeln!(
        chrome,
        "loft debugger — break at {file}:{line}.  :help for commands, :continue to run, :quit to exit"
    );
    // Auto-run the entry to the breakpoint, then hand off to the interactive loop.
    let mut pending = String::new();
    match process_line("main()", &mut session, &mut pending, &ctx, None, chrome) {
        Ok(_) => {
            if !session.is_debugging() {
                let _ = writeln!(
                    chrome,
                    "program finished without stopping at {file}:{line} (was the line reached?)"
                );
            }
            run_loop(&ctx, &mut session, input, chrome)
        }
        Err(e) => Err(e),
    }
}

/// Pick the input driver: the interactive line editor when stdin is a terminal,
/// the plain reader otherwise.  wasm has no line editor, so it always reads
/// plainly.
#[cfg(not(target_arch = "wasm32"))]
fn run_loop<R: BufRead, W: Write>(
    ctx: &ResolutionContext,
    session: &mut ReplSession,
    input: R,
    chrome: &mut W,
) -> std::io::Result<()> {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() {
        run_interactive(ctx, session, chrome)
    } else {
        run_piped(ctx, session, input, chrome)
    }
}

/// wasm32 has no terminal, so there is only the piped path.  Kept in step with the
/// host `run_loop` above: both take the [`ResolutionContext`], and a signature change
/// here does not surface in a host `cargo clippy` — only the wasm32 build compiles this
/// arm, which is what `make check-wasm-threads` and the suite's wasm32 rlib step cover.
#[cfg(target_arch = "wasm32")]
fn run_loop<R: BufRead, W: Write>(
    ctx: &ResolutionContext,
    session: &mut ReplSession,
    input: R,
    chrome: &mut W,
) -> std::io::Result<()> {
    run_piped(ctx, session, input, chrome)
}

/// The continuation-aware prompt: the `(dbg)` prompt while suspended at a
/// breakpoint, the dotted prompt while a multi-line statement is still open,
/// the primary prompt otherwise.
fn prompt(pending: &str, debugging: bool) -> &'static str {
    if !pending.is_empty() {
        "..... > "
    } else if debugging {
        "(dbg) "
    } else {
        "loft> "
    }
}

/// Read input plainly from `input`, one line at a time.  Used for pipes, files,
/// test harnesses, and wasm — anywhere there is no interactive terminal — so the
/// captured output stays stable.
fn run_piped<R: BufRead, W: Write>(
    ctx: &ResolutionContext,
    session: &mut ReplSession,
    mut input: R,
    chrome: &mut W,
) -> std::io::Result<()> {
    let mut pending = String::new();
    let mut line = String::new();
    loop {
        write!(chrome, "{}", prompt(&pending, session.is_debugging()))?;
        chrome.flush()?;
        line.clear();
        if input.read_line(&mut line)? == 0 {
            break; // EOF
        }
        // No session path: a piped/file/test run never persists or resumes.
        if process_line(line.trim_end(), session, &mut pending, ctx, None, chrome)? {
            break; // :quit
        }
    }
    Ok(())
}

/// True when `s` is a plain identifier (`[A-Za-z_][A-Za-z0-9_]*`).  Keeps
/// synthetic definition names (`main_vector<…>`, `__tuple<…>`) out of the
/// completion list.
#[cfg(not(target_arch = "wasm32"))]
fn is_plain_ident(s: &str) -> bool {
    let mut cs = s.chars();
    cs.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// The set of maximal identifier tokens (`[A-Za-z_][A-Za-z0-9_]*`) in `expr` — the names a debug
/// eval expression could bind to a frame local. Over-inclusive is harmless (an extra
/// name matches no local); it must not MISS a referenced name (that would leave it unbound → a clean
/// eval failure, never a wrong value). Field/method names after `.` are included too — they just do
/// not match a local. Does not exclude keywords; a keyword never names a frame local.
fn expr_idents(expr: &str) -> std::collections::HashSet<&str> {
    let mut out = std::collections::HashSet::new();
    let b = expr.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.insert(&expr[s..i]);
        } else {
            i += 1;
        }
    }
    out
}

/// Can `input` change a variable it names?  An assignment operator (`=`, `+=`, `<<=`, … but
/// not `==`, `!=`, `<=` or `>=`) or a call — a `&` parameter and a method's `self` write
/// through.  Over-inclusive is harmless: an input that changed nothing re-binds nothing
/// (loft#1853).
fn may_write(input: &str) -> bool {
    let b = input.as_bytes();
    (0..b.len()).any(|i| match b[i] {
        b'(' => true,
        b'=' => {
            let prev = if i > 0 { b[i - 1] } else { b' ' };
            let shift = i > 1 && matches!((b[i - 2], prev), (b'<', b'<') | (b'>', b'>'));
            b.get(i + 1) != Some(&b'=') && (shift || !matches!(prev, b'=' | b'!' | b'<' | b'>'))
        }
        _ => false,
    })
}

/// Does `input` visibly write `var`: an assignment to it (`v = …`, `v += …`), a method call
/// on it (`v.clear()`), or a write into it (`v[k] = …`, `v.f = …`)?  The fallback test for a
/// value with no literal form, where the before and after cannot be compared (loft#1853).
fn writes_var(input: &str, var: &str) -> bool {
    let b = input.as_bytes();
    let mut from = 0;
    while let Some(off) = input[from..].find(var) {
        let at = from + off;
        from = at + var.len();
        let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        if (at > 0 && (ident(b[at - 1]) || b[at - 1] == b'.'))
            || b.get(from).is_some_and(|&c| ident(c))
        {
            continue;
        }
        let rest = input[from..].trim_start();
        if rest.starts_with('.') || rest.starts_with('[') || may_write_head(rest) {
            return true;
        }
    }
    false
}

/// Does `rest` begin with an assignment operator (`=`, `+=`, `<<=`, …, not `==`)?
fn may_write_head(rest: &str) -> bool {
    let op = rest.split_once('=').map_or("", |(head, _)| head);
    !rest.starts_with("==")
        && rest.contains('=')
        && op.len() <= 2
        && op.chars().all(|c| "+-*/%&|^<>".contains(c))
        && !matches!(op, "<" | ">" | "!")
        && rest.as_bytes().get(op.len() + 1) != Some(&b'=')
}

/// True when `method` is a member a user can call as `recv.method(...)`: a plain
/// identifier that is neither a compiler-internal (`__…`) nor an operator
/// overload — operator methods register as `Op<Name>` (`Op` + an uppercase
/// letter) and are invoked through the operator, not by name.
#[cfg(not(target_arch = "wasm32"))]
fn is_callable_method(method: &str) -> bool {
    is_plain_ident(method)
        && !method.starts_with("__")
        && !(method.len() > 2
            && method.starts_with("Op")
            && method.as_bytes()[2].is_ascii_uppercase())
}

/// The methods defined on the type named `type_name`, each rendered with a
/// trailing `(` so completion shows it is callable (and the cursor lands inside
/// the call).  Methods register under the length-prefixed name
/// `t_<len><type_name>_<method>` — the same `Type::name` the receiver resolves
/// to — so one `strip_prefix` recovers exactly this type's methods, for structs,
/// text, vectors, and every base type alike.
#[cfg(not(target_arch = "wasm32"))]
fn methods_for_type(data: &crate::data::Data, type_name: &str) -> Vec<String> {
    let prefix = format!("t_{}{type_name}_", type_name.len());
    let mut out = Vec::new();
    for d in 0..data.definitions() {
        let def = data.def(d);
        if def.def_type == DefType::Function
            && let Some(method) = def.name.strip_prefix(&prefix)
            && is_callable_method(method)
        {
            out.push(format!("{method}("));
        }
    }
    out
}

/// The registry index already on this machine, verified — never fetched.
#[cfg(feature = "registry")]
fn cached_index() -> Result<crate::registry_index::RegistryIndex, String> {
    crate::install::cached_index()
}

/// What `:libs` and `:api` say in a loft built without the package registry.
#[cfg(not(feature = "registry"))]
const NO_REGISTRY: &str = "this loft is built without the package registry";

/// `:doc <entry> run` — run a catalogue entry's example in a SCRATCH session: the
/// example defines its own `struct`s and `fn`s, which would collide with the user's names in
/// theirs.  The example is the one `tests/docs/features/<tag>.loft` runs, so it is known to.
fn run_example<W: Write>(
    ctx: &ResolutionContext,
    query: &str,
    chrome: &mut W,
) -> std::io::Result<()> {
    let entries = crate::repl_doc::find_entries(query);
    let [entry] = entries.as_slice() else {
        writeln!(
            chrome,
            "`{query}` names {} catalogue entries — name one by its tag (`:doc @F2 run`)",
            entries.len()
        )?;
        return Ok(());
    };
    let Some(example) = entry.example() else {
        writeln!(chrome, "@{} has no example to run", entry.tag)?;
        return Ok(());
    };
    let mut scratch = ReplSession::open(ctx)?;
    if let Err(diags) = scratch.load_program_str(&example, &format!("@{}", entry.tag)) {
        for d in diags {
            writeln!(chrome, "{}", d.to_string_compact())?;
        }
        return Ok(());
    }
    if let Eval::Error(diags) = scratch.eval("main()") {
        for d in diags {
            writeln!(chrome, "{}", d.to_string_compact())?;
        }
    }
    Ok(())
}

/// The `:`-commands Tab completion offers when the line starts with `:`.
#[cfg(not(target_arch = "wasm32"))]
const REPL_COMMANDS: [&str; 14] = [
    "quit", "help", "reset", "fns", "vars", "type", "break", "bytecode", "slots", "features",
    "libs", "api", "ops", "doc",
];

/// The completion model the live completer matches against, rebuilt by the
/// interactive loop after each input.  `names` are the bare identifiers
/// (globals + session variables); `members` maps a dotted receiver — a
/// struct-typed variable to its field names, or an enum *type* name to its
/// variant names — to the candidates valid after `receiver.`.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub struct CompletionModel {
    /// Bare-identifier candidates: globals (user + stdlib fns, type names) and
    /// the variables bound this session.  Sorted + deduped.
    pub names: Vec<String>,
    /// Dotted-access candidates keyed by receiver token: a struct variable → its
    /// field names; an enum type name → its variant names.  Each list sorted.
    pub members: HashMap<String, Vec<String>>,
}

/// The trailing identifier of `s` (`"1 + p"` → `"p"`), or `None` when `s` does
/// not end in an identifier character (`"arr[0]"` → `None`).  Reads the receiver
/// token immediately before a `.`.
#[cfg(not(target_arch = "wasm32"))]
fn trailing_ident(s: &str) -> Option<&str> {
    let start = s
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
        .last()
        .map_or(s.len(), |(i, _)| i);
    let id = &s[start..];
    (!id.is_empty()).then_some(id)
}

/// Pure completion logic, shared by the live completer and its unit tests.
/// Given the `model` and the cursor at byte `pos` in `line`, returns the offset
/// where the replaced word starts and the matching candidates.  Three contexts,
/// in priority order:
///
/// - a leading `:word` → [`REPL_COMMANDS`];
/// - `receiver.partial` (the cursor sits past a `.`) → **only** that receiver's
///   `members`, never the global list — an unresolved receiver (`foo.`,
///   `arr[0].`) yields nothing rather than leaking globals after the dot;
/// - otherwise a bare identifier prefix → `model.names`.  An empty *bare* prefix
///   yields nothing (a stray Tab never dumps the whole list), but an empty
///   prefix right after `receiver.` lists all of that receiver's members.
#[cfg(not(target_arch = "wasm32"))]
fn complete_word(model: &CompletionModel, line: &str, pos: usize) -> (usize, Vec<String>) {
    let head = &line[..pos];
    // `:command` — only while the cursor is still inside the leading `:word`.
    if let Some(after) = head.strip_prefix(':')
        && !after.contains(char::is_whitespace)
    {
        let out = REPL_COMMANDS
            .iter()
            .filter(|c| c.starts_with(after))
            .map(|c| (*c).to_string())
            .collect();
        return (1, out);
    }
    // Identifier under the cursor: walk back over identifier characters.
    let start = head
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
        .last()
        .map_or(pos, |(i, _)| i);
    let prefix = &head[start..];
    // Dotted member access: once the cursor is past a `.`, only this receiver's
    // members are valid candidates — never the global identifier list.
    if let Some(stem) = head[..start].strip_suffix('.') {
        let out = trailing_ident(stem)
            .and_then(|recv| model.members.get(recv))
            .map(|ms| {
                ms.iter()
                    .filter(|m| m.starts_with(prefix))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        return (start, out);
    }
    if prefix.is_empty() {
        return (start, Vec::new());
    }
    let out = model
        .names
        .iter()
        .filter(|n| n.starts_with(prefix))
        .cloned()
        .collect();
    (start, out)
}

/// rustyline glue: completes loft identifiers and `:`-commands from the live
/// session.  `names` is refreshed by the interactive loop after each input.
/// Hinting, highlighting, and validation use rustyline's defaults.
#[cfg(not(target_arch = "wasm32"))]
struct ReplHelper {
    model: CompletionModel,
}

#[cfg(not(target_arch = "wasm32"))]
impl rustyline::completion::Completer for ReplHelper {
    type Candidate = String;
    fn complete(
        &self,
        line: &str,
        pos: usize,
        _ctx: &rustyline::Context<'_>,
    ) -> rustyline::Result<(usize, Vec<String>)> {
        Ok(complete_word(&self.model, line, pos))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl rustyline::hint::Hinter for ReplHelper {
    type Hint = String;
}
#[cfg(not(target_arch = "wasm32"))]
impl rustyline::highlight::Highlighter for ReplHelper {}
#[cfg(not(target_arch = "wasm32"))]
impl rustyline::validate::Validator for ReplHelper {}
#[cfg(not(target_arch = "wasm32"))]
impl rustyline::Helper for ReplHelper {}

/// Read input through a line editor (arrow-key history, in-line editing, and Tab
/// completion of session identifiers + `:`-commands).  The editor owns the
/// prompt and reads the terminal directly, so the plain `input` reader is not
/// used here.  History persists to `~/.loft_history` across sessions
/// (best-effort — a failure to load or save is ignored).  Ctrl-C cancels the
/// statement in progress; Ctrl-D at an empty prompt quits.
#[cfg(not(target_arch = "wasm32"))]
fn run_interactive<W: Write>(
    ctx: &ResolutionContext,
    session: &mut ReplSession,
    chrome: &mut W,
) -> std::io::Result<()> {
    use rustyline::error::ReadlineError;
    // `List` shows all candidates on an ambiguous Tab rather than cycling.
    let config = rustyline::Config::builder()
        .completion_type(rustyline::CompletionType::List)
        .build();
    let mut rl: rustyline::Editor<ReplHelper, rustyline::history::DefaultHistory> =
        match rustyline::Editor::with_config(config) {
            Ok(rl) => rl,
            // No usable terminal after all — fall back to the plain reader.
            Err(_) => return run_piped(ctx, session, std::io::stdin().lock(), chrome),
        };
    rl.set_helper(Some(ReplHelper {
        model: CompletionModel::default(),
    }));
    let history = dirs::home_dir().map(|h| h.join(".loft_history"));
    if let Some(path) = &history {
        let _ = rl.load_history(path);
    }
    // Auto-resume: replay the previous session, then append new state-changing
    // inputs to the same file.  Interactive-only — `run_piped` (pipes, files,
    // tests, wasm) never touches it, so captured output stays deterministic.
    let session_path = session_file_path();
    if let Some(path) = &session_path {
        let stats = session.resume_from(path);
        if stats.restored > 0 {
            let skipped = if stats.skipped > 0 {
                format!(" ({} skipped)", stats.skipped)
            } else {
                String::new()
            };
            writeln!(
                chrome,
                "restored {} statement(s) from last session{skipped}",
                stats.restored
            )?;
        }
        let _ = session.enable_persistence(path);
    }
    // Seed Tab completion with whatever resume restored, then keep it current.
    if let Some(h) = rl.helper_mut() {
        h.model = session.completion_model();
    }
    let mut pending = String::new();
    loop {
        match rl.readline(prompt(&pending, session.is_debugging())) {
            Ok(line) => {
                let _ = rl.add_history_entry(line.as_str());
                let quit = process_line(
                    line.trim_end(),
                    session,
                    &mut pending,
                    ctx,
                    session_path.as_deref(),
                    chrome,
                )?;
                // A new def or binding changes the candidate set — refresh it.
                if let Some(h) = rl.helper_mut() {
                    h.model = session.completion_model();
                }
                if quit {
                    break; // :quit
                }
            }
            // Ctrl-C drops the statement in progress and returns to a fresh prompt.
            Err(ReadlineError::Interrupted) => pending.clear(),
            // Ctrl-D (or any read error) ends the session.
            Err(ReadlineError::Eof) => break,
            Err(_) => break,
        }
    }
    if let Some(path) = &history {
        let _ = rl.save_history(path);
    }
    Ok(())
}

/// Process one input line against the session: dispatch a `:`-command, or feed
/// the line into the accumulating statement and evaluate it when complete.
/// Returns `Ok(true)` when the user asked to quit (`:quit`).  Shared by both
/// input drivers so interactive and piped sessions behave identically.
#[expect(clippy::too_many_lines, reason = "inherited")]
fn process_line<W: Write>(
    trimmed: &str,
    session: &mut ReplSession,
    pending: &mut String,
    ctx: &ResolutionContext,
    session_path: Option<&Path>,
    chrome: &mut W,
) -> std::io::Result<bool> {
    // While suspended at a breakpoint, inputs drive the paused sub-mode (step
    // verbs / value edits / frame eval), not a fresh evaluation.  A debug op
    // runs user code (a resumed program, a frame expression); catch a runtime
    // panic so it abandons the debug session rather than killing the REPL,
    // mirroring the eval path below.
    if pending.is_empty() && session.is_debugging() {
        let outcome =
            std::panic::catch_unwind(AssertUnwindSafe(|| handle_paused(trimmed, session, chrome)));
        let res = match outcome {
            Ok(res) => res,
            Err(payload) => {
                session.abort_debug();
                print_failed_run(&panic_message(&payload), chrome)?;
                return Ok(false);
            }
        };
        return res;
    }
    // `:`-commands are only recognised at the start of a fresh statement.
    if pending.is_empty() && trimmed.starts_with(':') {
        let mut words = trimmed[1..].split_whitespace();
        let cmd = words.next().unwrap_or("");
        let filter: Vec<String> = words.map(str::to_string).collect();
        match cmd {
            "quit" | "q" => return Ok(true),
            "help" | "h" => writeln!(
                chrome,
                "commands: :quit  :help  :reset  :fns  :vars  :type <expr>  \
                 :break <fn>[:<line>] [if <cond>]  :trace <fn> <expr>,…  \
                 :bytecode [fn]  :slots [fn]\n\
                 what there is: :features [word]  :libs  :api <library> [word]  :ops <Type>  \
                 :doc <name> [run]"
            )?,
            // Overview, then the lookups.
            "features" => print!(
                "{}",
                crate::repl_doc::features(&filter.join(" "), crate::repl_doc::WIDTH)
            ),
            #[cfg(not(feature = "registry"))]
            "libs" | "api" => writeln!(chrome, "{NO_REGISTRY}")?,
            #[cfg(feature = "registry")]
            "libs" => {
                let index = cached_index();
                let installed: Vec<(String, String)> = crate::registry_index::installed_packages()
                    .into_iter()
                    .map(|(n, v, _)| (n, v))
                    .collect();
                print!(
                    "{}",
                    crate::repl_doc::libs(
                        index.as_ref().map_err(String::as_str),
                        &installed,
                        crate::repl_doc::WIDTH
                    )
                );
            }
            #[cfg(feature = "registry")]
            "api" => {
                let index = cached_index();
                let lib = filter.first().map_or("", String::as_str);
                let word = filter.get(1).map_or("", String::as_str);
                print!(
                    "{}",
                    crate::repl_doc::api_for(
                        index.as_ref().map_err(String::as_str),
                        lib,
                        word,
                        crate::repl_doc::WIDTH,
                        std::env::current_dir()
                            .ok()
                            .and_then(|d| crate::doc_site::locked_version(lib, &d))
                            .as_deref(),
                    )
                );
            }
            "ops" => print!(
                "{}",
                session.ops_text(filter.first().map_or("", String::as_str))
            ),
            "doc" if filter.last().is_some_and(|w| w == "run") && filter.len() > 1 => {
                let query = filter[..filter.len() - 1].join(" ");
                run_example(ctx, &query, chrome)?;
            }
            "doc" => print!("{}", session.doc_text(&filter.join(" "), &ctx.stdlib_dir)),
            "reset" => {
                // Re-open with the SAME resolution inputs so library import paths
                // stay intact across `:reset`.
                *session = ReplSession::open(ctx)?;
                // Clearing state clears the persisted session too, so the next
                // launch starts clean; keep persisting to the now-empty file.
                if let Some(path) = session_path {
                    ReplSession::clear_session(path);
                    let _ = session.enable_persistence(path);
                }
                writeln!(chrome, "session reset.")?;
            }
            "bytecode" => session.introspect(Section::Bytecode, filter),
            "slots" => session.introspect(Section::Slots, filter),
            "ownership" => session.introspect(Section::Ownership, filter),
            "fns" => session.list_fns(),
            "vars" => match session.show_vars() {
                Ok(true) => {}
                Ok(false) => writeln!(chrome, "no variables bound yet")?,
                Err(diags) => {
                    for d in diags {
                        writeln!(chrome, "{}", d.to_string_compact())?;
                    }
                }
            },
            "type" => {
                let expr = filter.join(" ");
                match session.infer_type(&expr) {
                    Some(t) => println!("{t}"),
                    None => writeln!(chrome, "could not infer the type of `{expr}`")?,
                }
            }
            "break" => match filter.first().map(String::as_str) {
                None if session.breakpoints().is_empty() => {
                    writeln!(
                        chrome,
                        "no breakpoints (`:break <fn>` / `<fn>:<line>` to add)"
                    )?;
                }
                None => writeln!(chrome, "breakpoints: {}", session.breakpoints().join(", "))?,
                Some("clear") => {
                    session.clear_breakpoints();
                    writeln!(chrome, "breakpoints cleared")?;
                }
                Some(_) => {
                    let spec = filter.join(" ");
                    if spec.parse::<u32>().is_ok() {
                        // A bare line isn't unique (same line number in every
                        // function; the REPL has no real file).  Steer to the
                        // function-scoped forms.
                        writeln!(
                            chrome,
                            "a bare line isn't unique — use `:break <fn>` or `<fn>:<line>`"
                        )?;
                    } else {
                        session.add_breakpoint(&spec);
                        writeln!(chrome, "breakpoint set: {spec}")?;
                    }
                }
            },
            // `:trace <fn>[:<line>] <expr>, <expr>` sets a tracepoint: on each hit
            // it logs the expressions and the run continues without pausing.
            "trace" => {
                let spec = filter.join(" ");
                session.add_tracepoint(&spec);
                writeln!(chrome, "tracepoint set: {spec}")?;
            }
            other => writeln!(chrome, "unknown command: :{other}  (:help)")?,
        }
        return Ok(false);
    }
    pending.push_str(trimmed);
    pending.push('\n');
    let src = pending.clone();
    // Catch a runtime panic so a bad input never kills the REPL.  AssertUnwindSafe
    // is sound here: a panic corrupts only the per-eval database clone, never
    // `session`'s own state.
    match std::panic::catch_unwind(AssertUnwindSafe(|| session.eval(&src))) {
        Ok(Eval::Ran) => {
            pending.clear();
            print_trace(session, chrome)?; // tracepoints fired this run
        }
        Ok(Eval::Paused) => {
            // The run hit a breakpoint and suspended — show the frame and enter
            // the paused sub-mode; the next inputs are routed to `handle_paused`.
            pending.clear();
            print_trace(session, chrome)?;
            print_pause(session, chrome)?;
        }
        Ok(Eval::NeedMore) => {} // keep accumulating; continuation prompt next
        Ok(Eval::Error(diags)) => {
            for d in diags {
                writeln!(chrome, "{}", d.to_string_compact())?;
            }
            pending.clear();
        }
        Err(payload) => {
            // Include the panic payload so distinct runtime faults and compiler
            // invariant assertions keep their specific cause.
            writeln!(
                chrome,
                "runtime error: {} (session preserved; :reset to clear state)",
                panic_message(&payload)
            )?;
            pending.clear();
        }
    }
    Ok(false)
}

/// Extract readable text from a caught panic payload.  `catch_unwind` hands back
/// a `Box<dyn Any>` whose payload is a `&'static str` for `panic!("literal")`
/// and a `String` for a formatted panic; anything else has no readable text.
pub(crate) fn panic_message(payload: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&'static str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "a panic with no message".to_string()
    }
}

/// Handle one input while **suspended** at a breakpoint.  Step verbs resume
/// execution (`:step`/`:s` into, `:next`/`:n` over, `:finish`/`:o` out,
/// `:continue`/`:c` to the next breakpoint or the end); `name = <expr>` edits the
/// live frame (scalar / text / enum / `pt.x` / `v[i]` / whole struct-or-vector);
/// `:undo`/`:u` and `:redo`/`:r` walk this suspension's edit history; any other
/// expression is **evaluated against the frame** (`n * 2`, `pt.x`); `:vars` re-shows
/// the frame; `:quit`/`:q` leaves the REPL.  Returns `Ok(true)` only to quit.  Verbs
/// work with or without the leading colon, so a paused user can type `step` or `:step`.
#[expect(clippy::too_many_lines, reason = "inherited")]
fn handle_paused<W: Write>(
    trimmed: &str,
    session: &mut ReplSession,
    chrome: &mut W,
) -> std::io::Result<bool> {
    use crate::interp::debugger::StepMode;
    let t = trimmed.trim();
    let cmd = t.strip_prefix(':').unwrap_or(t);
    // A colon-less verb is a convenience, but the verb names collide with ordinary
    // loft locals — `s`, `n`, `c`, `r`, `o`, `u`, `q` are as common as names get,
    // and `step` / `next` / `vars` are plausible too.  Typing `step` to see the
    // local `step` silently STEPPED the program instead: the wrong action, and one
    // that moves the frame you were reading.  When the paused frame actually has a
    // local by that name, the name wins; `:step` always means the verb.
    if !t.starts_with(':')
        && session
            .paused_frame()
            .is_some_and(|f| f.locals.iter().any(|(n, _)| n == cmd))
        && let Some(v) = session.debug_eval(cmd)
    {
        println!("{v}");
        return Ok(false);
    }
    // `:watch <expr>` sets a watchpoint (a scalar `pt.x` / `v[i]`); `:watch`
    // lists; `:watch clear` clears.  Handled before the match because it takes an arg.
    if cmd == "watch" || cmd.starts_with("watch ") {
        let arg = cmd.strip_prefix("watch").unwrap_or("").trim();
        if arg.is_empty() {
            let ws = session.watchpoints();
            if ws.is_empty() {
                writeln!(
                    chrome,
                    "no watchpoints (`:watch pt.x` / `:watch v[0]` to add)"
                )?;
            } else {
                writeln!(chrome, "watchpoints: {}", ws.join(", "))?;
            }
        } else if arg == "clear" {
            session.clear_watchpoints();
            writeln!(chrome, "watchpoints cleared")?;
        } else if session.add_watchpoint(arg) {
            writeln!(
                chrome,
                "watching {arg} — :continue and the run stops when it changes"
            )?;
        } else {
            writeln!(
                chrome,
                "can't watch `{arg}` — watch a scalar struct field (`pt.x`) or vector element (`v[i]`)"
            )?;
        }
        return Ok(false);
    }
    match cmd {
        "quit" | "q" => return Ok(true),
        "step" | "s" => step_and_report(session, StepMode::Into, chrome)?,
        "next" | "n" => step_and_report(session, StepMode::Over, chrome)?,
        "finish" | "o" => step_and_report(session, StepMode::Out, chrome)?,
        "continue" | "c" => step_and_report(session, StepMode::Continue, chrome)?,
        "vars" => print_pause(session, chrome)?,
        "vars all" => print_pause_filtered(session, chrome, true)?,
        "undo" | "u" => {
            if session.debug_undo() {
                print_pause(session, chrome)?;
            } else if let Some((label, why)) = session.dropped_undo_here().first() {
                // Distinguish a dropped edit from "no edits made" so the user sees
                // why that specific edit cannot be undone.
                writeln!(
                    chrome,
                    "nothing to undo here — the edit to `{label}` is no longer \
                     undoable ({why})"
                )?;
            } else {
                // Explain that `:undo` reverts interactive value edits, and point
                // at `stepBack` for reverse execution.
                writeln!(
                    chrome,
                    "no edits to undo at this pause — `:undo` reverts edits YOU made \
                     (`name = <expr>`), so plain stepping leaves nothing to undo; to move \
                     the program backwards, use reverse-stepping on the RPC surface \
                     (`stepBack`, depth via LOFT_REVERSE_DEPTH)"
                )?;
            }
        }
        "redo" | "r" => {
            if session.debug_redo() {
                print_pause(session, chrome)?;
            } else {
                writeln!(chrome, "nothing to redo")?;
            }
        }
        "help" | "h" => writeln!(
            chrome,
            "paused: :step(:s) into  :next(:n) over  :finish(:o) out  :continue(:c)  \
             :vars  :undo(:u) an edit  :redo(:r)  :watch <expr>  |  `name = <expr>` edits a local \
             (scalar / text / enum / `pt.x` / `v[i]` / whole struct/vector)  |  any \
             expression is evaluated at the frame  |  :quit"
        )?,
        _ => match parse_assign(t) {
            // `name = <expr>` writes the live frame (picked up on resume); the RHS
            // is evaluated against the frame, so an expression works too.
            Some((name, rhs)) if session.debug_set(name, rhs) => {
                print_pause(session, chrome)?;
            }
            // Refuse locals the frame does not hold with the specific reason.
            Some((name, _)) => match session.unheld_local_reason(name) {
                Some(why) => writeln!(chrome, "can't set it: {why}")?,
                None => writeln!(
                    chrome,
                    "couldn't set `{name}` — unknown local, or a value whose type \
                     doesn't match the local"
                )?,
            },
            // Anything else is an expression read against the frame's live values;
            // the value prints to stdout like a normal REPL result.
            None => match session.debug_eval(t) {
                Some(v) => println!("{v}"),
                None => match session.unheld_local_reason(t) {
                    Some(why) => writeln!(chrome, "{why}")?,
                    None => writeln!(
                        chrome,
                        "couldn't evaluate `{t}` at the frame \
                         (:step/:next/:finish/:continue, `name = <expr>` to edit, :help)"
                    )?,
                },
            },
        },
    }
    Ok(false)
}

/// Print the current paused frame (function + its in-scope variables), or nothing
/// when not paused.
fn print_pause<W: Write>(session: &ReplSession, chrome: &mut W) -> std::io::Result<()> {
    print_pause_filtered(session, chrome, false)
}

/// `print_pause`, with `all` to include the compiler's scratch variables
/// (`:vars all`).  By default only the user's own locals are shown.
fn print_pause_filtered<W: Write>(
    session: &ReplSession,
    chrome: &mut W,
    all: bool,
) -> std::io::Result<()> {
    if let Some(f) = session.paused_frame() {
        // A generic instance's literal names its template; its type says which instance
        // (`g: Grid<integer> = Grid{…}`).
        let shown = |n: &str, v: &str| match session
            .paused
            .as_deref()
            .and_then(|s| s.frame_local_generic_type(n, &session.parser.data))
        {
            Some(t) => format!("{n}: {t} = {v}"),
            None => format!("{n} = {v}"),
        };
        let vars: Vec<String> = if all {
            f.locals.iter().map(|(n, v)| shown(n, v)).collect()
        } else {
            f.user_locals()
                .into_iter()
                .map(|(n, v)| shown(n, v))
                .collect()
        };
        let hidden = f.locals.len() - vars.len();
        let note = if hidden > 0 && !all {
            format!("   (+{hidden} compiler temp(s) — `:vars all`)")
        } else {
            String::new()
        };
        writeln!(
            chrome,
            "⏸ paused in {} | {}{note}",
            f.function,
            vars.join(", ")
        )?;
    }
    Ok(())
}

/// Resume per `mode` and report: the new frame if it paused again, else that the
/// run finished and the sub-mode is left.
fn step_and_report<W: Write>(
    session: &mut ReplSession,
    mode: crate::interp::debugger::StepMode,
    chrome: &mut W,
) -> std::io::Result<()> {
    let paused = session.debug_step(mode);
    print_trace(session, chrome)?;
    // Report any watchpoint that fired during this resume.
    if let Some(hit) = session.take_watch_hit() {
        writeln!(
            chrome,
            "⏯ watchpoint: {} changed {} → {}",
            hit.label, hit.old, hit.new
        )?;
    }
    if paused {
        print_pause(session, chrome)?;
    } else if let Some(failure) = session.take_failure() {
        print_failed_run(&failure.message_at(), chrome)?;
    } else {
        writeln!(chrome, "▶ resumed — run finished")?;
    }
    Ok(())
}

/// Say what ended the paused run, and that the debug session went with it while the outer REPL
/// session stays open.
fn print_failed_run<W: Write>(what: &str, chrome: &mut W) -> std::io::Result<()> {
    writeln!(
        chrome,
        "runtime error in the paused run: {what}\n  \
         the debug session ended (the REPL session is preserved) — \
         step/continue no longer apply; re-run `loft debug <file>:<line>` \
         to start a new one"
    )
}

/// Print the tracepoint emissions from the most recent resume, one
/// `⤳ <label> | k = v …` line per hit-batch (a tracepoint logs and the run continues).
fn print_trace<W: Write>(session: &mut ReplSession, chrome: &mut W) -> std::io::Result<()> {
    let lines = session.take_trace_output();
    if !lines.is_empty() {
        writeln!(chrome, "⤳ trace | {}", lines.join(", "))?;
    }
    Ok(())
}

/// Parse a `name = <expr>` edit typed at the paused prompt into `(name, rhs)`: a
/// single plain identifier on the left, `=`, a non-empty right side.  `None` for a
/// non-assignment — a read expression, a comparison (`n == 5`, whose `rhs` would
/// start with `=`), or a compound assign (`n += 1`, whose `lhs` isn't a bare
/// identifier) — so those route to frame evaluation instead.  The RHS is left
/// unparsed: [`ReplSession::debug_set`] evaluates it against the frame.
fn parse_assign(s: &str) -> Option<(&str, &str)> {
    let (lhs, rhs) = s.split_once('=')?;
    let name = lhs.trim();
    // A bare local (`n`), a struct-field path (`pt.x`), or a vector element (`v[1]`):
    // `.`, `[`, `]` are allowed so the paused prompt can route field / element edits;
    // `debug_set` splits on them.  A leading digit / `.` / `[` is never a valid local.
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '[' | ']'))
        || name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, '.' | '['))
    {
        return None;
    }
    let rhs = rhs.trim();
    // A leading `=` means the operator was `==` (a comparison), not an assignment.
    if rhs.is_empty() || rhs.starts_with('=') {
        return None;
    }
    Some((name, rhs))
}

/// Is `name = null` the last statement of `input` that binds `name`?
fn binds_null(input: &str, name: &str) -> bool {
    crate::source_scan::statements(input)
        .iter()
        .rev()
        .find_map(|s| s.split_once('=').filter(|(n, _)| n.trim() == name))
        .is_some_and(|(_, value)| value.trim() == "null")
}

/// `input`, run in a block that answers the `__ReplCap` of what it left in `names`, and of its
/// own value where it has one.
fn capture_run(input: &str, names: &[String], has_value: bool) -> String {
    let build: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(i, n)| format!("f{i}: {n}, "))
        .collect();
    let build = build.concat();
    if has_value {
        format!("{{ __replval = {input};\n__ReplCap {{ {build}ran: true, v: __replval }}\n}}")
    } else {
        format!("{{ {input};\n__ReplCap {{ {build}ran: true }}\n}}")
    }
}

/// Whether a base type name is an INLINE scalar (rides the call frame base, so
/// [`State::eval_frame_reenter`] can read it straight back), as opposed to a
/// heap value (struct / vector / collection — destination-passed, serialised via
/// `.to_json()` instead).  `character` counts (an inline `u32`).
fn is_scalar_type_name(t: &str) -> bool {
    matches!(
        t,
        "integer" | "float" | "single" | "boolean" | "character" | "byte"
    ) || t.starts_with("integer(")
}

/// Reduce `Type::show`'s debug form to the loft-source type name: drop the
/// `[...]` dep-tracking list, then unwrap a `ref(...)` reference wrapper
/// (`vector<integer>["__vdb_1"]` → `vector<integer>`; `ref(P)` → `P`).  Shared by
/// the value-snapshot capture (its cap-fn return type + `show_loft` schema
/// lookup) and Tab completion's struct-field resolution.
fn base_type_name(show: &str) -> String {
    // A trailing `?` is part of the SOURCE name, and `Type::show` puts both of its debug
    // decorations INSIDE it — the dep list (`text["at"]?`) and the `ref(…)` wrapper
    // (`ref(P)?`).  Strip the `?` before removing `[...]` and `ref(...)`, then re-attach
    // it so nullable types keep their `?` suffix (loft#1459).
    let (body, opt) = show.strip_suffix('?').map_or((show, ""), |b| (b, "?"));
    // Both decorations stand on an element's type as well (`vector<ref(P)["o"]>["o"]`).  What is
    // left between brackets is a key, and ends the name: a keyed value has no literal.
    let mut base = String::new();
    let mut open: Vec<bool> = Vec::new();
    let mut rest = body;
    while let Some(c) = rest.chars().next() {
        if let Some(deps) = rest.strip_prefix("[\"") {
            rest = deps.split_once("\"]").map_or("", |(_, after)| after);
            continue;
        }
        if let Some(inner) = rest.strip_prefix("ref(") {
            open.push(true);
            rest = inner;
            continue;
        }
        match c {
            '[' => break,
            '(' => open.push(false),
            ')' if open.pop() == Some(true) => {
                rest = &rest[1..];
                continue;
            }
            _ => {}
        }
        base.push(c);
        rest = &rest[c.len_utf8()..];
    }
    format!("{base}{opt}")
}

/// Render an `f64` as a loft `float` literal — always with a decimal point so a
/// whole number like `3` re-parses as `float`, not `integer`.  The f64-typed
/// adapter over the shared round-trip rule
/// ([`crate::interp::state::loft_float_literal`]); the frame renderer uses the same rule.
fn float_literal(v: f64) -> String {
    crate::interp::state::loft_float_literal(&v.to_string())
}

/// Render `raw` as a quoted, escaped loft `text` literal — the form the parser
/// re-reads when storing a captured text binding as `name = "…"`.  Delegates to
/// [`state::loft_text_literal`](crate::interp::state::loft_text_literal) so the
/// snapshot and the breakpoint frame renderer escape identically.
fn escape_loft_text(raw: &str) -> String {
    crate::interp::state::loft_text_literal(raw)
}

/// Render the return value (read off `state`'s stack top) of type `ret_ty` as an
/// own-format loft literal — the per-type half of [`ReplSession::capture_binding`].
/// `name` is the type's loft-source name, which a simple enum's literal writes; `row` is its
/// store type ([`StoreTypeOf::noted_type`]).  Covers **every** value type:
///
/// - **inline** values read at their width and rendered directly: `integer`
///   (64-bit), `single`, `float`, `boolean`, `character`, `text`, and a simple
///   enum (an inline 1-based discriminant byte → `Enum.Variant`);
/// - **`DbRef`-backed heap** values (struct, vector, struct-enum variant): the
///   return is a 12-byte `DbRef` on the stack top → [`show_loft`] renders the
///   own-format literal.
///
/// `None` only on an unresolved type name (a fallback to source, never reached in
/// practice for a value the session just produced).
///
/// `captured` receives the raw value the stack read consumed — the one chance to
/// keep it, since `get_stack` pops.  [`Captured::Heap`] is copied into the session
/// store and [`Captured::Scalar`] is boxed there.  Raw, never the rendered literal:
/// the store-resident value must be exact (a float round-tripped through its
/// decimal form is not).
#[expect(clippy::too_many_lines, reason = "inherited")]
fn render_capture(
    state: &mut State,
    ret_ty: &Type,
    name: &str,
    row: u16,
    json: bool,
    captured: &mut Option<Captured>,
) -> Option<String> {
    match ret_ty {
        // @FR-L-Null — absence is a SENTINEL inside the value's own bytes, so each arm
        // below reads its type exactly as it always did and only the ANSWER differs.
        // `formatting.md` (F-Render) is the contract: **a null of any type renders as
        // the literal word `null`** — so a renderer that prints the sentinel's numeric
        // form (`-9223372036854775808` for a null `integer`, `true` for the 0xFF
        // boolean) is claiming a value the language says is absent.  The panel's twin,
        // `State::render_frame_local`, has answered this way since loft#1459 site 1.
        Type::Integer(_) => {
            let n = state.get_stack::<i64>();
            *captured = Some(Captured::Scalar(ScalarValue::Integer(n)));
            Some(if n == i64::MIN {
                "null".to_string()
            } else {
                n.to_string()
            })
        }
        Type::Float => {
            let v = state.get_stack::<f64>();
            *captured = Some(Captured::Scalar(ScalarValue::Float(v)));
            Some(if v.is_nan() {
                "null".to_string()
            } else {
                float_literal(v)
            })
        }
        // own-format `2f` isn't valid JSON; drop the suffix for `json`.
        Type::Single if json => {
            let v = state.get_stack::<f32>();
            *captured = Some(Captured::Scalar(ScalarValue::Single(v)));
            Some(if v.is_nan() {
                "null".to_string()
            } else {
                v.to_string()
            })
        }
        Type::Single => {
            let v = state.get_stack::<f32>();
            *captured = Some(Captured::Scalar(ScalarValue::Single(v)));
            Some(if v.is_nan() {
                "null".to_string()
            } else {
                format!("{v}f")
            })
        }
        // @C73's three-state boolean: 0 and 1 are the values and every other
        // byte is the absence, which is the same split `Stores::is_null` makes (`> 1`)
        // rather than the narrower `== 255` — one home for the two to agree on.
        Type::Boolean => {
            let raw = state.get_stack::<u8>();
            *captured = Some(Captured::Scalar(ScalarValue::Boolean(raw)));
            Some(
                match raw {
                    0 => "false",
                    1 => "true",
                    _ => "null",
                }
                .to_string(),
            )
        }
        // own-format `'c'` isn't valid JSON; emit a JSON string for `json`.
        // Codepoint 0 is `character`'s reserved absence (`formal/types.md`, loft#1014),
        // not a renderable character — `char::from_u32` would happily answer `'\0'`.
        Type::Character => {
            let raw = state.get_stack::<u32>();
            *captured = Some(Captured::Scalar(ScalarValue::Character(raw)));
            if raw == 0 {
                return Some("null".to_string());
            }
            let c = char::from_u32(raw)?;
            Some(if json {
                format!("\"{c}\"")
            } else {
                format!("'{c}'")
            })
        }
        // The null text renders as `null`, asked of the view (`@FR-L-Null-Text`): its bytes,
        // `""`, are an empty text's too, and quoting them would claim a value.
        Type::Text(_) => {
            let v = state.get_stack::<crate::keys::Str>();
            let s = v.str().to_string();
            if v.is_null() {
                *captured = Some(Captured::Scalar(ScalarValue::Text(s)));
                return Some("null".to_string());
            }
            let lit = escape_loft_text(&s);
            *captured = Some(Captured::Scalar(ScalarValue::Text(s)));
            Some(lit)
        }
        // Heap value backed by a `DbRef`: struct, vector, struct-enum variant.  The
        // return is a 12-byte `DbRef` on the stack top; `json` selects the inbuilt
        // serializer — `show_json` (RFC 8259, `{"x":3}`, the generic value→JSON walk
        // that backs `T.to_json()`) for the wire protocol, `show_loft` (own-format
        // `P{a:7,b:9}`) for the REPL.  (Not `json_to_text`: that one serializes loft's
        // `JValue` JSON-AST type, so an arbitrary struct misreads its first field as a
        // discriminant.)  Both need the store type, `row`.
        Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _) => {
            if row == u16::MAX {
                return None;
            }
            let db = state.get_stack::<crate::keys::DbRef>();
            *captured = Some(Captured::Heap(db));
            let mut out = String::new();
            if json {
                state.database.show_json(&mut out, &db, row, false);
            } else {
                state.database.show_loft(&mut out, &db, row);
            }
            Some(out)
        }
        // Simple enum: an inline 1-based discriminant byte → `Enum.Variant`.
        Type::Enum(_, false, _) => {
            if row == u16::MAX {
                return None;
            }
            let disc = state.get_stack::<u8>();
            *captured = Some(Captured::Scalar(ScalarValue::SimpleEnum(disc)));
            if crate::database::Stores::enum_is_null(disc) {
                Some("null".to_string())
            } else if json {
                Some(format!("\"{name}.{}\"", state.database.enum_val(row, disc)))
            } else {
                Some(format!("{name}.{}", state.database.enum_val(row, disc)))
            }
        }
        // A `τ?` shares `τ`'s runtime layout — no wrapper, no moved offset (`Type::Optional`
        // in data.rs) — so the value on the stack is READ by the base arm above and only
        // needs its sentinel recognised, which every arm now does.  Without this arm the
        // catch-all below claimed the whole nullable family and answered `None`, which is
        // indistinguishable from "this expression does not evaluate": `eval` printed
        // "couldn't evaluate `ni`" for a local the variables panel one site over printed as
        // `null` (loft#1459).  `Optional(Vector)` never got here — its `?` peels for
        // delivery — which is why the hole read as an `integer?` edge rather than as the
        // whole family.
        //
        // `name` is the loft SOURCE type name, so the `?` comes off it as well as off the type.
        Type::Optional(inner) => render_capture(
            state,
            inner,
            name.strip_suffix('?').unwrap_or(name),
            row,
            json,
            captured,
        ),
        _ => None,
    }
}

/// The definitions of a session and their stored types, as they were before a declaration was read
/// ([`ReplSession::withdraw`]).
struct Declared {
    data: crate::data::Data,
    types: crate::database::Stores,
}

/// A mark to rewind a **speculative parse** to — everything such a parse adds
/// to the session, so it is undone as ONE unit (#618).
///
/// A REPL parse writes to two places: it appends `Data` definitions, and it
/// registers the schema types those definitions need in `Stores`.  Rewinding
/// only the definitions leaves the schema holding types whose defs are gone;
/// the next parse then re-creates the same def, sees its name already taken,
/// and registers a *source-qualified* duplicate — until the qualified name
/// repeats too and `Stores::structure` aborts with "Double structure type".
/// (Reachable via any type whose wrapper is not pre-registered by the stdlib,
/// e.g. `vector<integer(-2147483647, 4294967295)>` from `v = [9000000000, 0]`.)
///
/// Taking and restoring both marks together is the whole point of the type:
/// there are a dozen speculative-parse sites, and a bare `rollback_to(defs)`
/// at any one of them re-opens the bug.  Take with
/// [`ReplSession::savepoint`], restore with [`ReplSession::rewind`].
#[derive(Clone, Copy)]
struct Savepoint {
    defs: u32,
    types: u16,
    /// Debug-only oracle: the schema summary at the mark.  [`ReplSession::rewind`]
    /// asserts the restored schema matches it exactly, so a rewind that fails to
    /// undo a registration is caught at its own call site rather than as a
    /// "Double structure type" abort in some later, unrelated parse.
    #[cfg(debug_assertions)]
    schema: (u16, u32, u64),
}

/// Raw value read off the stack during capture, ready to store in the session
/// store: a heap value is already a record and is copied in; a scalar is boxed
/// into a single-field record.
enum Captured {
    /// A struct / vector / struct-enum: the record's root ref.
    Heap(crate::keys::DbRef),
    /// An inline value with no heap home of its own yet.
    Scalar(ScalarValue),
}

/// A scalar in the exact form it left the stack in.  Kept raw rather than as its
/// literal so boxing is lossless (`float_literal` is a display form;
/// round-tripping through it is not the identity).
enum ScalarValue {
    Integer(i64),
    Float(f64),
    Single(f32),
    /// The raw byte: `0` and `1` are the values, any other is null (@C73).
    Boolean(u8),
    /// The raw `u32` scalar value, already known to be a valid `char`.
    Character(u32),
    Text(String),
    /// A simple (payload-free) enum's 1-based discriminant; `0` is null.
    SimpleEnum(u8),
}

/// How a boxed scalar is read back out of the session store.  Mirrors
/// [`ScalarValue`] without the payload: the bytes live in the store, this only
/// says how to interpret them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScalarKind {
    Integer,
    Float,
    Single,
    Boolean,
    Character,
    Text,
    SimpleEnum,
}

impl ScalarValue {
    fn kind(&self) -> ScalarKind {
        match self {
            ScalarValue::Integer(_) => ScalarKind::Integer,
            ScalarValue::Float(_) => ScalarKind::Float,
            ScalarValue::Single(_) => ScalarKind::Single,
            ScalarValue::Boolean(_) => ScalarKind::Boolean,
            ScalarValue::Character(_) => ScalarKind::Character,
            ScalarValue::Text(_) => ScalarKind::Text,
            ScalarValue::SimpleEnum(_) => ScalarKind::SimpleEnum,
        }
    }
}

/// `@FR-L-Null` — is the scalar boxed in record `rec` of the session store the null of its kind?  Its
/// bytes are read as they are, so each road that shows one asks here before it reads the value.
fn scalar_is_null(kind: ScalarKind, store: &crate::store::Store, rec: u32) -> bool {
    match kind {
        ScalarKind::Integer => store.get_int(rec, 8) == i64::MIN,
        ScalarKind::Float => store.get_float(rec, 8).is_nan(),
        ScalarKind::Single => store.get_single(rec, 8).is_nan(),
        ScalarKind::Boolean => !matches!(store.get_int(rec, 8), 0 | 1),
        ScalarKind::Character => store.get_u32_raw(rec, 8) == 0,
        // A null text is boxed as a one-element vector (`SessionShape::TextInVector`).
        ScalarKind::Text => false,
        ScalarKind::SimpleEnum => {
            crate::database::Stores::enum_is_null(u8::try_from(store.get_int(rec, 8)).unwrap_or(0))
        }
    }
}

/// Outcome of trying to value-snapshot a binding's RHS.
enum Capture {
    /// The value was captured — store `name = <this literal>`.
    Done(String),
    /// Not capturable (un-inferable type, cap-fn parse failure, unresolved type
    /// name) and the RHS did **not** fault — fall back to storing the RHS as
    /// source.
    Skip,
    /// The RHS **faulted** while being run to snapshot it — surface the error at
    /// the binding and store nothing, so the effect ran once and the session is
    /// not poisoned by a re-running source binding.
    Failed(Vec<DiagEntry>),
}

/// Outcome of evaluating one REPL input.
#[derive(Debug)]
pub enum Eval {
    /// The statement parsed and ran; the session advanced.
    Ran,
    /// Input ends mid-construct (open bracket, unterminated string, trailing
    /// operator).  The caller should read another line and re-call with the
    /// concatenated input.  The session is unchanged.
    NeedMore,
    /// Parse error; the session is left exactly as it was before the call.
    Error(Vec<DiagEntry>),
    /// The run hit a breakpoint and **suspended** (interactive stepping is on).
    /// The session now holds the live frame: inspect it with
    /// [`ReplSession::paused_frame`], edit a value with
    /// [`ReplSession::debug_set`], and resume with [`ReplSession::debug_step`] /
    /// [`ReplSession::debug_continue`].  The observing statement finishes (and
    /// prints its value) when the run is resumed to completion.
    Paused,
}

/// Outcome of a **context-aware** REPL evaluation ([`ReplSession::repl_eval`]),
/// for the browser REPL panel.
#[derive(Debug)]
pub struct ReplOutcome {
    /// Which env the input ran against: `"frame"` (paused at a breakpoint — the debugger)
    /// or `"top"` (the session top level — the normal REPL).
    pub context: &'static str,
    /// The input is incomplete (`NeedMore`) — the multi-line continuation signal; the
    /// caller keeps the buffer and re-submits when there's more.
    pub more: bool,
    /// A rendered result, when the eval hands one back directly (frame eval).  A top-level
    /// expression instead *prints* its value to the output sink, which the transport drains
    /// into the REPL pane — so `value` is `None` there.
    pub value: Option<String>,
    /// Diagnostics (errors), empty on success.  Positions are the engine's **as reported**:
    /// the REPL is the consumer that drives these toward correctness, so they are surfaced
    /// raw here rather than silently massaged.
    pub diagnostics: Vec<DiagEntry>,
}

/// One test function's outcome, for the browser's test panel.
pub struct TestRun {
    /// The user function name (no `n_` prefix).
    pub name: String,
    /// Ran without a fault.
    pub passed: bool,
    /// The failure message (a typed runtime fault or a panic), `None` when it passed.
    pub message: Option<String>,
    /// The function's definition line, so a failure row can jump to it.
    pub line: u32,
}

/// Pump a child pipe into `buf` on a detached thread, line by line.
/// Keeps the game's stdout/stderr flowing (an undrained pipe fills and stalls the child at
/// its next print); the thread ends when the pipe closes (game exit / kill).
fn drain_pipe<R: std::io::Read + Send + 'static>(
    pipe: Option<R>,
    buf: &std::sync::Arc<std::sync::Mutex<String>>,
) -> Option<std::thread::JoinHandle<()>> {
    let p = pipe?;
    let buf = std::sync::Arc::clone(buf);
    Some(std::thread::spawn(move || {
        let reader = std::io::BufReader::new(p);
        for line in reader.lines() {
            let Ok(line) = line else { break };
            let mut g = buf.lock().unwrap();
            g.push_str(&line);
            g.push('\n');
        }
    }))
}

/// Extract a readable message from a caught panic payload.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panicked".to_string())
}

/// How a [`ReplSession::resume_from`] replay went.
#[derive(Debug, Default, Clone, Copy)]
pub struct ResumeStats {
    /// Saved entries that replayed cleanly.
    pub restored: usize,
    /// Entries skipped because they fail to parse or run — a stale or corrupt
    /// line never bricks the resume.
    pub skipped: usize,
}

/// Where a breakpoint sits: a function-scoped spec (`"foo"` body start,
/// `"foo:3"` line 3 of foo) or a `file:line` (the file-run debugger).
#[derive(Clone, PartialEq)]
enum BpLocation {
    Function(String),
    File(String, u32),
}

/// A breakpoint with optional **condition** (break only when an expression over
/// the frame holds) and **tracepoint actions** (expressions emitted on each hit).
/// `stop` = pause (a breakpoint) vs continue (a tracepoint: emit the actions and
/// run on).  This is the unit the wire protocol's `setBreakpoints` carries; the
/// prompt sets it via `:break <loc> [if <cond>]` / `:trace <loc> <exprs>`.
#[derive(Clone, PartialEq)]
struct BreakSpec {
    location: BpLocation,
    condition: Option<String>,
    actions: Vec<String>,
    stop: bool,
}

impl BreakSpec {
    /// Render the spec the way the user typed it, for the `:break` list.
    fn describe(&self) -> String {
        let mut s = match &self.location {
            BpLocation::Function(l) => l.clone(),
            BpLocation::File(f, n) => format!("{f}:{n}"),
        };
        if let Some(c) = &self.condition {
            s.push_str(" if ");
            s.push_str(c);
        }
        if !self.stop {
            s.push_str(" { ");
            s.push_str(&self.actions.join(", "));
            s.push_str(" }");
        }
        s
    }
}

/// Split a `:break` spec into its location and optional `if <cond>`
/// (e.g. `foo:3 if c.n < 0` → `("foo:3", Some("c.n < 0"))`).
fn parse_break_spec(spec: &str) -> (String, Option<String>) {
    if let Some(idx) = spec.find(" if ") {
        let cond = spec[idx + 4..].trim();
        if !cond.is_empty() {
            return (spec[..idx].trim().to_string(), Some(cond.to_string()));
        }
    }
    (spec.trim().to_string(), None)
}

/// Per-offset metadata `resolve_pause` consults after a hit: rebuilt by
/// `apply_breakpoints` keyed on the resolved bytecode offset.
#[derive(Clone, Default)]
struct BpMeta {
    condition: Option<String>,
    actions: Vec<String>,
    stop: bool,
}

/// Everything that decides which names a source can see — one value, so a session
/// cannot be opened with a subset of it.  Adding a field here is a compile error
/// at every construction site, keeping `--lib` and stdlib resolution in sync across
/// session creation and `:reset`.
#[derive(Clone, Debug, Default)]
pub struct ResolutionContext {
    /// The `default/` standard library directory.
    pub stdlib_dir: String,
    /// `--lib` import paths, searched for a `use`d library.
    pub lib_dirs: Vec<String>,
}

impl ResolutionContext {
    /// The context for a stdlib-only session (no `--lib` paths).
    #[must_use]
    pub fn stdlib_only(stdlib_dir: &str) -> Self {
        Self {
            stdlib_dir: stdlib_dir.to_string(),
            lib_dirs: Vec::new(),
        }
    }

    /// Render for `--show-resolution`'s `context:` line so `stdlib` and `lib_dirs`
    /// can be inspected without running the program.
    #[must_use]
    pub fn describe(&self) -> String {
        format!("stdlib={:?}  lib_dirs={:?}", self.stdlib_dir, self.lib_dirs)
    }
}

/// How a run under the debugger ended when it did not reach its end.
enum StoppedEarly {
    /// A failed `assert`, a `panic` or a fault site.
    Failed(DiagEntry),
    /// The program called `exit`, which is no failure.
    Exited,
}

impl StoppedEarly {
    fn by(err: &crate::runtime_error::RuntimeError) -> Self {
        if let crate::runtime_error::RuntimeErrorKind::Exit { .. } = err.kind {
            Self::Exited
        } else {
            Self::Failed(err.to_diag_entry())
        }
    }
}

/// A live REPL session: stdlib + the statements entered so far.
// The flags below (`replaying`, `stepping`, `reverse_armed`, `store_observe`) are
// INDEPENDENT session modes, not the states of one machine: a session can be
// replaying a saved file while stepping, with reverse armed, reading values from
// the store.  Folding them into an enum would have to enumerate the product, so
// the lint's suggested refactor is the worse shape here.
#[allow(clippy::struct_excessive_bools)]
pub struct ReplSession {
    pub(crate) parser: Parser,
    /// Resolution inputs this session was opened with, kept so a re-open (`:reset`)
    /// restores them in full.
    context: ResolutionContext,
    /// The standard-library directory this session was built from, kept so the test runner
    /// can spin up a **fresh** parser (stdlib + the file under test) — the clean single-parse
    /// the CLI runner uses, which the persistent session's accumulated parser state can't
    /// reproduce for a bare-function call.
    stdlib_dir: String,
    /// Accumulated statements, each terminated with `;`, replayed in one shared
    /// function scope so earlier bindings stay visible.
    body: String,
    /// Monotonic counter naming each generation's synthetic entry fn.
    counter: u32,
    /// Append handle to the session file when persistence is on (the
    /// interactive driver enables it; piped/test sessions leave it `None`, so
    /// they neither read nor write any session file).
    record: Option<File>,
    /// True only while [`resume_from`](Self::resume_from) is feeding saved
    /// inputs back in — suppresses re-recording them to the file.
    replaying: bool,
    /// Active breakpoints and tracepoints (function-scoped and `file:line`), each
    /// with its optional condition / tracepoint actions.  Re-applied to the fresh
    /// `State` of every observing run by [`apply_breakpoints`](Self::apply_breakpoints).
    breakpoints: Vec<BreakSpec>,
    /// Whether `loft debug --native` is active so the program's own functions run
    /// compiled (`native_artifact::adopt_program_for_session`), not only its libraries.
    native_program: bool,
    /// Resolved bytecode-offset → metadata for the current run, built by
    /// `apply_breakpoints` and read by `resolve_pause` when a hit lands.
    bp_meta: std::collections::HashMap<u32, BpMeta>,
    /// Tracepoint emissions from the most recent resume, drained by the driver
    /// (printed at the prompt, an `output` event over the wire protocol).
    trace_output: Vec<String>,
    /// Breakpoint offsets whose condition could not be evaluated and has already
    /// been reported once, avoiding repeated noise on a hot line.
    cond_unevaluable: std::collections::HashSet<u32>,
    /// Frames captured at breakpoints during the most recent observing run
    /// (record-and-continue mode — when `stepping` is off).
    last_hits: Vec<crate::interp::debugger::BreakHit>,
    /// **Interactive stepping**: when on, an observing run that reaches a
    /// breakpoint *suspends* into the paused sub-mode (held in `paused`) instead
    /// of recording all hits and continuing.  The interactive driver turns it on;
    /// programmatic/piped callers that want the full hit list leave it off.
    stepping: bool,
    /// A run suspended at a breakpoint, held across REPL inputs so the user can
    /// inspect the frame, edit a value, and step.  `None` unless paused.  Boxed
    /// because `State` is large and the paused case is rare.
    paused: Option<Box<State>>,
    /// How the last run ended, where it did not reach its end: read by [`Self::take_failure`].
    stopped_early: Option<StoppedEarly>,
    /// Output of finished runs since the last [`Self::capture_take`], while the
    /// session captures ([`Self::capture_begin`]).
    captured: String,
    /// The session captures its programs' output ([`Self::capture_begin`]).
    capturing: bool,
    /// Whether reverse stepping is armed for this session.  Applied to the paused
    /// `State` before each step (so its ring fills), so a later `step_back` can
    /// reverse it.  Off by default (a normal debug session pays no snapshot cost).
    reverse_armed: bool,
    /// The editor's **write sandbox**: the canonical path of the one file the
    /// browser may save back to (the `--serve` target).  `None` (e.g. `--rpc`)
    /// rejects every `writeFile`.
    workspace_file: Option<std::path::PathBuf>,
    /// The running **game child process** (`launchGame`), if any.  A game is a
    /// real `loft` run in its own process so its frame loop and native window do
    /// not block the serve loop.
    game: Option<GameProc>,
    /// Where a game this session launched writes its world's layout
    /// (`LOFT_WORLD_LAYOUT_OUT`): [`compile`](Self::compile) checks each save against it.
    world_file: Option<std::path::PathBuf>,
    /// **Session store**: one detached `Store` holding a materialized copy of
    /// every store-resident binding's value.  Adopted into each eval's throwaway
    /// `State` just long enough to materialize into, then taken back out so it
    /// outlives the run.  One `Store` suffices because a materialized value is
    /// self-contained in it.
    session_store: Option<crate::store::Store>,
    /// **Binding environment**: name → where that binding's value lives in
    /// [`session_store`](Self::session_store).  Written on every bind and read by
    /// [`env_value`](Self::env_value) and [`env_display`](Self::env_display).
    env: std::collections::HashMap<String, SessionValue>,
    /// When on, observing a store-resident binding reads the session store instead
    /// of replaying the accumulated body.  On by default; `LOFT_NO_STORE_OBSERVE`
    /// opts out, and [`set_store_observe`](Self::set_store_observe) overrides it
    /// for a test.
    store_observe: bool,
    /// Value the most recent capture materialized, waiting to be filed under the
    /// bound name by [`eval`](Self::eval).  `capture_typed` parks it here because
    /// only the caller knows the binding name.
    pending_materialized: Option<SessionValue>,
}

/// One binding's home in the session store.
///
/// Deliberately holds **no `store_nr`**: the session store is adopted at whatever
/// slot is free in each eval's `State`, so the slot is not a stable identity.  A
/// materialized value's interior references are slot-independent (in-store record
/// ids), which is what makes this safe — pinned by
/// `a_session_store_survives_re_adoption_at_a_different_slot`.
#[derive(Debug, Clone)]
struct SessionValue {
    /// The type, by a name its store type is found by on read-back
    /// ([`ReplSession::stored_row`]).
    type_name: String,
    rec: u32,
    pos: u32,
    /// How to read the bytes back: a record the schema walks, or a boxed scalar.
    shape: SessionShape,
}

/// How a session-store entry is interpreted on read-back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionShape {
    /// A record the schema can walk — rendered by `show_loft` with `type_name`'s
    /// type id.
    Heap,
    /// A scalar boxed into a 1-field record.
    Scalar(ScalarKind),
    /// A `text` binding stored as the single-element `vector<text>` that
    /// `capture_binding` builds so its bytes live in the store across frame
    /// teardown; the wrapper is undone on read.
    TextInVector,
}

/// A launched game: the child process + its drained output.
/// stdout/stderr are pumped by detached threads into one shared buffer (a pipe left
/// undrained would fill and stall the game at its next print).
struct GameProc {
    child: crate::platform::process::Running,
    output: std::sync::Arc<std::sync::Mutex<String>>,
    /// The threads draining the child's stdout and stderr into `output`; each ends at its
    /// pipe's end of file.
    readers: Vec<std::thread::JoinHandle<()>>,
}

/// One binding's frame-seed differential result (`replayed` slot value before
/// seeding vs `seeded` slot value after writing the store-resident value in).
#[derive(Debug, Clone)]
pub struct SeedReport {
    pub name: String,
    pub replayed: String,
    pub seeded: String,
}

impl ReplSession {
    /// Open a session from its full [`ResolutionContext`] — the constructor to use.
    ///
    /// Every input that decides which names a source can see travels as one value, so
    /// a session cannot be built with a subset of them or lose its `--lib` paths on
    /// `:reset`.
    ///
    /// # Errors
    /// Returns the I/O error if the stdlib directory cannot be read.
    pub fn open(ctx: &ResolutionContext) -> std::io::Result<Self> {
        let mut session = Self::new(&ctx.stdlib_dir)?;
        session.parser.lib_dirs.clone_from(&ctx.lib_dirs);
        // `@C173` — a debug session's import directories are the ones it was given with
        // `--lib`: the explicit override.
        session.parser.flag_lib_dirs.clone_from(&ctx.lib_dirs);
        session.context = ctx.clone();
        Ok(session)
    }

    /// The context this session was opened with — so a re-open (`:reset`) restores the
    /// same resolution inputs rather than re-deriving them from whatever is in scope.
    #[must_use]
    pub fn context(&self) -> &ResolutionContext {
        &self.context
    }

    /// Start a session with the standard library loaded from `stdlib_dir`
    /// (e.g. `"default"`, or an absolute path to a release bundle's `default/`).
    /// Prefer [`open`](Self::open), which carries the `--lib` paths too.
    ///
    /// # Errors
    /// Returns the I/O error if the stdlib directory cannot be read.
    pub fn new(stdlib_dir: &str) -> std::io::Result<Self> {
        let parser = Parser::open_program(stdlib_dir, &[])?;
        Ok(Self {
            parser,
            stdlib_dir: stdlib_dir.to_string(),
            context: ResolutionContext {
                stdlib_dir: stdlib_dir.to_string(),
                lib_dirs: Vec::new(),
            },
            body: String::new(),
            counter: 0,
            record: None,
            replaying: false,
            breakpoints: Vec::new(),
            native_program: false,
            bp_meta: std::collections::HashMap::new(),
            cond_unevaluable: std::collections::HashSet::new(),
            trace_output: Vec::new(),
            last_hits: Vec::new(),
            stepping: false,
            paused: None,
            stopped_early: None,
            captured: String::new(),
            capturing: false,
            workspace_file: None,
            game: None,
            world_file: None,
            session_store: None,
            store_observe: store_observe_default(),
            env: std::collections::HashMap::new(),
            pending_materialized: None,
            reverse_armed: false,
        })
    }

    /// Like [`new`](Self::new) but with explicit `--lib` import search paths, so a program
    /// loaded into this session can `use` **libraries**, not just the stdlib.  The browser
    /// IDE (`--serve`) and the `--rpc` server pass the dirs collected from the command line,
    /// giving the IDE the same `use`-resolution the normal run path has — without it the
    /// session is stdlib-only and a library (or a project that depends on one) cannot load.
    ///
    /// # Errors
    /// Returns the I/O error if the standard library cannot be read.
    pub fn new_with_libs(stdlib_dir: &str, lib_dirs: &[String]) -> std::io::Result<Self> {
        Self::open(&ResolutionContext {
            stdlib_dir: stdlib_dir.to_string(),
            lib_dirs: lib_dirs.to_vec(),
        })
    }

    /// Capture the output of the programs this session runs, for `output` events (`--rpc`,
    /// `serve`), instead of writing stdout.  The capture is the session's own: every state it
    /// builds captures (`Stores::output`, [`Self::new_state`]), and hands what it printed back
    /// to the session ([`Self::keep_output`]).
    pub fn capture_begin(&mut self) {
        self.capturing = true;
    }

    /// Stop capturing; what was captured and not taken is dropped.
    pub fn capture_end(&mut self) {
        self.capturing = false;
        self.captured.clear();
    }

    /// A state over `db` that captures its output when the session does: the one way the
    /// session builds a state.
    fn new_state(&self, db: crate::database::Stores) -> State {
        let mut state = State::new(db);
        if self.capturing {
            state.database.output = Some(String::new());
        }
        state
    }

    /// The program output captured since the last call, oldest first: the finished runs', then
    /// the held paused run's.  Empty when the session does not capture.
    pub fn capture_take(&mut self) -> String {
        let mut out = std::mem::take(&mut self.captured);
        if let Some(live) = self
            .paused
            .as_deref_mut()
            .and_then(|s| s.database.output.as_mut())
        {
            out.push_str(&std::mem::take(live));
        }
        out
    }

    /// Keep what `state` printed into the session's capture, before the state is dropped.
    fn keep_output(&mut self, state: &mut State) {
        if let Some(out) = state.database.output.as_mut() {
            self.captured.push_str(&std::mem::take(out));
        }
    }

    /// Drop the held paused run, keeping what it printed.
    fn drop_paused(&mut self) {
        if let Some(mut state) = self.paused.take() {
            self.keep_output(&mut state);
            if let Some(err) = state.database.runtime_error.take() {
                self.stopped_early = Some(StoppedEarly::by(&err));
            }
        }
    }

    /// The fault that ended the last run under the debugger, once: a failed `assert`, a `panic`, a
    /// fault site.  `None` for a run that reached its end or called `exit`.
    pub fn take_failure(&mut self) -> Option<DiagEntry> {
        match self.stopped_early.take()? {
            StoppedEarly::Failed(entry) => Some(entry),
            StoppedEarly::Exited => None,
        }
    }

    /// Build a compiled `State` with all `#native` and shared-store library bridges wired
    /// in so every run path (statement eval, binding snapshot, debugger) can call native
    /// library functions.
    fn runnable_state(&mut self) -> State {
        let mut state = self.new_state(self.parser.database.clone());
        compile::byte_code(&mut state, &mut self.parser.data);
        self.wire_natives(&mut state);
        state
    }

    /// Load and wire the native cdylibs of every `#native` package the session has
    /// parsed.  Must run after `byte_code` on any `State` that executes user code so
    /// native stubs registered during codegen are replaced by live symbols.
    fn wire_natives(&self, state: &mut State) {
        let pending = self.parser.pending_native_libs.clone();
        crate::interp::extensions::load_all(state, pending);
        crate::interp::extensions::wire_native_fns(state, &self.parser.data);
        // Wire the bridges of compiled library units adopted by the session.
        crate::interp::extensions::wire_shared_native_fns(state, &self.parser.data);
    }

    /// Build a session over an existing `parser` already loaded with a program's
    /// definitions — so the debugger can evaluate at a paused frame with the
    /// program's types and functions in scope.  The accumulated body starts
    /// empty; persistence is off.
    #[must_use]
    pub fn from_parser(mut parser: Parser) -> Self {
        // Parsed against again from here on: no whole-program signature rewrite.
        parser.data.open_world = true;
        Self {
            parser,
            // `from_parser` builds a debugger-eval session over an existing program, not a
            // test runner; the stdlib dir is unknown here, so the conventional `"default"`
            // is the fallback (run_file_tests is driven from `new`/`new_with_libs` sessions).
            stdlib_dir: "default".to_string(),
            // Same fallback as `stdlib_dir` above: this session wraps an ALREADY-parsed
            // program, so its `lib_dirs` live on the parser it was handed rather than
            // being re-derived here.
            context: ResolutionContext::stdlib_only("default"),
            body: String::new(),
            counter: 0,
            record: None,
            replaying: false,
            breakpoints: Vec::new(),
            native_program: false,
            bp_meta: std::collections::HashMap::new(),
            cond_unevaluable: std::collections::HashSet::new(),
            trace_output: Vec::new(),
            last_hits: Vec::new(),
            stepping: false,
            paused: None,
            stopped_early: None,
            captured: String::new(),
            capturing: false,
            workspace_file: None,
            game: None,
            world_file: None,
            session_store: None,
            store_observe: store_observe_default(),
            env: std::collections::HashMap::new(),
            pending_materialized: None,
            reverse_armed: false,
        }
    }

    /// Seed this session with a paused frame's variables
    /// ([`BreakHit`](crate::interp::debugger::BreakHit)): each captured
    /// `(name, own-format literal)` becomes a binding `name = <literal>`, so
    /// expressions evaluated afterwards run against the frame's live values — the
    /// **REPL-at-frame** bridge.  Reuses the rendered literal of each value.
    /// Returns the number of variables bound; a value whose type isn't in scope
    /// (seeding a struct on a stdlib-only session) is skipped, not fatal.
    pub fn seed_frame(&mut self, hit: &crate::interp::debugger::BreakHit) -> usize {
        let mut bound = 0;
        for (name, literal) in hit.held_locals() {
            if matches!(self.eval(&format!("{name} = {literal}")), Eval::Ran) {
                bound += 1;
            }
        }
        bound
    }

    /// Evaluate a boolean `condition` against a captured frame — the
    /// **conditional / test breakpoint** primitive.  Seeds the frame then
    /// `assert`s the condition: returns `true` iff it holds, so a caller keeps only
    /// the hits where it does ("break when `i > 3`") or where an invariant is
    /// violated ("break when `!(balance >= 0)`").  The session is mutated
    /// (re-seeded each call — a rebind, safe for one breakpoint's same-shaped
    /// frames), so build it with [`from_parser`](Self::from_parser) so heap values'
    /// types are in scope.
    pub fn frame_holds(
        &mut self,
        hit: &crate::interp::debugger::BreakHit,
        condition: &str,
    ) -> bool {
        self.seed_frame(hit);
        matches!(
            self.eval(&format!("assert({condition}, \"cond\")")),
            Eval::Ran
        )
    }

    /// The current value of `expr` in this session, rendered as an own-format loft
    /// literal (`"99"`, `"Point{x:3,y:4}"`) — or `None` if it doesn't evaluate.
    /// Reuses the value-snapshot capture, so it covers every type the REPL renders.
    /// Used by the debugger to read a value edited at a breakpoint (`n = 99`)
    /// before writing it back into the live frame.
    pub fn value_of(&mut self, expr: &str) -> Option<String> {
        self.value_of_fmt(expr, false)
    }

    /// Like [`value_of`](Self::value_of) but `json` selects how a value is rendered:
    /// the wire protocol shows data as JSON, the REPL shows own-format (`P{a:7}`).
    ///
    /// For `json` a struct / struct-enum is serialised through loft's inbuilt
    /// `.to_json()` (a *text* result — `{"x":9}`), tried first via [`capture_json`].
    /// That is deliberate, not just for the JSON shape: returning a bare heap value
    /// from the synthetic capture fn faults on a cloned paused state (the fn-return
    /// deep-copy targets a store the clone never allocated), whereas a text result
    /// copies safely.  `.to_json()` parse-fails for scalars / text / bare vectors, so
    /// those fall through to [`capture_binding`] — scalars render as raw JSON there,
    /// a bare vector has no `.to_json()` and yields `None` (eval its elements instead).
    fn value_of_fmt(&mut self, expr: &str, json: bool) -> Option<String> {
        // Answer the own-format read (`value_of`) from the session store when
        // available.  `json` keeps the evaluation path because the store read
        // renders own-format while the wire protocol expects JSON.
        if !json
            && self.store_observe
            && let Some(name) = self.store_resident_name(expr)
            && !self.frame_has_local(&name)
            && let Some(v) = self.env_value(&name)
        {
            return Some(v);
        }
        if json && let Some(j) = self.capture_json(expr) {
            return Some(j);
        }
        match self.capture_binding(expr, json) {
            Capture::Done(lit) => Some(lit),
            Capture::Skip | Capture::Failed(_) => None,
        }
    }

    /// Is `name` a local of the function the session is stopped in?  It hides a variable of the
    /// session with the same name, as a function's own name does in a program (`@FR-B-Scope`).
    fn frame_has_local(&self, name: &str) -> bool {
        self.paused
            .as_deref()
            .is_some_and(|s| s.frame_local_state(name, &self.parser.data).is_some())
    }

    /// Serialise `expr` to JSON via loft's inbuilt `.to_json()` method, captured as
    /// **raw** text (no surrounding quotes — the result already *is* JSON).  Returns
    /// `None` when the type has no `.to_json()` (scalars, text, bare vectors) or the
    /// run faults — the caller then falls back to the own-renderer path.  See
    /// [`value_of_fmt`] for why text-not-heap-value matters on a paused clone.
    fn capture_json(&mut self, expr: &str) -> Option<String> {
        let next = self.counter + 1;
        let name = format!("replmain_{next}");
        let src = format!(
            "fn {name}() -> text {{\n{}({expr}).to_json()\n}}\n",
            self.body
        );
        let sp = self.savepoint();
        let pre_diag = self.parser.diagnostics.entries().len();
        self.parse_wrapped(&src, Self::lines_before(&self.body));
        let failed = self.parser.diagnostics.entries()[pre_diag..]
            .iter()
            .any(|e| e.level >= Level::Error);
        if failed {
            self.rewind(sp); // type has no `.to_json()`
            return None;
        }
        self.counter = next;
        crate::scopes::check(&mut self.parser.data, &mut self.parser.database);
        let mut state = self.runnable_state();
        state.execute_argv(&name, &self.parser.data, &[]);
        self.keep_output(&mut state);
        let out = if state.database.runtime_error.take().is_some() {
            None
        } else {
            Some(state.get_stack::<crate::keys::Str>().str().to_string())
        };
        self.rewind(sp); // discard the throwaway cap gen
        out
    }

    /// Add a breakpoint (the `:break` command).  **Function-scoped** forms only —
    /// `foo` (the body start of function `foo`) or `foo:3` (line 3 of `foo`) —
    /// because that is the only form unique in the REPL (every input parses under
    /// the synthetic file `"<repl>"` with line numbers restarting at 1, so a bare
    /// line is not unique; `file:line` is for a file-run debugger).  Re-applied to
    /// the fresh `State` of every later observing run.
    pub fn add_breakpoint(&mut self, spec: &str) {
        let (loc, condition) = parse_break_spec(spec.trim());
        if loc.is_empty() {
            return;
        }
        self.push_breakpoint(BreakSpec {
            location: BpLocation::Function(loc),
            condition,
            actions: Vec::new(),
            stop: true,
        });
    }

    /// Set a **tracepoint** (`:trace <loc> <expr>, <expr>`): on each hit, evaluate
    /// the comma-separated expressions, emit them, and **continue** (no pause) — a
    /// non-interactive log of values at a point.  `<loc>` is function-scoped like
    /// `:break`.
    pub fn add_tracepoint(&mut self, spec: &str) {
        let Some((loc, rest)) = spec.trim().split_once(char::is_whitespace) else {
            return; // need both a location and at least one expression
        };
        let actions: Vec<String> = rest
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if loc.is_empty() || actions.is_empty() {
            return;
        }
        self.push_breakpoint(BreakSpec {
            location: BpLocation::Function(loc.to_string()),
            condition: None,
            actions,
            stop: false,
        });
    }

    /// Append a breakpoint spec, skipping an exact duplicate.
    fn push_breakpoint(&mut self, bp: BreakSpec) {
        if !self.breakpoints.contains(&bp) {
            self.breakpoints.push(bp);
        }
    }

    /// Load a program's definitions from `src` (parsed under `filename`, so the
    /// file-run debugger can address it by `file:line`) into this session, on top
    /// of the stdlib already loaded.  On a parse error the session is rolled back
    /// and the diagnostics returned.
    ///
    /// # Errors
    /// Returns the error-level diagnostics if `src` does not parse.
    pub fn load_program_str(&mut self, src: &str, filename: &str) -> Result<(), Vec<DiagEntry>> {
        let sp = self.savepoint();
        let before = self.declared();
        let pre_diag = self.parser.diagnostics.entries().len();
        self.parser.parse_input(src, filename);
        let produced: Vec<DiagEntry> = self.parser.diagnostics.entries()[pre_diag..].to_vec();
        if produced.iter().any(|e| e.level >= Level::Error) {
            self.withdraw(sp, before);
            return Err(produced);
        }
        Ok(())
    }

    /// Read a `.loft` file and load its definitions
    /// ([`load_program_str`](Self::load_program_str)).  The outer `Result` is the file
    /// read; the inner is the parse — split so the caller can word each failure.
    ///
    /// # Errors
    /// Returns the I/O error if `path` cannot be read.
    pub fn load_program(&mut self, path: &str) -> std::io::Result<Result<(), Vec<DiagEntry>>> {
        let src = crate::file_access::read_to_string(path)?;
        // Reset to a pristine stdlib (+ the session's `--lib` dirs) parser before loading, so
        // a **re-launch is idempotent**: `load_program_str` is additive, and re-parsing a
        // `use`-program over an already-loaded one re-loads its libraries → "Cannot redefine".
        // Both callers (the file-run debugger and the rpc/serve `launch`) want a *fresh* whole-
        // program load, not an append — the REPL's incremental path is `eval`, not this.
        let lib_dirs = std::mem::take(&mut self.parser.lib_dirs);
        let flag_lib_dirs = std::mem::take(&mut self.parser.flag_lib_dirs);
        self.parser = Parser::open_program(&self.stdlib_dir, &lib_dirs)?;
        self.parser.flag_lib_dirs = flag_lib_dirs;
        self.parser
            .set_sandbox_config(crate::sandbox::policy_of(path));
        let mut loaded = self.load_program_str(&src, path);
        let refused = Self::refused_by_the_policy(&self.parser, path);
        if loaded.is_ok() && !refused.is_empty() {
            // Nothing of a refused program stays in the session.
            let lib_dirs = std::mem::take(&mut self.parser.lib_dirs);
            let flag_lib_dirs = std::mem::take(&mut self.parser.flag_lib_dirs);
            self.parser = Parser::open_program(&self.stdlib_dir, &lib_dirs)?;
            self.parser.flag_lib_dirs = flag_lib_dirs;
            loaded = Err(refused);
        }
        // Libraries run compiled, as in a plain run; a routine the debugger wants
        // runs interpreted (`Debugger::wants`).
        if loaded.is_ok() {
            let entry = crate::file_access::plain_canonical(std::path::Path::new(path));
            crate::native_artifact::adopt_for_session(
                &mut self.parser,
                &entry.to_string_lossy(),
                &self.stdlib_dir,
            );
            if self.native_program
                && let Err(e) = crate::native_artifact::adopt_program_for_session(
                    &mut self.parser,
                    path,
                    &self.stdlib_dir,
                )
            {
                eprintln!("loft debug: the program runs interpreted: {e}");
            }
        }
        Ok(loaded)
    }

    /// `@FR-Cap-Deny` — what the package's `[sandbox]` policy refuses in the program `parser`
    /// has read from `path`: a debugged program is admitted as a run of it is.
    fn refused_by_the_policy(parser: &Parser, path: &str) -> Vec<DiagEntry> {
        if !parser.has_sandboxed_defs() {
            return Vec::new();
        }
        parser
            .sandbox_admission_errors()
            .into_iter()
            .map(|e| {
                // Each refusal opens with its own place, `<file>:<line>:<col>: `.
                let place = e.split_once(": ").and_then(|(at, said)| {
                    let mut parts = at.rsplitn(3, ':');
                    let col = parts.next()?.parse().ok()?;
                    let line = parts.next()?.parse().ok()?;
                    Some((parts.next()?.to_string(), line, col, said))
                });
                let (file, line, col, said) = place.unwrap_or((path.to_string(), 1, 1, &e));
                DiagEntry {
                    level: Level::Error,
                    message: format!("sandboxed code rejected: {said}"),
                    file,
                    line,
                    col,
                    code: None,
                    suggestion: None,
                    fixes: Vec::new(),
                }
            })
            .collect()
    }

    /// Run the program's own functions compiled under the debugger
    /// (`loft debug --native`), from the next [`load_program`](Self::load_program) on.
    pub fn set_native_program(&mut self, on: bool) {
        self.native_program = on;
    }

    /// **Check** `path` and return ALL its diagnostics (errors AND warnings),
    /// leaving the session unchanged.  Unlike [`load_program`](Self::load_program)
    /// — which keeps the program on success and surfaces only *error*-level diagnostics —
    /// this always rolls back: a pure compiler-console feed, callable repeatedly (each edit,
    /// before/after a `launch`) without duplicating definitions.
    ///
    /// # Errors
    /// Returns the I/O error if `path` cannot be read.
    pub fn compile(&mut self, path: &str) -> std::io::Result<Vec<DiagEntry>> {
        let src = crate::file_access::read_to_string(path)?;
        let sp = self.savepoint();
        let before = self.declared();
        let pre_diag = self.parser.diagnostics.entries().len();
        self.parser.running_world = self.running_world();
        self.parser.parse_input(&src, path);
        self.parser.running_world = None;
        let produced = self.parser.diagnostics.entries()[pre_diag..].to_vec();
        self.withdraw(sp, before);
        Ok(produced)
    }

    /// The layout of the world the game this session launched holds, while that game — or
    /// the build it swapped to — runs: the file's first line names the process that wrote it.
    fn running_world(&self) -> Option<String> {
        let text = crate::file_access::read_to_string(self.world_file.as_ref()?).ok()?;
        let (head, layout) = text.split_once('\n')?;
        let pid: u32 = head.strip_prefix("loft-world pid=")?.trim().parse().ok()?;
        (crate::platform::pid_alive(pid) != Some(false)).then(|| layout.to_string())
    }

    /// Run every test in `path` and return a structured outcome per test, for the
    /// browser's test panel.  A "test" is a zero-parameter user function defined in
    /// `path` itself — the same discovery `loft --tests` uses (stdlib, library,
    /// generator, and lambda functions are skipped).  Each runs in a **fresh** `State` (a
    /// clone of the parsed program), so one test can't pollute the next, and a panic or a
    /// typed runtime fault in one test is caught and reported, not fatal to the rest.  This
    /// reuses the runner's execution primitives (`State::execute_argv` + `had_fatal`) without
    /// its CLI-only annotation machinery (`@EXPECT_FAIL` etc. are a suite-file concern).
    /// Parsed fresh each call (so a just-saved edit is what runs), in a clean parser, so the
    /// session's accumulated parser state never interferes.
    ///
    /// # Errors
    /// Returns the I/O error if `path` cannot be read.
    pub fn run_file_tests(&mut self, path: &str) -> std::io::Result<Vec<TestRun>> {
        self.run_file_tests_with(path, &[])
    }

    /// [`run_file_tests`](Self::run_file_tests) with extra `use`-import dirs appended after
    /// the session's own — how [`run_suite`](Self::run_suite) injects the package's `src/`
    /// (+ sibling-deps parent) for each test file without mutating the session.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn run_file_tests_with(
        &mut self,
        path: &str,
        extra_lib_dirs: &[String],
    ) -> std::io::Result<Vec<TestRun>> {
        // A **fresh** parser — stdlib + the file + the session's `--lib` dirs — is the clean
        // single-parse the CLI runner uses; the persistent session's accumulated parser state
        // does not run a bare test function (every native call faults "Unknown definition").
        // Parse the file **by path** (`parse`, not `parse_str`): that sets up the source dir +
        // `use` context a bare-function call needs.  Read it first for a clean io error.
        let _ = crate::file_access::read_to_string(path)?;
        let abs = crate::file_access::plain_canonical_str(path);
        let mut parser = Parser::new();
        // Parsed against again after compiling: no whole-program signature rewrite.
        parser.data.open_world = true;
        parser.lib_dirs.clone_from(&self.parser.lib_dirs);
        parser.flag_lib_dirs.clone_from(&self.parser.flag_lib_dirs);
        for d in extra_lib_dirs {
            if !parser.lib_dirs.contains(d) {
                parser.lib_dirs.push(d.clone());
            }
        }
        parser.parse_stdlib(&self.stdlib_dir)?;
        parser.set_sandbox_config(crate::sandbox::policy_of(&abs));
        let pre_diag = parser.diagnostics.entries().len();
        let parse_outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            parser.parse(&abs, false);
        }));
        if parse_outcome.is_err() {
            return Ok(vec![TestRun {
                name: "(compile)".to_string(),
                passed: false,
                message: Some("parse panicked".to_string()),
                line: 1,
            }]);
        }
        let refused = Self::refused_by_the_policy(&parser, path);
        let errors: Vec<DiagEntry> = parser.diagnostics.entries()[pre_diag..]
            .iter()
            .chain(&refused)
            .filter(|d| {
                matches!(
                    d.level,
                    crate::diagnostics::Level::Error | crate::diagnostics::Level::Fatal
                )
            })
            .cloned()
            .collect();
        if !errors.is_empty() {
            // Won't compile → one synthetic failure naming the error(s).
            let line = errors.first().map_or(1, |d| d.line);
            let message = errors
                .iter()
                .map(crate::diagnostics::DiagEntry::to_string_compact)
                .collect::<Vec<_>>()
                .join("; ");
            return Ok(vec![TestRun {
                name: "(compile)".to_string(),
                passed: false,
                message: Some(message),
                line,
            }]);
        }
        crate::scopes::check(&mut parser.data, &mut parser.database);
        // Discover the file's zero-parameter user test functions (defs whose `position.file`
        // is the canonical path we parsed).
        let in_file = |pf: &str| pf == abs;
        let mut targets: Vec<(String, u32)> = Vec::new();
        for d_nr in 0..parser.data.definitions() {
            let def = parser.data.def(d_nr);
            if !matches!(def.def_type, DefType::Function) {
                continue;
            }
            if !def.name.starts_with("n_") || def.label().starts_with("n___lambda_") {
                continue;
            }
            if crate::file_access::is_stdlib_source(def.position.file.as_str())
                || !in_file(def.position.file.as_str())
            {
                continue;
            }
            // Generators (return iterator<T>) and parameterised functions are not tests.
            if matches!(def.returned, Type::Iterator(..)) || !def.attributes.is_empty() {
                continue;
            }
            let name = def.name.strip_prefix("n_").unwrap_or(&def.name).to_string();
            targets.push((name, def.position.line));
        }
        // Run each in a **fresh State** (a clean heap / stores, so one test can't pollute the
        // next), wiring the native functions after bytecode — the CLI runner's exact sequence.
        let pending_native = parser.pending_native_libs.clone();
        let mut out = Vec::with_capacity(targets.len());
        for (name, line) in targets {
            let mut data = parser.data.clone();
            let mut state = self.new_state(parser.database.clone());
            compile::byte_code(&mut state, &mut data);
            crate::interp::extensions::load_all(&mut state, pending_native.clone());
            crate::interp::extensions::wire_native_fns(&mut state, &data);
            crate::interp::extensions::wire_shared_native_fns(&mut state, &data);
            // `execute_argv` prepends `n_` itself — pass the bare user name (`name`), not an
            // already-prefixed one, or it looks up `n_n_<name>` → "Unknown definition".
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                state.execute_argv(&name, &data, &[]);
                let fault = state.database.had_fatal;
                let msg = state
                    .database
                    .runtime_error
                    .as_ref()
                    .map(|e| e.message.clone())
                    .unwrap_or_default();
                (fault, msg)
            }));
            self.keep_output(&mut state);
            let (passed, message) = match result {
                Ok((false, _)) => (true, None),
                Ok((true, m)) => (
                    false,
                    Some(if m.is_empty() {
                        "runtime error".to_string()
                    } else {
                        m
                    }),
                ),
                Err(payload) => (false, Some(panic_text(&*payload))),
            };
            out.push(TestRun {
                name,
                passed,
                message,
                line,
            });
        }
        Ok(out)
    }

    /// Run the **package suite**: the `loft test` semantics, in-session.
    /// Walks up from `start` (the served file) to the nearest `loft.toml`, mirrors the CLI's
    /// package setup — the manifest `entry`'s `src/` dir joins the import path, plus the
    /// package's **parent** dir when it has dependencies (so sibling packages resolve) — and
    /// runs every `tests/*.loft` through the per-file runner.  Returns `(file name, results)`
    /// per test file.  Deliberately **package-aware, not a directory sweep**: a suite is
    /// defined by its manifest, so a missing `loft.toml` is an error naming what's missing,
    /// never a guess.
    ///
    /// # Errors
    /// `NotFound` when no `loft.toml` exists upward from `start`, or the package has no
    /// `tests/` directory; other I/O errors from reading the test files.
    pub fn run_suite(&mut self, start: &str) -> std::io::Result<Vec<(String, Vec<TestRun>)>> {
        use std::io::{Error, ErrorKind};
        // Find the package root: the nearest ancestor of `start` holding a loft.toml.
        let abs = crate::file_access::plain_canonical(std::path::Path::new(start));
        let mut root = if crate::file_access::is_dir(&abs) {
            Some(abs.as_path())
        } else {
            abs.parent()
        };
        while let Some(dir) = root {
            if crate::file_access::exists(dir.join("loft.toml")) {
                break;
            }
            root = dir.parent();
        }
        let Some(root) = root else {
            return Err(Error::new(
                ErrorKind::NotFound,
                format!("no loft.toml found upward from {start} — runSuite needs a package"),
            ));
        };
        // The CLI's package setup (`loft test`): manifest entry → src/ on the import path;
        // the parent dir too when dependencies exist (sibling packages).
        let manifest = crate::manifest::read_manifest(&root.join("loft.toml").to_string_lossy())
            .unwrap_or_default();
        let mut lib_dirs = vec![
            root.join(manifest.source_dir())
                .to_string_lossy()
                .into_owned(),
        ];
        if !manifest.dependencies.is_empty()
            && let Some(parent) = root.parent()
        {
            lib_dirs.push(parent.to_string_lossy().into_owned());
        }
        // Every tests/*.loft, in name order (stable output for the panel).
        let tests_dir = root.join("tests");
        if !crate::file_access::is_dir(&tests_dir) {
            return Err(Error::new(
                ErrorKind::NotFound,
                format!("package {} has no tests/ directory", root.display()),
            ));
        }
        let mut files: Vec<std::path::PathBuf> = crate::file_access::read_dir(&tests_dir)?
            .iter()
            .map(crate::file_access::PathText::os_spelling)
            .filter(|p| {
                crate::file_access::extension(p).is_some_and(|e| e.eq_ignore_ascii_case("loft"))
            })
            .collect();
        files.sort();
        let mut out = Vec::with_capacity(files.len());
        for f in files {
            let name = crate::file_access::file_name(&f)
                .unwrap_or_else(|| f.to_string_lossy().into_owned());
            let results = self.run_file_tests_with(&f.to_string_lossy(), &lib_dirs)?;
            out.push((name, results));
        }
        Ok(out)
    }

    /// Set the **write sandbox**: the one file the editor may save back to (the
    /// `--serve` target), stored canonical.  An unreadable path leaves the sandbox
    /// `None`, so every [`write_file`](Self::write_file) is then refused.
    pub fn set_workspace_file(&mut self, path: &str) {
        self.workspace_file = crate::file_access::try_plain_canonical(std::path::Path::new(path));
    }

    /// Save the editor's `content` to `path`, **only** if `path` canonicalises to
    /// the sandboxed workspace file ([`set_workspace_file`]).  Any other path — or
    /// no sandbox set — is refused, so the browser can never write outside the one
    /// file it opened.
    ///
    /// # Errors
    /// `Err` with a message when no sandbox is set, the target is outside it, or the write
    /// fails.
    pub fn write_file(&self, path: &str, content: &str) -> Result<(), String> {
        let Some(allowed) = &self.workspace_file else {
            return Err("no writable workspace (server has no file sandbox)".to_string());
        };
        // Canonicalise the request against the sandbox: the file exists (we are overwriting
        // it), so a path that resolves anywhere else — `..`, a symlink, an absolute escape —
        // fails this equality and is refused.
        match crate::file_access::try_plain_canonical(std::path::Path::new(path)) {
            Some(p) if &p == allowed => crate::file_access::write(allowed, content)
                .map_err(|e| format!("write failed: {e}")),
            _ => Err("path is outside the editable file".to_string()),
        }
    }

    /// Launch `file` as a **game**: a real `loft` run in its own child process (with
    /// the session's `--lib` dirs) so its frame loop and native window do not block
    /// the serve loop.  stdout/stderr are drained into a buffer the poll-based
    /// [`game_status`](Self::game_status) hands back in chunks.  The binary is this
    /// process's own executable (`loft debug --serve` IS the loft binary); `LOFT_BIN`
    /// overrides it for tests, whose `current_exe` is the test harness.  One game at a
    /// time: launching over a live game is refused (stop it first).
    ///
    /// # Errors
    /// A message when a game is already running or the spawn fails.
    pub fn launch_game(&mut self, file: &str) -> Result<(), String> {
        if let Some(g) = &mut self.game
            && g.child.alive()
        {
            return Err("a game is already running — stop it first".to_string());
        }
        let bin = std::env::var_os("LOFT_BIN").map_or_else(
            || std::env::current_exe().map_err(|e| format!("cannot locate loft binary: {e}")),
            |b| Ok(std::path::PathBuf::from(b)),
        )?;
        use crate::platform::process::{Program, Spawn};
        // `@C170` — the game runs on the interpreter, which carries the live tier the editor
        // drives (a save hot-swaps the edited function, a breakpoint stops it); its libraries
        // still run as their compiled C units.
        let mut spawn = Spawn::new(Program::os(bin)).arg("--interpret").arg(file);
        for d in &self.parser.lib_dirs {
            spawn = spawn.arg("--lib").arg(d);
        }
        // An IDE-launched game is live-editable by default (`hold` mode): edits are
        // read and their warnings reviewed first, and the editor's Apply (`D!:apply`)
        // activates the hot-swapped function.  `live-reload:` stderr lines carry the
        // structured feedback; `LOFT_LIVE_RELOAD=0` opts out.
        if std::env::var_os("LOFT_LIVE_RELOAD").is_none() {
            spawn = spawn.env("LOFT_LIVE_RELOAD", "hold");
        }
        // The game writes its world's layout here, so each save is checked against
        // the world the next build has to carry.
        let world_file = crate::platform::scratch_dir()
            .join(format!("loft_serve_world_{}.dschema", std::process::id()));
        let _ = crate::file_access::remove_file(&world_file);
        spawn = spawn.env("LOFT_WORLD_LAYOUT_OUT", &world_file);
        self.world_file = Some(world_file);
        // An IDE-launched game is debuggable by default: the `D!:` control channel
        // answers on the game's loopback port and a compiled game keeps the parked
        // interpreter for breakpoint flips.  `LOFT_DEBUG_CONTROL=0` opts out.
        if std::env::var_os("LOFT_DEBUG_CONTROL").is_none() {
            spawn = spawn.env("LOFT_DEBUG_CONTROL", "1");
        }
        if std::env::var_os("LOFT_LIVE_FLIP").is_none() {
            spawn = spawn.env("LOFT_LIVE_FLIP", "1");
        }
        // `@C172` — the game answers the token this session's page holds, so the page drives
        // its debug channel with the token it was opened with.
        if let Some(t) = crate::debug_token::token() {
            spawn = spawn.env("LOFT_DEBUG_TOKEN", t);
        }
        // A `--native` game serves from a GRANDCHILD of this child (the S1
        // process-model finding): the tree is owned, so stop_game reaches it all.
        let mut child = spawn
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .start()
            .map_err(|e| format!("cannot launch game: {e}"))?;
        let output = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let readers = [
            drain_pipe(child.take_stdout(), &output),
            drain_pipe(child.take_stderr(), &output),
        ]
        .into_iter()
        .flatten()
        .collect();
        self.game = Some(GameProc {
            child,
            output,
            readers,
        });
        Ok(())
    }

    /// The running game's state: `(still running, output drained since the last call,
    /// exit code if it ended)`.  `None` when no game was launched.  When the game has
    /// ended the slot is cleared, so the next [`launch_game`](Self::launch_game) is free.
    pub fn game_status(&mut self) -> Option<(bool, String, Option<i32>)> {
        let g = self.game.as_mut()?;
        let take = |g: &GameProc| {
            std::mem::take(
                &mut *g
                    .output
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            )
        };
        if g.child.alive() {
            return Some((true, take(g), None));
        }
        // The child has ended, but its last lines may still be in the pipes: the exit is
        // reported with everything it wrote, so the readers are waited for first.  A pipe a
        // grandchild still holds (a `--native` game's server) has no end of file, so the
        // wait is bounded.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while g.readers.iter().any(|r| !r.is_finished()) && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let code = g.child.finish().ok().and_then(|s| s.code());
        let chunk = take(g);
        self.game = None;
        Some((false, chunk, code))
    }

    /// Stop the running game (kill the child this session spawned — never any other
    /// process).  Returns the output drained since the last poll, or `None` when no game
    /// is running.
    pub fn stop_game(&mut self) -> Option<String> {
        let mut g = self.game.take()?;
        // Stop the whole TREE this session created, not just the handle it holds: a
        // `--native` game's real server is a GRANDCHILD (driver → compiled binary), so
        // reaping the child alone would leave the server running and holding its port.
        // The launch owns the tree (`platform::process`), which stops it on every platform.
        let _ = g.child.stop_tree();
        if let Some(w) = &self.world_file {
            let _ = crate::file_access::remove_file(w);
        }
        Some(std::mem::take(
            &mut *g
                .output
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        ))
    }

    /// Set a `file:line` breakpoint for the file-run debugger.  Stored and
    /// re-applied to each observing run's fresh `State` via
    /// `State::set_breakpoint_file_line`.
    pub fn add_file_breakpoint(&mut self, file: &str, line: u32) {
        self.push_breakpoint(BreakSpec {
            location: BpLocation::File(file.to_string(), line),
            condition: None,
            actions: Vec::new(),
            stop: true,
        });
    }

    /// Wire protocol's `setBreakpoints` unit: a `file:line` breakpoint with an
    /// optional condition (break only when it holds) and tracepoint actions
    /// (`stop:false` → log the expressions and continue).
    pub fn add_file_breakpoint_rich(
        &mut self,
        file: &str,
        line: u32,
        condition: Option<String>,
        actions: Vec<String>,
        stop: bool,
    ) {
        self.push_breakpoint(BreakSpec {
            location: BpLocation::File(file.to_string(), line),
            condition,
            actions,
            stop,
        });
    }

    /// Run `input` as an observing statement (the RPC `run` request), returning
    /// whether it suspended at a breakpoint (vs ran to completion).
    pub fn eval_observe(&mut self, input: &str) -> bool {
        self.stopped_early = None;
        if let Eval::Error(diags) = self.eval(input)
            && self.stopped_early.is_none()
        {
            let entry = diags.into_iter().find(|d| d.level >= Level::Error);
            self.stopped_early = entry.map(StoppedEarly::Failed);
        }
        self.is_debugging()
    }

    /// Breakable source lines in `file` of the loaded program (compiles it), for
    /// the file-run debugger's "no breakable op on line N — try one of these" hint.
    #[must_use]
    pub fn breakable_lines_in_file(&mut self, file: &str) -> Vec<u32> {
        crate::scopes::check(&mut self.parser.data, &mut self.parser.database);
        let mut state = self.new_state(self.parser.database.clone());
        compile::byte_code(&mut state, &mut self.parser.data);
        state.breakable_lines_in_file(file, &self.parser.data)
    }

    /// Whether the session defines a function `name` (user or stdlib).
    #[must_use]
    pub fn defines_function(&self, name: &str) -> bool {
        self.parser.data.entry_nr(name) < self.parser.data.definitions()
    }

    /// The breakpoint + tracepoint specs set this session, rendered for display.
    #[must_use]
    pub fn breakpoints(&self) -> Vec<String> {
        self.breakpoints.iter().map(BreakSpec::describe).collect()
    }

    /// Remove all breakpoints + tracepoints (function-scoped and `file:line`).
    pub fn clear_breakpoints(&mut self) {
        self.breakpoints.clear();
        self.bp_meta.clear();
    }

    /// Frames captured at breakpoints during the most recent observing run.
    #[must_use]
    pub fn last_hits(&self) -> &[crate::interp::debugger::BreakHit] {
        &self.last_hits
    }

    /// Turn **interactive stepping** on or off.  When on, an observing run that
    /// reaches a breakpoint *suspends* into the paused sub-mode (rather than
    /// recording every hit and continuing): inspect with
    /// [`paused_frame`](Self::paused_frame), edit with [`debug_set`](Self::debug_set),
    /// resume with [`debug_step`](Self::debug_step) / [`debug_continue`](Self::debug_continue).
    /// The interactive REPL driver enables it; programmatic callers that want the
    /// full hit list (e.g. a conditional-breakpoint sweep via
    /// [`frame_holds`](Self::frame_holds)) leave it off.
    pub fn debug_stepping(&mut self, on: bool) {
        self.stepping = on;
    }

    /// Whether a run is currently **suspended** at a breakpoint (the paused
    /// sub-mode is active).
    #[must_use]
    pub fn is_debugging(&self) -> bool {
        self.paused.is_some()
    }

    /// The frame at the current suspension, or `None` if not paused.
    #[must_use]
    pub fn paused_frame(&self) -> Option<&crate::interp::debugger::BreakHit> {
        self.paused.as_deref().and_then(State::paused_frame)
    }

    /// The full runtime call stack at the current suspension (innermost frame first), each
    /// frame carrying its function, source line, and live locals — the multi-frame
    /// `stackTrace` source.  Empty when not paused.
    #[must_use]
    pub fn paused_stack(&self) -> Vec<crate::interp::debugger::BreakHit> {
        self.paused
            .as_deref()
            .map(|s| s.break_stack(&self.parser.data))
            .unwrap_or_default()
    }

    /// The source line the current suspension is stopped on, or `None` if not paused —
    /// drives the browser debugger's current-line marker (it moves as you step).
    #[must_use]
    pub fn paused_line(&self) -> Option<u32> {
        self.paused.as_deref().and_then(State::paused_line)
    }

    /// Edit local `name` in the **live** paused frame to the value of `rhs`
    /// (`n = 99`, `f = 2.0`, `b = !b`, `pt.x = 1`, `v[0] = 2`), then refresh the
    /// frame view.  `rhs` is **evaluated against the frame** first (so it may be
    /// any expression, not just a literal), then written type-directed by the
    /// local's declared type.  Returns `false` when not paused, `rhs` doesn't
    /// evaluate, `name` isn't a local, or the value's type doesn't match.  The
    /// edit takes effect when the run resumes.
    pub fn debug_set(&mut self, name: &str, rhs: &str) -> bool {
        // A bare `null` has no type to evaluate at, and it is the own-format literal the frame
        // view prints for an absent value — so it is written as it is, and the local's own
        // type decides whether it can hold one (loft#1629).
        let lit = if rhs.trim() == "null" {
            "null".to_string()
        } else {
            let Some(lit) = self.debug_eval(rhs) else {
                return false;
            };
            lit
        };
        if self.paused.is_none() {
            return false;
        }
        // Arm the per-edit undo journal; the frame-write sites record their
        // before/after bytes into it, and a successful edit commits it to the undo stack.
        if let Some(state) = self.paused.as_deref_mut() {
            state.begin_edit_journal();
        }
        // A `[index]` LHS is a vector element edit (`v[1]`); a dotted LHS is a
        // struct-field path edit (`pt.x`, `pt.inner.x` — nested structs are inlined, so
        // the path resolves by summed offsets); a bare name is a whole-local edit
        // (inline in place, or — for a heap value — a freshly-built value grafted into
        // the live stores).  Each branch takes its own short borrow of the paused
        // state so the heap path can re-enter `self` to build the value.
        // `paused` is `Some` (guarded above), so each branch's `let Some` binds — the
        // `else` is only there to keep the borrow short (a fresh borrow per branch so
        // the heap path can re-enter `self` to build the value).
        let ok = if let Some(open) = name.find('[') {
            // `v[i]` — bare-local vector element only for now; a dotted base
            // (`s.items[0]`) is the nested-path-plus-index case, not yet handled.
            let base = name[..open].trim();
            let idx = name[open + 1..]
                .strip_suffix(']')
                .and_then(|s| s.trim().parse::<i64>().ok());
            let Some(state) = self.paused.as_deref_mut() else {
                return false;
            };
            match idx {
                Some(i) if !base.contains('.') => {
                    state.set_frame_element(base, i, &lit, &self.parser.data)
                }
                _ => false,
            }
        } else if name.contains('.') {
            let mut segs = name.split('.').map(str::trim);
            let base = segs.next().unwrap_or("");
            let path: Vec<&str> = segs.collect();
            let Some(state) = self.paused.as_deref_mut() else {
                return false;
            };
            state.set_frame_path(base, &path, &lit, &self.parser.data)
        } else {
            // Inline scalar / text / simple-enum edits in place; a heap local
            // (struct / vector / struct-enum) needs the value **materialised** in the
            // live store and the slot repointed at it.
            let inplace = match self.paused.as_deref_mut() {
                Some(state) => state.set_frame_literal(name, &lit, &self.parser.data),
                None => return false,
            };
            if inplace {
                true
            } else if let Some(ty) = self.frame_heap_type(name) {
                match self.materialize_heap_value(&ty, &lit) {
                    Some(root) => match self.paused.as_deref_mut() {
                        Some(state) => state.set_frame_dbref(name, root, &self.parser.data),
                        None => false,
                    },
                    None => false,
                }
            } else {
                false
            }
        };
        if let Some(state) = self.paused.as_deref_mut() {
            if ok {
                // Push the recorded edit onto the undo stack and refresh the frame
                // view; `name` labels the entry for any later drop notice.
                state.commit_edit_journal(name, &self.parser.data);
                state.refresh_paused_frame(&self.parser.data);
            } else {
                state.discard_edit_journal();
            }
        }
        ok
    }

    /// Undo the last interactive edit at this suspension (reverts its journal)
    /// and refresh the frame view.  `false` when there is nothing to undo or no
    /// pause.  The undone edit is then available via [`debug_redo`](Self::debug_redo).
    pub fn debug_undo(&mut self) -> bool {
        let Some(state) = self.paused.as_deref_mut() else {
            return false;
        };
        let ok = state.debug_undo();
        if ok {
            state.refresh_paused_frame(&self.parser.data);
        }
        ok
    }

    /// Redo the last undone edit (re-applies its journal) and refresh the frame
    /// view.  `false` when there is nothing to redo or no pause.
    pub fn debug_redo(&mut self) -> bool {
        let Some(state) = self.paused.as_deref_mut() else {
            return false;
        };
        let ok = state.debug_redo();
        if ok {
            state.refresh_paused_frame(&self.parser.data);
        }
        ok
    }

    /// Set a **watchpoint** on the scalar heap region named by `expr` (`pt.x`,
    /// `v[i]`) at the current pause: a resumed run pauses when a later write
    /// changes it.  `false` when not paused or the expression isn't a watchable region.
    pub fn add_watchpoint(&mut self, expr: &str) -> bool {
        self.paused
            .as_deref_mut()
            .is_some_and(|s| s.add_watchpoint(expr, &self.parser.data))
    }

    /// Active watchpoint labels (`:watch` list).
    #[must_use]
    pub fn watchpoints(&self) -> Vec<String> {
        self.paused
            .as_deref()
            .map_or_else(Vec::new, State::watchpoint_labels)
    }

    /// Remove all watchpoints.
    pub fn clear_watchpoints(&mut self) {
        if let Some(s) = self.paused.as_deref_mut() {
            s.clear_watchpoints();
        }
    }

    /// Watchpoint that fired during the most recent resume (label + old → new),
    /// taken so the driver reports it once.
    #[must_use]
    pub fn take_watch_hit(&mut self) -> Option<crate::interp::debugger::WatchHit> {
        self.paused.as_deref_mut().and_then(State::take_watch_hit)
    }

    /// [`base_type_name`] of `show` as an answer, a field or a variable declares it: a struct
    /// enum's variant is of its enum there (`@FR-C-Var`), and only a parameter may ask for one.
    fn declared_type_name(&self, show: &str) -> String {
        let name = base_type_name(show);
        let (bare, opt) = name
            .strip_suffix('?')
            .map_or((name.as_str(), ""), |b| (b, "?"));
        let data = &self.parser.data;
        let d = data.def_nr(bare);
        if d == u32::MAX || data.def_type(d) != crate::data::DefType::EnumValue {
            return name;
        }
        format!("{}{opt}", data.def(data.def(d).parent).name())
    }

    /// `show`, the name of `tp`, as this session reaches it: behind `std::` where a declaration
    /// of the session took a standard library type's name.
    fn reached_name(&self, tp: &Type, show: String) -> String {
        let data = &self.parser.data;
        let d = data.type_def_nr(tp.base());
        if d == u32::MAX || data.def(d).source != STD_SOURCE {
            return show;
        }
        let name = data.def(d).name();
        if data.source_nr(crate::data::MAIN_SOURCE, name) == u32::MAX {
            return show;
        }
        let opt = if matches!(tp, Type::Optional(_)) {
            "?"
        } else {
            ""
        };
        format!("std::{name}{opt}")
    }

    /// Loft-source type name of a **heap** frame local at the current pause
    /// (struct / vector / struct-enum / collection — a `DbRef` slot), or `None`
    /// when not paused or the local is inline / unknown.  Routes the whole-value edit.
    fn frame_heap_type(&self, name: &str) -> Option<String> {
        self.paused
            .as_deref()?
            .frame_heap_type(name, &self.parser.data)
    }

    /// Build the self-contained own-format heap literal `lit` (loft type `ty`)
    /// into the live paused stores and return its root `DbRef`.  The constructor
    /// runs on a **throwaway build `State`** whose store high-water is raised above the
    /// live stores' ([`Stores::raise_floor`](crate::database::Stores::raise_floor)), so
    /// every value-store it claims sits on a slot FREE in the live store; those stores
    /// are then grafted into the paused State with **no `DbRef` remap** (slots
    /// coincide — [`Stores::adopt_value_stores`](crate::database::Stores::adopt_value_stores)).
    /// The suspended frame is never touched (a separate State, a separate stack).
    /// `None` when not paused, the wrapper doesn't compile, or the constructor faults.
    fn materialize_heap_value(&mut self, ty: &str, lit: &str) -> Option<crate::keys::DbRef> {
        let live_top = self.paused.as_deref()?.database.high_water();
        let next = self.counter + 1;
        let name = format!("replmain_{next}");
        let ty = self.declared_type_name(ty);
        let src = format!("fn {name}() -> {ty} {{\n{lit}\n}}\n");
        let sp = self.savepoint();
        let pre_diag = self.parser.diagnostics.entries().len();
        self.parse_wrapped(&src, u32::MAX);
        let failed = self.parser.diagnostics.entries()[pre_diag..]
            .iter()
            .any(|e| e.level >= Level::Error);
        if failed {
            self.rewind(sp);
            return None;
        }
        self.counter = next;
        crate::scopes::check(&mut self.parser.data, &mut self.parser.database);
        let mut build = self.new_state(self.parser.database.clone());
        compile::byte_code(&mut build, &mut self.parser.data);
        // Force the value above BOTH stores' high-water → its slots are free in live.
        let floor = live_top.max(build.database.high_water());
        build.database.raise_floor(floor);
        // #629 follow-up — this wrapper RETURNS a value and `render_capture`
        // reads it off the stack after the run, so claim the hidden return
        // buffer: the entry teardown must not free what we are about to read.
        build.keep_entry_return();
        build.execute_argv(&name, &self.parser.data, &[]);
        self.keep_output(&mut build);
        let root = if build.database.runtime_error.take().is_some() {
            None
        } else {
            // The root `DbRef` is the function's return on the build stack top; its
            // store_nr is in `[floor, build.max)`, valid in live after the graft.
            let db = build.get_stack::<crate::keys::DbRef>();
            match self.paused.as_deref_mut() {
                Some(live) => {
                    live.database.adopt_value_stores(&mut build.database, floor);
                    Some(db)
                }
                None => None,
            }
        };
        self.rewind(sp); // discard the throwaway cap gen
        root
    }

    /// Resume the suspended run, stopping per `mode` (the step verbs —
    /// [`StepMode`](crate::interp::debugger::StepMode)).  Returns `true` if it paused again
    /// (the new frame is in [`paused_frame`](Self::paused_frame)), `false` if the
    /// run finished — in which case the paused sub-mode is left
    /// ([`is_debugging`](Self::is_debugging) becomes `false`).
    pub fn debug_step(&mut self, mode: crate::interp::debugger::StepMode) -> bool {
        self.trace_output.clear();
        if self.paused.is_none() {
            return false;
        }
        if !self.resume_continue_with(mode) {
            return false;
        }
        // Honour the condition / tracepoint of whatever we stopped at.
        self.resolve_pause();
        // Report any edit whose undo entry was invalidated, once, through
        // `trace_output` so both the interactive prompt and the RPC `output`
        // stream receive it.
        let dropped = self
            .paused
            .as_deref()
            .map(State::dropped_undo)
            .unwrap_or_default();
        for (label, why) in dropped {
            self.trace_output.push(format!(
                "the edit to `{label}` is no longer undoable — {why}"
            ));
        }
        self.is_debugging()
    }

    /// Raw resume by `mode` (the engine `debug_step`, no condition/tracepoint
    /// resolution — that is [`resolve_pause`](Self::resolve_pause)'s job).  Returns
    /// whether still paused.
    fn resume_continue_with(&mut self, mode: crate::interp::debugger::StepMode) -> bool {
        let armed = self.reverse_armed;
        // Per resume: a breakpoint's condition that failed on the way is not how the run ended.
        self.stopped_early = None;
        let Some(state) = self.paused.as_deref_mut() else {
            return false;
        };
        // Keep the running frame's reverse ring armed per the session pref, so a
        // forward step checkpoints its pre-step state (a no-op cost when reverse is off).
        state.set_reverse(armed);
        let still = state.debug_step(mode, &self.parser.data);
        if !still {
            self.drop_paused();
        }
        still
    }

    /// Arm (or disarm) reverse stepping for this session.  Stored as a pref and
    /// applied to the live paused frame + every subsequent step, so [`debug_step_back`] can
    /// reverse them.  Off by default (a normal debug session pays no snapshot cost).
    pub fn set_reverse(&mut self, on: bool) {
        self.reverse_armed = on;
        if let Some(s) = self.paused.as_deref_mut() {
            s.set_reverse(on);
        }
    }

    /// Step **backward** one step: restore the most recent checkpoint (heap +
    /// registers) so the paused frame returns to the state before the last forward step.
    /// Returns `false` at the ring floor (nothing earlier retained); the frame stays paused
    /// and unchanged either way.
    pub fn debug_step_back(&mut self) -> bool {
        self.trace_output.clear();
        match self.paused.as_deref_mut() {
            Some(s) => s.step_back(&self.parser.data),
            None => false,
        }
    }

    /// After a pause, honour the breakpoint's facets: a conditional break whose
    /// condition is false auto-resumes; a tracepoint evaluates its actions
    /// (collected into `trace_output`) and auto-resumes; loop until a real stop or the
    /// run finishes.  Leaves `self.paused` reflecting the outcome.
    fn resolve_pause(&mut self) {
        loop {
            let off = match self.paused.as_deref() {
                Some(s) => s.paused_at_breakpoint(),
                None => return, // run finished
            };
            let Some(off) = off else {
                return; // a step / watch pause is a real stop
            };
            let Some(meta) = self.bp_meta.get(&off).cloned() else {
                return; // a plain breakpoint with no metadata: stop
            };
            // Conditional break — three outcomes: true (stop), false (continue),
            // or `None` when the condition cannot be evaluated at this frame (a
            // typo, or a name not in scope here).  On `None`, emit a one-time
            // diagnostic and stop rather than treating it as false so a broken
            // condition never fails to fire without notice.
            if let Some(cond) = &meta.condition {
                let cond = cond.clone();
                match self.debug_eval(&cond).as_deref() {
                    Some("true") => {}
                    Some(_) => {
                        if !self.resume_continue_with(crate::interp::debugger::StepMode::Continue) {
                            return;
                        }
                        continue;
                    }
                    None => {
                        if self.cond_unevaluable.insert(off) {
                            self.trace_output.push(format!(
                                "breakpoint condition `{cond}` cannot be evaluated here \
                                 — stopping anyway so it is not silently never hit; \
                                 check the names are in scope at this line (`:vars`)"
                            ));
                        }
                    }
                }
            }
            // Tracepoint (stop = false): emit the actions and continue.
            if !meta.stop {
                for a in &meta.actions {
                    let v = self.debug_eval(a).unwrap_or_else(|| "?".to_string());
                    self.trace_output.push(format!("{a} = {v}"));
                }
                if !self.resume_continue_with(crate::interp::debugger::StepMode::Continue) {
                    return;
                }
                continue;
            }
            return; // real stop (condition held / no condition, stop = true)
        }
    }

    /// Undo entries the current pause dropped, `(label, reason)`.
    #[must_use]
    pub fn dropped_undo_here(&self) -> Vec<(String, String)> {
        self.paused
            .as_deref()
            .map(crate::interp::state::State::dropped_undo)
            .unwrap_or_default()
    }

    /// Drain the tracepoint emissions from the most recent resume (the driver
    /// prints them; the wire protocol sends them as `output` events).
    #[must_use]
    pub fn take_trace_output(&mut self) -> Vec<String> {
        std::mem::take(&mut self.trace_output)
    }

    /// Continue to the next breakpoint or the end of the run (the `:continue`
    /// verb) — [`debug_step`](Self::debug_step) with
    /// [`StepMode::Continue`](crate::interp::debugger::StepMode::Continue).
    pub fn debug_continue(&mut self) -> bool {
        self.debug_step(crate::interp::debugger::StepMode::Continue)
    }

    /// Evaluate `expr` against the **current paused frame** and render its value as
    /// an own-format loft literal (`"15"`, `"Point{x:3,y:4}"`), or `None` if it
    /// doesn't evaluate / there is no pause.  This is the REPL-at-frame: typing an
    /// expression at the `(dbg)` prompt reads the frame's live variables (`n * 2`,
    /// `pt.x * pt.y`).  It reuses the D1 bridge — the frame's captured variables
    /// render to literals, so binding them as the evaluation body and running
    /// [`value_of`](Self::value_of) covers **every** type the frame holds.
    ///
    /// Read-only: it runs on a throwaway `State` (the held paused state is
    /// untouched), and any value the user has edited with
    /// [`debug_set`](Self::debug_set) is already reflected in the frame's literals.
    /// The session body is swapped to the frame bindings only for this call and
    /// always restored — even if the evaluation unwinds.
    pub fn debug_eval(&mut self, expr: &str) -> Option<String> {
        self.debug_eval_fmt(expr, false)
    }

    /// Explain why a bare local name declared in the paused function cannot be
    /// read or written at the current line (out of scope, unset, or slot reused).
    /// Returns `None` when `expr` is not a local name or is currently held by the
    /// frame (so any failure has another cause).
    #[must_use]
    pub fn unheld_local_reason(&self, expr: &str) -> Option<String> {
        let name = expr.trim();
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '#')
        {
            return None;
        }
        let state = self
            .paused
            .as_deref()?
            .frame_local_state(name, &self.parser.data)?;
        match state {
            // Held: the failure has another cause, so the caller's generic message is
            // the right one.
            crate::interp::state::LocalState::Held => None,
            // Declared in this function (e.g. a loop iterator read while stopped on
            // the `for` header) rather than an unknown identifier.
            crate::interp::state::LocalState::OutOfScope => Some(format!(
                "`{name}` is a local of this function but is not in scope at this line \
                 — break inside the block that declares it"
            )),
            crate::interp::state::LocalState::Unset => Some(format!(
                "`{name}` is in scope but has no value yet at this line — \
                 its first assignment has not run"
            )),
            crate::interp::state::LocalState::Reused(by) => Some(format!(
                "`{name}` is in scope but the frame no longer holds it — \
                 its stack slot was reused by `{by}`; break earlier in the \
                 function to read it"
            )),
        }
    }

    /// Evaluate `expr` against the paused frame and render the result as **JSON**
    /// — the form the wire protocol's `eval` reply carries.  A bare heap local is
    /// read live and serialised with `show_json`; a computed struct/enum goes
    /// through `.to_json()`; scalars are raw JSON literals.  `None` when not
    /// paused or it doesn't evaluate.
    pub fn debug_eval_json(&mut self, expr: &str) -> Option<String> {
        self.debug_eval_fmt(expr, true)
    }

    /// REPL panel's **context-aware** evaluation.  When paused at a breakpoint it
    /// evaluates against the **live frame** (`debug_eval`); otherwise against the
    /// **session top level** (the normal `eval` — defines, bindings, statements,
    /// expressions). Incomplete input returns `more` (the multi-line continuation, which is
    /// **non-mutating** — the session is unchanged, so the buffer stays freely editable). A
    /// top-level expression's value is printed to the output sink (the transport drains it
    /// into the REPL pane); a frame value comes back in [`ReplOutcome::value`]. Runs the
    /// input **exactly once** (it routes through `eval`'s own def/binding/observe paths).
    pub fn repl_eval(&mut self, input: &str, json: bool) -> ReplOutcome {
        if self.is_debugging() {
            return ReplOutcome {
                context: "frame",
                more: false,
                value: self.debug_eval_fmt(input, json),
                diagnostics: Vec::new(),
            };
        }
        if crate::source_scan::statement_incomplete(input) {
            return ReplOutcome {
                context: "top",
                more: true,
                value: None,
                diagnostics: Vec::new(),
            };
        }
        match self.eval(input) {
            Eval::Ran | Eval::Paused => ReplOutcome {
                context: "top",
                more: false,
                value: None,
                diagnostics: Vec::new(),
            },
            Eval::NeedMore => ReplOutcome {
                context: "top",
                more: true,
                value: None,
                diagnostics: Vec::new(),
            },
            Eval::Error(diagnostics) => ReplOutcome {
                context: "top",
                more: false,
                value: None,
                diagnostics,
            },
        }
    }

    /// Live-frame evaluation for expressions referencing a keyed-collection
    /// (`hash`/`sorted`/`index`) paused-frame local, whose rendered form cannot be
    /// re-parsed by the text-seed path.  Binds that local as a typed argument of a
    /// synthetic eval fn and passes its **live `DbRef`** into a `reenter_ret` over
    /// the paused State ([`State::eval_frame_reenter`]), reading the collection in
    /// place.  Other referenced locals (scalars / vectors / structs) stay in the
    /// seed prefix.  Returns `None` when no keyed local is referenced so the
    /// caller's text-seed path handles the expression.
    fn eval_frame_expr(&mut self, expr: &str, json: bool) -> Option<String> {
        let idents = expr_idents(expr);
        // Split the referenced live locals into keyed collections (the live-arg
        // path) and everything else (seed prefix), in the paused frame's
        // declaration order — a stable signature/push order.
        let (keyed, seed) = {
            let state = self.paused.as_deref()?;
            let frame = state.paused_frame()?;
            let mut keyed: Vec<(String, String)> = Vec::new();
            let mut seed = String::new();
            for (name, lit) in frame.held_locals() {
                if !idents.contains(name.as_str()) {
                    continue;
                }
                if let Some(ty) = state.frame_keyed_type_source(name, &self.parser.data) {
                    keyed.push((name.clone(), ty));
                } else {
                    seed.push_str(name);
                    if let Some(ty) = state.frame_local_generic_type(name, &self.parser.data) {
                        seed.push_str(": ");
                        seed.push_str(&ty);
                    }
                    seed.push_str(" = ");
                    match state.eval_frame_heap(name, false, &self.parser.data) {
                        Some(full) => seed.push_str(&full),
                        None => seed.push_str(lit),
                    }
                    seed.push_str(";\n");
                }
            }
            (keyed, seed)
        };
        if keyed.is_empty() {
            return None; // no keyed local — the text-seed path handles it
        }
        let arg_names: Vec<String> = keyed.iter().map(|(n, _)| n.clone()).collect();
        let sig = keyed
            .iter()
            .map(|(n, t)| format!("{n}: {t}"))
            .collect::<Vec<_>>()
            .join(", ");
        // Pass 1 — infer the result type with the keyed args + seed in scope.
        // The raw shown type, because the `?` cannot survive `base_type_name`: that helper
        // drops the DEP LIST by splitting on `[`, and a `τ?` prints its `?` AFTER the list
        // (`ref(HRec)["h"]?`), so everything past the bracket goes with it and a nullable
        // reads as its NON-NULL twin.  Ask the raw form for nullability and the helper for
        // the base name — two facts, two reads.
        let shown = self.infer_frame_type(&sig, &seed, expr)?;
        let nullable = shown.ends_with('?');
        let ret = self.declared_type_name(&shown);
        // A **scalar** result rides the frame base and is read straight back.
        if is_scalar_type_name(&ret) && !nullable {
            return self.eval_frame_build_run(&sig, &seed, expr, &ret, &arg_names, json);
        }
        // A **NULLABLE scalar** cannot: the wrapper would declare `-> integer` and be handed
        // a `τ?`.  It has no `.to_json()` to route through either — that method is heap-only
        // (`integer.to_json` is *Unknown field*) — so it binds and interpolates, which is
        // what the frame RENDERER does one site over for the same values (loft#1459).
        //
        // Measured, because the whole question is whether the result is still JSON on the
        // path whose caller reads it as JSON: `integer` → `42`, `float` → `1.5`, `single` →
        // `2.5`, `boolean` → `true` are all valid JSON tokens bare.  `character` → `x` is
        // NOT, and quoting it here would need JSON escaping loft cannot spell for a `'"'` or
        // a `'\\'`.  So a character is evaluable on the INTERACTIVE path and still declines
        // under `--rpc`, which is the honest split: every caller gets what it can encode,
        // and none gets something that only looks encoded.
        // …asked of the BARE name.  `base_type_name` deliberately re-attaches the trailing
        // `?` (it is part of the source name), and `is_scalar_type_name` lists the non-null
        // spellings — so `integer?` matched neither the scalar branch above nor this one, and
        // every nullable scalar fell through to the heap branch below, failed to compile
        // `.to_json()` on an integer, and rendered the text-seed path's graceful `null`.  A
        // debugger answering "absent" about a value it can see, which is the failure loft#1459
        // opened this branch to end: the branch was right and unreachable.
        let ret_bare = ret.strip_suffix('?').unwrap_or(ret.as_str()).to_string();
        if nullable && is_scalar_type_name(&ret_bare) && !(json && ret_bare == "character") {
            // Use TWO plain-scalar re-entries — first presence (`boolean`), then the
            // unwrapped scalar — rather than returning an interpolated text from a
            // single wrapper, because reading a wrapper-local `Str` off a torn-down
            // frame accesses freed memory.  Evaluating `expr` twice is confined to
            // call-free expressions (projections and subscripts) so side effects never
            // run twice.
            if !expr.contains('(') {
                let absent = self.eval_frame_build_run(
                    &sig,
                    &seed,
                    &format!("({expr}) == null"),
                    "boolean",
                    &arg_names,
                    json,
                )?;
                if absent.trim() == "true" {
                    return Some("null".to_string());
                }
                return self.eval_frame_build_run(
                    &sig,
                    &seed,
                    &format!("({expr})?"),
                    &ret_bare,
                    &arg_names,
                    json,
                );
            }
        }
        if is_scalar_type_name(&ret) {
            return self.eval_frame_build_run(&sig, &seed, expr, &ret, &arg_names, json);
        }
        // A **NULLABLE** result binds first and branches.  `@FR-Col-Lookup` gives every
        // keyed point lookup a `?` (loft#1450), so `h["a"]` at a paused frame — the exact
        // expression this whole path was built for — is now `HRec?`, and `.to_json()` is
        // not a method on a `τ?`.  The wrapper stopped compiling, fell to `None`, and the
        // text-seed path rendered its graceful `null` for a key that is PRESENT: a
        // debugger answering "absent" about a record it can see.
        //
        // Discharging with `?` alone would compile and be WORSE — a miss would render as
        // the element type's zero record, which is a wrong answer wearing the right shape,
        // and a debugger is the one place that must not invent a value.  So bind once and
        // ask: absent reads `null`, present reads its record.  Binding also keeps `expr`
        // evaluated exactly once, which matters when it is a call.
        if nullable {
            return self.eval_frame_build_run(
                &sig,
                &format!("{seed}__ev = ({expr});\n"),
                "if __ev == null { \"null\" } else { __ev?.to_json() }",
                "text",
                &arg_names,
                json,
            );
        }
        // A **heap** result (struct / vector / struct-enum) can't be returned via
        // `reenter_ret` — it is destination-passed, so the frame base still holds
        // the first arg.  Serialise it in-fn with `.to_json()` — a
        // call-returned-owned text that survives frame teardown — and return the
        // raw JSON.  A type with no `.to_json()` (a bare `text` field, an odd
        // result) fails to compile → `None` → the text-seed path handles it.
        self.eval_frame_build_run(
            &sig,
            &seed,
            &format!("({expr}).to_json()"),
            "text",
            &arg_names,
            json,
        )
    }

    /// Infer the loft type of `expr` evaluated with the keyed-arg signature `sig`
    /// and seed prefix `seed` in scope (a paused-frame-aware
    /// [`infer_type`](Self::infer_type)): compile `fn _(sig) { seed __t = (expr); }`
    /// and read `__t`'s type.  The throwaway def is rolled back.  `None` when the
    /// wrapper doesn't type-check.
    fn infer_frame_type(&mut self, sig: &str, seed: &str, expr: &str) -> Option<String> {
        let name = format!("replmain_{}", self.counter + 1);
        let src = format!("fn {name}({sig}) {{\n{seed}__t = ({expr});\n}}\n");
        let sp = self.savepoint();
        let pre_diag = self.parser.diagnostics.entries().len();
        self.parse_wrapped(&src, Self::lines_before(seed));
        let failed = self.parser.diagnostics.entries()[pre_diag..]
            .iter()
            .any(|e| e.level >= Level::Error);
        let result = if failed {
            None
        } else {
            let d = self.parser.data.def_nr(&format!("n_{name}"));
            if d == u32::MAX {
                None
            } else {
                let def = self.parser.data.def(d);
                let def_body = self.parser.data.body(d);
                let vars = &def_body.variables;
                (0..vars.count())
                    .find(|&i| vars.name(i) == "__t")
                    .map(|i| vars.tp(i).show(&self.parser.data, vars))
            }
        };
        self.rewind(sp);
        result
    }

    /// Build `fn _(sig) -> ret_ty { seed (expr) }`, compile it, and evaluate it
    /// over the paused frame via [`State::eval_frame_reenter`], binding the keyed
    /// args (`arg_names`) to the paused frame's live `DbRef`s.  The synthetic def
    /// is **kept** (not rolled back): its bytecode was appended into the paused
    /// State, and a rollback would desync `fn_positions` from `data` (it stays an
    /// unused throwaway).  `None` when the wrapper fails to compile or the return
    /// type is unsupported.
    fn eval_frame_build_run(
        &mut self,
        sig: &str,
        seed: &str,
        expr: &str,
        ret_ty: &str,
        arg_names: &[String],
        json: bool,
    ) -> Option<String> {
        let next = self.counter + 1;
        let name = format!("replmain_{next}");
        let src = format!("fn {name}({sig}) -> {ret_ty} {{\n{seed}({expr})\n}}\n");
        let sp = self.savepoint();
        let pre_diag = self.parser.diagnostics.entries().len();
        self.parse_wrapped(&src, Self::lines_before(seed));
        let failed = self.parser.diagnostics.entries()[pre_diag..]
            .iter()
            .any(|e| e.level >= Level::Error);
        if failed {
            self.rewind(sp);
            return None;
        }
        self.counter = next;
        crate::scopes::check(&mut self.parser.data, &mut self.parser.database);
        let d = self.parser.data.def_nr(&format!("n_{name}"));
        if d == u32::MAX {
            return None;
        }
        let ret_type = self.parser.data.def(d).returned.clone();
        let state = self.paused.as_deref_mut()?;
        state.eval_frame_reenter(&mut self.parser.data, d, arg_names, &ret_type, json)
    }

    /// Run one frame-eval attempt, catching any panic so the session survives and
    /// routing the panic message to `trace_output` so both the interactive prompt
    /// and the RPC `output` stream report internal compiler or runtime assertions
    /// instead of collapsing them into "couldn't evaluate".
    fn eval_or_report_panic<F>(&mut self, attempt: F) -> Option<String>
    where
        F: FnOnce(&mut Self) -> Option<String>,
    {
        match std::panic::catch_unwind(AssertUnwindSafe(|| attempt(self))) {
            Ok(v) => v,
            Err(payload) => {
                let why = panic_message(&payload);
                self.trace_output
                    .push(format!("evaluating at the frame failed: {why}"));
                None
            }
        }
    }

    fn debug_eval_fmt(&mut self, expr: &str, json: bool) -> Option<String> {
        // Read a bare heap local (struct / vector / collection) **live, in place**:
        // render its actual `DbRef` from the paused store rather than reconstructing
        // it from a rendered literal on a clone.  That avoids faulting on bare
        // `vector` returns from a synthetic capture fn and inspects what is actually
        // in the store rather than a copy.  Non-bare expressions (paths, indices,
        // computed forms) fall through to live-frame or text-seed evaluation below.
        let trimmed = expr.trim();
        let is_bare_ident = trimmed
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && trimmed.chars().all(|c| c.is_alphanumeric() || c == '_');
        if is_bare_ident
            && let Some(state) = self.paused.as_deref()
            && let Some(v) = state.eval_frame_heap(trimmed, json, &self.parser.data)
        {
            return Some(v);
        }
        // Evaluate expressions referencing a keyed-collection local (`hash`/`sorted`/
        // `index`) live over the paused frame because keyed collections do not render
        // to reparseable loft source.  `None` when no keyed local is referenced,
        // falling through to the text-seed path below.  Guarded by `catch_unwind` so
        // a codegen fault cannot abandon the debug session.
        let live = self.eval_or_report_panic(|s| s.eval_frame_expr(expr, json));
        if let Some(v) = live {
            return Some(v);
        }
        let prefix = {
            let state = self.paused.as_deref()?;
            let frame = state.paused_frame()?;
            // Seed ONLY the locals `expr` actually names so an unreferenced frame
            // local whose captured form is not reparseable loft source (such as a
            // compiler backing store `__vdb_1` or a keyed collection) cannot break
            // unrelated expressions.
            let idents = expr_idents(expr);
            let mut p = String::new();
            for (name, lit) in frame.held_locals() {
                if !idents.contains(name.as_str()) {
                    continue;
                }
                p.push_str(name);
                // A `null` literal carries NO TYPE, so `ni = null;` does not compile and
                // the whole reconstruct fails — the expression degrades to "couldn't
                // evaluate" even when the question was only *what is `ni`* (loft#1459).
                // Annotate the seed so the absence has a type to be absent OF.  Only for
                // the null literal: every other seed already carries its type in its own
                // syntax, and annotating those would turn a rendering difference into a
                // compile error.
                // A generic instance's literal names its TEMPLATE (`Box{v:7}` for a `Box<u8>`),
                // so it needs an explicit type annotation just like `null`.
                let ty = if lit == "null" {
                    state.frame_local_source_type(name, &self.parser.data)
                } else {
                    state.frame_local_generic_type(name, &self.parser.data)
                };
                if let Some(ty) = ty {
                    p.push_str(": ");
                    p.push_str(&ty);
                }
                p.push_str(" = ");
                // Seed a HEAP local from the LIVE store, UNBOUNDED, rather than the
                // captured bounded display literal (`[1,…,8,...]`), whose truncation
                // tokens do not reparse for a large vector.  Scalars (`None` from the
                // heap read) use the captured literal.
                match state.eval_frame_heap(name, false, &self.parser.data) {
                    Some(full) => p.push_str(&full),
                    None => p.push_str(lit),
                }
                p.push_str(";\n");
            }
            p
        };
        let saved = std::mem::replace(&mut self.body, prefix);
        let result = self.eval_or_report_panic(|s| s.value_of_fmt(expr, json));
        self.body = saved; // restore the real session body, panic or not
        result
    }

    /// Abandon a paused debug session, dropping the held state so the REPL can
    /// recover after a debug operation panics.  Breakpoints stay set.
    pub fn abort_debug(&mut self) {
        self.drop_paused();
    }

    /// Resolve + set the session's breakpoint specs on a freshly-compiled `state`
    /// (called by `compile_generation` before an observing run).  Specs are
    /// **function-scoped** — `<fn>:<line>` or `<fn>` (body start) — because that is
    /// the only form unique in the REPL: every input parses under the synthetic
    /// file `"<repl>"` with line numbers restarting at 1, so a bare or file:line
    /// number is not unique here (file:line is for a file-run debugger).  An
    /// unresolvable spec (unknown fn / no such line) is skipped this run, not error.
    fn apply_breakpoints(&mut self, state: &mut State) {
        let mut metas: Vec<(u32, BpMeta)> = Vec::new();
        for spec in &self.breakpoints {
            let offset = match &spec.location {
                BpLocation::Function(loc) => {
                    if let Some((name, line)) = loc.split_once(':') {
                        line.trim().parse::<u32>().ok().and_then(|l| {
                            let d = self.parser.data.entry_nr(name.trim());
                            state.set_breakpoint_fn_line(d, l, &self.parser.data)
                        })
                    } else {
                        state.set_breakpoint_fn_start(loc, &self.parser.data)
                    }
                }
                BpLocation::File(file, line) => {
                    state.set_breakpoint_file_line(file, *line, &self.parser.data)
                }
            };
            // Record offset → (condition, actions, stop) so the pause resolver can
            // honour a conditional break or tracepoint at this offset.
            if let Some(off) = offset {
                metas.push((
                    off,
                    BpMeta {
                        condition: spec.condition.clone(),
                        actions: spec.actions.clone(),
                        stop: spec.stop,
                    },
                ));
            }
        }
        self.bp_meta = metas.into_iter().collect();
    }

    /// Turn on session persistence: every later state-changing input appends to
    /// `path` (created if absent).  The interactive driver calls this after
    /// [`resume_from`](Self::resume_from); piped/test sessions never do, so they
    /// stay file-free and their output stays deterministic.
    ///
    /// # Errors
    /// Returns the I/O error if `path` cannot be opened for appending.
    pub fn enable_persistence(&mut self, path: &Path) -> std::io::Result<()> {
        self.record = Some(crate::file_access::open_with(
            path,
            std::fs::OpenOptions::new().create(true).append(true),
        )?);
        Ok(())
    }

    /// Append one state-changing input to the session file, when persistence is
    /// on and we are not mid-resume.  Entries are NUL-separated: NUL never
    /// occurs in loft source, so a multi-line statement survives verbatim and
    /// splits back out unambiguously.  Best-effort — a write failure is dropped
    /// rather than allowed to break the live session.
    ///
    /// The inputs are a definition or a binding's VALUE snapshot, never a statement, so
    /// nothing that moves a library's hidden state (`rand_seed`) is replayed on resume (@C72).
    fn record_input(&mut self, input: &str) {
        if self.replaying {
            return;
        }
        if let Some(f) = self.record.as_mut() {
            let _ = f.write_all(input.as_bytes());
            let _ = f.write_all(b"\0");
            let _ = f.flush();
        }
    }

    /// Replay a saved session from `path` to rebuild state, before persistence
    /// is enabled.  Each NUL-separated entry is fed back through
    /// [`eval`](Self::eval) with recording suppressed; an entry that fails to
    /// parse (or panics) is skipped, never aborting the resume.  A missing file
    /// is an empty session.  Returns how many entries were restored vs skipped.
    pub fn resume_from(&mut self, path: &Path) -> ResumeStats {
        let mut stats = ResumeStats::default();
        let Ok(bytes) = crate::file_access::read(path) else {
            return stats; // no prior session
        };
        let text = String::from_utf8_lossy(&bytes);
        self.replaying = true;
        for entry in text.split('\0') {
            if entry.trim().is_empty() {
                continue;
            }
            // Same panic isolation as the live loop: a poison entry must not
            // abort the resume.  Resume replays only defs/bindings (neither
            // executes), so a panic here would be a parser fault, not runtime.
            match std::panic::catch_unwind(AssertUnwindSafe(|| self.eval(entry))) {
                Ok(Eval::Ran) => stats.restored += 1,
                _ => stats.skipped += 1, // Error / NeedMore / panic
            }
        }
        self.replaying = false;
        stats
    }

    /// Discard the saved session at `path` (the `:reset` command and the
    /// `--fresh` flag) so the next launch starts clean.  Best-effort.
    pub fn clear_session(path: &Path) {
        let _ = crate::file_access::remove_file(path);
    }

    /// Evaluate one input line/statement against the session.
    ///
    /// Returns [`Eval::NeedMore`] for incomplete input, [`Eval::Error`] (session
    /// unchanged) on a parse error, or [`Eval::Ran`] when the statement parsed
    /// and executed.
    ///
    /// A binding (`x = 1`) runs its right-hand side once and keeps the value
    /// as a literal, so a side effect in it does not repeat.  A value that
    /// cannot be snapshotted is kept as source instead, checked by parsing
    /// only — an unused binding's slot is elided by the allocator, so
    /// generating code for it would panic — and runs when a later input
    /// observes it.  Any other
    /// input is an *observing* statement: it is wrapped as `println("{<input>}")`
    /// so a bare expression's value is shown in loft's native rendering, with a
    /// fall back to running it plain when it is a void statement (`assert`,
    /// `print`) or otherwise can't be string-interpolated.
    ///
    /// # Panics
    /// Propagates a runtime panic from the executed program (e.g. a failed
    /// `assert`, arithmetic overflow, or the interpreter's infinite-loop guard).
    /// Because execution runs on a throwaway clone of the database, the session
    /// itself survives such a panic when the caller wraps this in `catch_unwind`.
    pub fn eval(&mut self, input: &str) -> Eval {
        if crate::source_scan::statement_incomplete(input) {
            return Eval::NeedMore;
        }
        if Parser::starts_top_level_def(input) {
            // A definition (struct/enum/fn/type/…): parse it as a top-level def
            // and keep it — it persists in `data` (parse_str appends, never
            // wipes prior defs) and is callable from later inputs.  Nothing to
            // print or execute.
            let sp = self.savepoint();
            let before = self.declared();
            let pre_diag = self.parser.diagnostics.entries().len();
            self.parser.parse_input(input, "<repl>");
            let produced: Vec<DiagEntry> = self.parser.diagnostics.entries()[pre_diag..].to_vec();
            if produced.iter().any(|e| e.level >= Level::Error) {
                self.withdraw(sp, before);
                return Eval::Error(produced);
            }
            if let Some(why) = self.takes_a_held_type(sp.defs) {
                self.withdraw(sp, before);
                return Eval::Error(vec![why]);
            }
            // A library this input loaded stays loaded: every later input is a fresh parse,
            // and `Data::reset` forgets the `use` table except for the libraries frozen here
            // (loft#925).  Unfrozen, a second `use random::*;` — or `use random::(rand);`
            // after it — read the library again and reported every name as redefined.
            self.parser.data.freeze_uses();
            self.record_input(input); // a def changes session state — persist it
            return Eval::Ran;
        }
        let parts = crate::source_scan::statements(input);
        if parts.len() > 1 {
            let mut bound: Vec<String> = Vec::new();
            for name in parts.iter().filter_map(|p| Self::binding_name(p)) {
                if !bound.contains(&name) {
                    bound.push(name);
                }
            }
            if !bound.is_empty() {
                return self.eval_line(input, &bound);
            }
        }
        if let Some((var, declared)) = Self::binding_parts(input) {
            return self.eval_binding(input, &var, declared.as_ref());
        }
        // Observing: show the value.  Bind it to a temp first, then print the
        // temp — `__replval = <input>; println("{__replval}")`.  Binding first
        // (rather than interpolating `<input>` into the format string directly)
        // means a text result echoes too (no nested-quote breakage), and works
        // uniformly for scalars, text, and structs.  If the input is a void
        // statement (`assert`, `print`) the temp binds to void and this fails to
        // compile — fall back to running the input plain so its side effects
        // still happen.
        // Answer a bare name with a store-resident value directly from the session
        // store: no generation is compiled and the accumulated body does not
        // re-run, avoiding repeated side effects and keeping observe cost O(1).
        // Not gated on `stepping`: answering from the store executes no code, so
        // only an active pause is excluded.
        if self.store_observe
            && self.paused.is_none()
            && let Some(name) = self.store_resident_name(input)
            && let Some(shown) = self.env_display(&name)
        {
            println!("{shown}");
            return Eval::Ran;
        }
        // loft#1853 — an input that may change a session variable in place.
        if let Some(done) = self.eval_mutation(input) {
            return match done {
                Err(diags) => Eval::Error(diags),
                // `null` has no type to be printed at.
                Ok(Some(lit)) if lit == "null" => {
                    println!("null");
                    Eval::Ran
                }
                Ok(Some(lit)) => {
                    // The input's value, shown as the observing path shows one: a pure
                    // run, since the body now holds every variable as a literal.
                    let show = format!(
                        "{}__replval = {lit};\nprintln(\"{{__replval}}\");\n",
                        self.body
                    );
                    let _ = self.compile_generation(&show, true, false);
                    Eval::Ran
                }
                Ok(None) => Eval::Ran,
            };
        }
        let shown = format!(
            "{}__replval = {input};\nprintln(\"{{__replval}}\");\n",
            self.body
        );
        if self.compile_generation(&shown, true, true).is_ok() {
            return if self.is_debugging() {
                Eval::Paused
            } else {
                Eval::Ran
            };
        }
        // A name bound to nothing but `null` (`y = null`) has no type to be printed at either.
        if self.infer_type(input).as_deref() == Some("null") {
            println!("null");
            return Eval::Ran;
        }
        let plain = format!("{}{};\n", self.body, input);
        match self.compile_generation(&plain, true, true) {
            Ok(()) if self.is_debugging() => Eval::Paused,
            Ok(()) => Eval::Ran,
            Err(diags) => Eval::Error(self.map_input_lines(diags)),
        }
    }

    /// Why the definitions from `first` on cannot stay: one takes the name of a standard
    /// library type of which the session holds a value.  The session keeps a value as a literal
    /// that names its type, so under the new definition no later input would compile.
    fn takes_a_held_type(&mut self, first: u32) -> Option<DiagEntry> {
        let data = &self.parser.data;
        let taken = (first..data.definitions()).find(|&d| {
            let def = data.def(d);
            matches!(
                def.def_type,
                DefType::Struct | DefType::Enum | DefType::Type | DefType::TypeTemplate
            ) && def.source != STD_SOURCE
                && data.source_nr(STD_SOURCE, def.name()) != u32::MAX
        })?;
        let (name, position) = (
            data.def(taken).name().to_string(),
            *data.def(taken).position(),
        );
        let body = self.body.clone();
        if body.is_empty()
            || self
                .compile_generation_of(&body, u32::MAX, false, false)
                .is_ok()
        {
            return None;
        }
        Some(DiagEntry {
            level: Level::Error,
            message: format!(
                "`{name}` cannot be declared now: this session holds a value of the standard \
                 library's `{name}`. Declare it before that value, or clear the session with \
                 `:reset`"
            ),
            file: position.file.to_string(),
            line: position.line,
            col: position.pos,
            code: None,
            suggestion: None,
            fixes: Vec::new(),
        })
    }

    /// The binding half of [`eval`](Self::eval): `var = <value>` or `var: <type> = <value>`.
    fn eval_binding(&mut self, input: &str, var: &str, declared: Option<&String>) -> Eval {
        // Value-snapshot: run the RHS once, capture the value, and store the
        // binding as a literal (`name = 42`) so re-running `body` on a later
        // input does not repeat a side effect.
        let rhs = input.split_once('=').map_or("", |(_, r)| r.trim());
        // A declared type is the RHS's type: the capture runs it as that type.
        let captured = declared.map_or_else(
            || rhs.to_string(),
            |ty| format!("{{\n__typed: {ty} = {rhs};\n__typed\n}}"),
        );
        if !rhs.is_empty() {
            match self.capture_binding(&captured, false) {
                Capture::Done(lit) => {
                    let materialized = self.pending_materialized.take();
                    // `null` carries no type, so a name first bound to one names the type of
                    // the value it had (`x = a[4]` is kept as `x: integer? = null`): without
                    // it the next replay of the body has no type to show `x` at.
                    let untyped = declared.is_none()
                        && lit == "null"
                        && !self.bound_var_names().iter().any(|n| n == var);
                    let of_value = untyped.then(|| self.infer_type(rhs)).flatten().map(|ty| {
                        format!("{}?", self.declared_type_name(&ty).trim_end_matches('?'))
                    });
                    let var_typed = declared
                        .or(of_value.as_ref())
                        .map_or_else(|| var.to_string(), |ty| format!("{var}: {ty}"));
                    if self.commit_snapshot_as(var, &var_typed, &lit, materialized) {
                        return Eval::Ran;
                    }
                    // (rare) the rendered literal didn't recompile — fall through.
                }
                // The RHS faulted while we snapshotted it: surface the error at
                // the binding and store NOTHING — the effect ran once and no
                // re-running source binding can poison later observes.
                Capture::Failed(diags) => return Eval::Error(self.map_input_lines(diags)),
                Capture::Skip => {} // not capturable — fall back to source
            }
        }
        // Fall back: record the binding as source (validate only).  It is
        // recompiled, in use, when a later input observes it.
        let bound = format!("{}{};\n", self.body, input);
        match self.compile_generation(&bound, false, false) {
            Ok(()) => {
                self.body = bound;
                // The store holds the value of the name's last binding, not of this one.
                if let Some(old) = self.env.remove(var) {
                    self.free_session_value(&old);
                }
                self.record_input(input);
                Eval::Ran
            }
            Err(diags) => Eval::Error(self.map_input_lines(diags)),
        }
    }

    /// The lines of a wrapped generation that stand before the input: its header and `body`.
    fn lines_before(body: &str) -> u32 {
        1 + body.matches('\n').count() as u32
    }

    /// Parse a wrapped generation, the first `own_lines` of which the session wrote: a value it
    /// holds stands there as a literal, which is no construction of the reader's
    /// (`Parser::own_lines`).  A saved session's inputs are such literals too.
    fn parse_wrapped(&mut self, src: &str, own_lines: u32) {
        self.parser.own_lines = if self.replaying { u32::MAX } else { own_lines };
        self.parser.parse_input(src, "<repl>");
        self.parser.own_lines = 0;
    }

    /// Map diagnostics from a **wrapped** REPL generation back to the user's
    /// INPUT lines.  An expression / binding is evaluated inside `fn replmain_N() { <body>
    /// <input> }` (a synthetic header line + the replayed session `body` prepended), so the
    /// engine's diagnostic line is offset by that prefix; subtract it so an error points at
    /// the line the user actually typed.  Only the wrapped paths call this — a top-level
    /// **definition** is parsed directly (no wrapper), so its lines are already input-relative.
    /// `<repl>`-only and clamped, so an underflow leaves the line at 1 rather than wrapping.
    ///
    /// For diagnostics at or below `prefix` (inside the synthetic header or replayed
    /// session body): non-errors are dropped so warnings from earlier bindings do not
    /// surface when the current input fails to compile, while errors are kept so a
    /// compilation failure is never silent.
    fn map_input_lines(&self, diags: Vec<DiagEntry>) -> Vec<DiagEntry> {
        let prefix = Self::lines_before(&self.body);
        diags
            .into_iter()
            .filter(|d| d.file != "<repl>" || d.line > prefix || d.level >= Level::Error)
            .map(|mut d| {
                if d.file == "<repl>" {
                    d.line = d.line.saturating_sub(prefix).max(1);
                }
                d
            })
            .collect()
    }

    /// Parse one generation fn `fn replmain_N() { <gen_body> }`; when `execute`,
    /// run it.  On a parse error rolls `data` back and returns the diagnostics.
    /// When not executing (a binding), the generation's def is rolled back too —
    /// it lives on only as source in `body`.
    fn compile_generation(
        &mut self,
        gen_body: &str,
        execute: bool,
        debug: bool,
    ) -> Result<(), Vec<DiagEntry>> {
        let own_lines = Self::lines_before(&self.body);
        self.compile_generation_of(gen_body, own_lines, execute, debug)
    }

    /// [`Self::compile_generation`], the first `own_lines` of whose text the session wrote.
    fn compile_generation_of(
        &mut self,
        gen_body: &str,
        own_lines: u32,
        execute: bool,
        debug: bool,
    ) -> Result<(), Vec<DiagEntry>> {
        let next = self.counter + 1;
        let name = format!("replmain_{next}");
        let src = format!("fn {name}() {{\n{gen_body}}}\n");
        let sp = self.savepoint();
        let pre_diag = self.parser.diagnostics.entries().len();
        self.parse_wrapped(&src, own_lines);
        // Only this call's diagnostics — `Diagnostics::level` is monotonic.
        let produced: Vec<DiagEntry> = self.parser.diagnostics.entries()[pre_diag..].to_vec();
        if produced.iter().any(|e| e.level >= Level::Error) {
            // The lexer clears its diagnostics per parse_str, so this error does
            // not leak into the next input — the session stays usable after a typo.
            self.rewind(sp);
            return Err(produced);
        }
        self.counter = next;
        if execute {
            // scopes::check assigns slots + does lifetime analysis (the real
            // pipeline runs it between parse and byte_code; without it locals get
            // no slot and execution underflows).  A fresh State per input avoids
            // re-locking `CONST_STORE` on a reused State and isolates any runtime
            // panic to the throwaway clone.
            crate::scopes::check(&mut self.parser.data, &mut self.parser.database);
            let mut state = self.runnable_state();
            // Apply the session's breakpoints to this run.  In stepping mode a hit
            // *suspends* execution; otherwise it records-and-continues.  Only on a
            // real observing run (`debug`), not value-render re-runs (`:vars`,
            // snapshot validation).
            if debug && !self.breakpoints.is_empty() {
                self.apply_breakpoints(&mut state);
            }
            // Stepping installs the debugger even with no breakpoint set: a run with none
            // can still be PAUSED from outside (a DAP `pause`, `debugger::INTERRUPT`), and
            // only a run under the debugger checks for one.  One branch per op, in a debug
            // session only.
            if debug && self.stepping {
                state.enable_stepping();
            }
            self.trace_output.clear();
            state.execute_argv(&name, &self.parser.data, &[]);
            if debug && state.is_paused() {
                // Suspended at a breakpoint (interactive stepping): hold the live
                // state so the caller can inspect / edit / step it.  The gen def
                // stays in `data` — its bytecode is what the held state runs — and
                // the observing wrapper's `println` fires when the run is resumed
                // to completion.  Return early; the run is not yet finished.
                self.paused = Some(Box::new(state));
                // Resolve conditional breakpoints and tracepoints before returning
                // so `is_debugging()` reflects whether execution actually stopped.
                self.resolve_pause();
                return Ok(());
            }
            self.keep_output(&mut state);
            if debug {
                self.last_hits = state.debug_hits().to_vec();
                for hit in &self.last_hits {
                    let vars: Vec<String> = hit
                        .locals
                        .iter()
                        .map(|(n, v)| format!("{n} = {v}"))
                        .collect();
                    println!("⏸ break in {} | {}", hit.function, vars.join(", "));
                }
            }
            // A failed `assert`, `panic(…)`, or a fault-site opcode is captured
            // here (execution stops cleanly, no Rust panic) rather than thrown —
            // surface it as an error instead of silently swallowing it.  Roll the
            // throwaway gen back so the failed line leaves no def behind.
            if let Some(err) = state.database.runtime_error.take() {
                self.stopped_early = Some(StoppedEarly::by(&err));
                self.rewind(sp);
                return Err(vec![err.to_diag_entry()]);
            }
        } else {
            self.rewind(sp);
        }
        Ok(())
    }

    /// Store `var`'s snapshot `lit` as the binding `var = lit`: appended to `body`, filed in the
    /// session store as `materialized` (the record it replaces is released, so a long session
    /// does not grow per re-bind), and persisted as the snapshot, not the source
    /// that produced it.  `false` when the literal does not recompile; the caller falls back.
    fn commit_snapshot(
        &mut self,
        var: &str,
        lit: &str,
        materialized: Option<SessionValue>,
    ) -> bool {
        self.commit_snapshot_as(var, var, lit, materialized)
    }

    /// [`commit_snapshot`](Self::commit_snapshot) with the binding's left side spelled
    /// `head` — `x`, or `x: float` for a typed binding's first snapshot.
    fn commit_snapshot_as(
        &mut self,
        var: &str,
        head: &str,
        lit: &str,
        materialized: Option<SessionValue>,
    ) -> bool {
        let snap = format!("{head} = {lit}");
        let bound = format!("{}{snap};\n", self.body);
        // The whole of it is the session's own text, the literal of a value it holds too.
        if self
            .compile_generation_of(&bound, u32::MAX, false, false)
            .is_err()
        {
            if let Some(v) = materialized {
                self.free_session_value(&v);
            }
            return false;
        }
        self.body = bound;
        // The store never keeps the value of an earlier binding of the name.
        if let Some(old) = self.env.remove(var) {
            self.free_session_value(&old);
        }
        if let Some(v) = materialized {
            self.env.insert(var.to_string(), v);
        }
        self.record_input(&snap);
        true
    }

    /// The literal `var` was last bound to in `body`, when its latest binding is a snapshot.
    fn current_snapshot(&self, var: &str) -> Option<&str> {
        self.body
            .lines()
            .rev()
            .find(|l| Self::binding_name(l).as_deref() == Some(var))
            .and_then(|l| l.split_once(" = "))
            .map(|(_, r)| r.strip_suffix(';').unwrap_or(r))
    }

    /// An input of several statements that binds `bound` at its top level
    /// (`x = 4; println("{x}")`): it runs once, whole, and each name keeps the value it was left
    /// with.  Bound to a value no literal can carry, the input is kept as source and runs now.
    fn eval_line(&mut self, input: &str, bound: &[String]) -> Eval {
        let done = if self.paused.is_none() && self.breakpoints.is_empty() {
            self.run_and_rebind(input, bound)
        } else {
            None
        };
        match done.unwrap_or_else(|| self.keep_as_source(input, true, bound)) {
            Err(diags) => Eval::Error(diags),
            Ok(_) if self.is_debugging() => Eval::Paused,
            Ok(_) => Eval::Ran,
        }
    }

    /// Keep `input` in the session as SOURCE: appended to `body`, replayed by every later
    /// generation, persisted.  `execute` runs it now as well (it has not run yet); a side
    /// effect in it then repeats on a later replay, which is the trade the binding path makes
    /// for a value it cannot snapshot.  The session store then holds no current value for the
    /// variables it `names`, so their records go and a read of them replays.
    fn keep_as_source(
        &mut self,
        input: &str,
        execute: bool,
        names: &[String],
    ) -> Result<Option<String>, Vec<DiagEntry>> {
        let bound = format!("{}{input};\n", self.body);
        match self.compile_generation(&bound, execute, execute) {
            Ok(()) => {
                self.body = bound;
                for n in names {
                    if let Some(old) = self.env.remove(n) {
                        self.free_session_value(&old);
                    }
                }
                self.record_input(input);
                Ok(None)
            }
            Err(diags) => Err(self.map_input_lines(diags)),
        }
    }

    /// Re-bind each variable whose captured literal moved — as a binding is — and release the
    /// record of each that did not (an input that only read it).
    fn rebind_moved(&mut self, snaps: Vec<(String, String, Option<SessionValue>)>) {
        for (n, lit, materialized) in snaps {
            if self.current_snapshot(&n) == Some(lit.as_str()) {
                if let Some(v) = materialized {
                    self.free_session_value(&v);
                }
                continue;
            }
            self.commit_snapshot(&n, &lit, materialized);
        }
    }

    /// The input names a variable no capture can carry (a bare `hash` has no literal form) and
    /// has not run: kept as source when it visibly writes one of `names` ([`writes_var`]),
    /// otherwise left to the observing path (`None`), which shows its value and records
    /// nothing.
    fn unsnapshotable(
        &mut self,
        input: &str,
        names: &[String],
    ) -> Option<Result<Option<String>, Vec<DiagEntry>>> {
        names
            .iter()
            .any(|n| writes_var(input, n))
            .then(|| self.keep_as_source(input, true, names))
    }

    /// loft#1853 — an input that may change session variables IN PLACE (`x += 1`, `s.a = 9`,
    /// `w.sort()`, `bump(x)` through a `&` parameter).  Only definitions and `name = …`
    /// bindings reach `body`, so any other input ran once and its effect on a variable was
    /// gone by the next input.  Here the input runs ONCE, inside a capture that hands back
    /// every bound variable it names — and its own value, when it has one — as one record of
    /// a throwaway struct; each variable whose literal moved is then re-bound to its new
    /// value exactly as a binding is (a snapshot, so no later replay repeats a side effect).
    ///
    /// `None` leaves the input to the observing path: it cannot write ([`may_write`]), names
    /// no bound variable, a variable's type does not resolve, or a breakpoint is armed — a
    /// capture run does not stop at one, and the observing run must.
    fn eval_mutation(&mut self, input: &str) -> Option<Result<Option<String>, Vec<DiagEntry>>> {
        if self.paused.is_some() || !self.breakpoints.is_empty() || !may_write(input) {
            return None;
        }
        self.run_and_rebind(input, &[])
    }

    /// The run of [`eval_mutation`](Self::eval_mutation), for an input that binds `bound` as well:
    /// those names are read at its end beside the variables it names, and it has no value.
    fn run_and_rebind(
        &mut self,
        input: &str,
        bound: &[String],
    ) -> Option<Result<Option<String>, Vec<DiagEntry>>> {
        let idents = expr_idents(input);
        let mut names = bound.to_vec();
        names.extend(
            self.bound_var_names()
                .into_iter()
                .filter(|n| idents.contains(n.as_str()) && !bound.contains(n)),
        );
        if names.is_empty() {
            return None;
        }
        let mut fields = Vec::with_capacity(names.len() + 1);
        // A name bound to a bare `null` has no type a field could be declared with, and one value.
        let mut absent = Vec::new();
        for (i, n) in names.clone().iter().enumerate() {
            let tp = if bound.is_empty() {
                self.infer_type(n)
            } else {
                self.infer_after(input, n)
            };
            if tp.as_deref().is_none_or(|t| t == "null") && binds_null(input, n) {
                absent.push(n.clone());
                names.retain(|o| o != n);
                continue;
            }
            let Some(tp) = tp else {
                return self.unsnapshotable(input, &names);
            };
            let i = i - absent.len();
            fields.push(format!("f{i}: {}", self.declared_type_name(&tp)));
        }
        let value_tp = if bound.is_empty() {
            self.infer_type(input)
        } else {
            None
        }
        .map(|t| self.declared_type_name(&t))
        .filter(|t| !t.is_empty() && t != "void");
        if let Some(t) = &value_tp {
            fields.push(format!("v: {t}"));
        }
        // A record has at least one field.
        fields.push("ran: boolean".to_string());
        let sp = self.savepoint();
        let pre_diag = self.parser.diagnostics.entries().len();
        let def = format!("struct __ReplCap {{ {} }}\n", fields.join(", "));
        self.parser.parse_input(&def, "<repl>");
        if self.parser.diagnostics.entries()[pre_diag..]
            .iter()
            .any(|e| e.level >= Level::Error)
        {
            self.rewind(sp);
            return self.unsnapshotable(input, &names);
        }
        let run = capture_run(input, &names, value_tp.is_some());
        let record = match self.capture_typed(&run, "__ReplCap", false) {
            Capture::Done(lit) => lit,
            Capture::Failed(diags) => {
                self.rewind(sp);
                return Some(Err(self.map_input_lines(diags)));
            }
            Capture::Skip => {
                self.rewind(sp);
                return self.unsnapshotable(input, &names);
            }
        };
        if let Some(v) = self.pending_materialized.take() {
            self.free_session_value(&v);
        }
        // Each field is captured against a body holding the record as a literal, so these
        // runs repeat no part of the input.
        let saved = std::mem::take(&mut self.body);
        self.body = format!("{saved}__repl_cap = {record};\n");
        let mut snaps = Vec::with_capacity(names.len());
        let mut unsnapped = Vec::new();
        for (i, n) in names.iter().enumerate() {
            if let Capture::Done(lit) = self.capture_binding(&format!("__repl_cap.f{i}"), false) {
                snaps.push((n.clone(), lit, self.pending_materialized.take()));
            } else {
                unsnapped.push(n.as_str());
            }
        }
        let value = if value_tp.is_some()
            && let Capture::Done(lit) = self.capture_binding("__repl_cap.v", false)
        {
            if let Some(v) = self.pending_materialized.take() {
                self.free_session_value(&v);
            }
            Some(lit)
        } else {
            None
        };
        self.body = saved;
        self.rewind(sp);
        if unsnapped.iter().any(|n| writes_var(input, n)) {
            // A variable with no literal form (a bare `hash`) that the input writes: it
            // already ran, so it is kept as SOURCE, replayed by every later generation — the
            // binding path's own fallback.  No snapshot is committed, or the replay would
            // apply it twice.  An input that only reads such a variable (`len(h)`) is an
            // observe and records nothing.
            for (_, _, materialized) in snaps {
                if let Some(v) = materialized {
                    self.free_session_value(&v);
                }
            }
            return Some(self.keep_as_source(input, false, &names).map(|_| value));
        }
        snaps.extend(absent.into_iter().map(|n| (n, "null".to_string(), None)));
        self.rebind_moved(snaps);
        Some(Ok(value))
    }

    /// Value-snapshot a binding's RHS: run it **once**, capture its value, and
    /// render it as an own-format loft literal so the binding can be stored as
    /// `name = <literal>` (side-effect-free on every later re-run of `body`).
    /// Returns a [`Capture`]: `Done(literal)` to store the snapshot, `Failed` if
    /// the RHS faulted (surface the error, store nothing), or `Skip` if it is not
    /// capturable (fall back to storing the RHS as source).
    ///
    /// Mechanism ([`capture_typed`](Self::capture_typed)): build
    /// `fn replmain_N() -> <T> { <body> <rhs> }` so the RHS is the trailing return
    /// expression, run it on a throwaway `State`, and read the value off the **stack
    /// top** — where `execute_at` reads its own return, so no new execution entry
    /// point.  Dispatch is on the value's exact [`Type`] (in [`render_capture`]) and
    /// covers **every** type: inline scalars / simple-enum rendered directly, and
    /// `DbRef`-backed heap values (struct, vector, struct-enum) rendered by
    /// `show_loft` on the returned `DbRef`.
    ///
    /// **Text is wrapped in `vector<text>`:** reading a raw text return off the
    /// entry stack accesses freed memory when the value borrows a local `String`
    /// the fn frees on teardown, so a text RHS is captured via a store-resident
    /// single-element `vector<text?>` (the heap path) and unwrapped.
    ///
    /// A binding whose RHS isn't a simple `<name> = <expr>`, or whose value's type
    /// name doesn't resolve, falls back to storing the RHS as source (re-run).
    fn capture_binding(&mut self, rhs: &str, json: bool) -> Capture {
        // `Type::show` is a debug form: it appends a dep-tracking list
        // (`vector<integer>["__vdb_1"]`) and wraps a struct as `ref(P)`.  The
        // cap-fn return type and the `show_loft` schema lookup both need the
        // loft-SOURCE name — so reduce to the base type name.
        let Some(ty_show) = self.infer_type(rhs) else {
            return Capture::Skip;
        };
        let ty = self.declared_type_name(&ty_show);
        // Returning a `text` or `text?` directly from a synthetic entry fn and
        // reading `Str` off the stack is unsound when the value borrows a local
        // `String` freed on teardown (`+` concat, interpolation, `text[self]`
        // borrow).  Wrap in a single-element `vector<text?>` instead: building the
        // vector copies the bytes into store-resident memory that outlives teardown
        // (`DbRef` heap path), and keeping `?` on the element type preserves null
        // without triggering a store-null warning (loft#1459).
        if ty.strip_suffix('?').unwrap_or(&ty) == "text" {
            // A `text?` needs the same wrapper and a nullable ELEMENT, so the absence
            // survives the round trip (`vector<text>` would take it through (N-Store) and
            // emit a warning into the session for a value the user only asked to look at).
            // The vector is bound to a local first and the local returned: a `vector<τ?>`
            // LITERAL in return position is refused, while the same literal checked against
            // a declared local type is accepted (loft#1476).
            let (ret, body) = if ty.ends_with('?') {
                (
                    "vector<text?>",
                    format!("__cap_text: vector<text?> = [({rhs})];\n__cap_text"),
                )
            } else {
                ("vector<text>", format!("[({rhs})]"))
            };
            let out = match self.capture_typed(&body, ret, json) {
                Capture::Done(lit) => lit
                    .strip_prefix('[')
                    .and_then(|s| s.strip_suffix(']'))
                    .map_or(Capture::Skip, |inner| Capture::Done(inner.to_string())),
                other => other,
            };
            // Retag the materialized `vector<text?>` wrapper as `TextInVector` so
            // reading the binding back from the session store unwraps the single
            // element to a bare text value rather than reporting `["hi"]`.
            if let Some(v) = self.pending_materialized.as_mut() {
                v.shape = SessionShape::TextInVector;
            }
            return out;
        }
        self.capture_typed(rhs, &ty, json)
    }

    /// Run `fn replmain_N() -> <ty> { <body> <rhs> }` once on a throwaway `State`
    /// and render its return value as an own-format literal — the execute-and-read
    /// half of [`capture_binding`].  `ty` is the loft-source return type, used both
    /// for the fn signature and (via [`render_capture`]) for the `show_loft` schema
    /// lookup.  `Skip` if the wrapper doesn't parse/compile, `Failed` if the RHS
    /// faulted (surface it — do not fall back to a re-running source binding), `Done`
    /// with the literal otherwise.
    fn capture_typed(&mut self, rhs: &str, ty: &str, json: bool) -> Capture {
        let next = self.counter + 1;
        let name = format!("replmain_{next}");
        let src = format!("fn {name}() -> {ty} {{\n{}{rhs}\n}}\n", self.body);
        let sp = self.savepoint();
        let pre_diag = self.parser.diagnostics.entries().len();
        self.parse_wrapped(&src, Self::lines_before(&self.body));
        let failed = self.parser.diagnostics.entries()[pre_diag..]
            .iter()
            .any(|e| e.level >= Level::Error);
        if failed {
            self.rewind(sp);
            return Capture::Skip;
        }
        self.counter = next;
        // The value's exact type drives the stack read (the inferred type
        // *string* above is only for the fn signature + the schema lookup).
        let cap_d = self.parser.data.def_nr(&format!("n_{name}"));
        let ret_ty = self.parser.data.def(cap_d).returned.clone();
        // `ty` is the SOURCE spelling and it wrote the fn signature.  A literal says `std::`
        // where the session took a library type's name; JSON has no such name to tell apart.
        let shown = if ty.starts_with("std::") && !json {
            ty.trim_end_matches('?').to_string()
        } else {
            ret_ty.name(&self.parser.data)
        };
        crate::scopes::check(&mut self.parser.data, &mut self.parser.database);
        let mut state = self.runnable_state();
        state.keep_entry_return();
        state.execute_argv(&name, &self.parser.data, &[]);
        self.keep_output(&mut state);
        // The RHS just ran (its side effect happened once).  A fault here is a
        // real binding error — surface it, don't fall back to source (which would
        // re-run the fault on every later observe and poison the session).
        if let Some(err) = state.database.runtime_error.take() {
            self.rewind(sp);
            return Capture::Failed(vec![err.to_diag_entry()]);
        }
        let mut captured = None;
        // The value's store type is asked of the type the parser RESOLVED: its spelling is no key
        // (`vector<text?>` is held as a `vector<text>`, and a session's own `Format` has the
        // library's name), and a lookup by it answered nothing, or the wrong type.
        let row = state.database.noted_type(&self.parser.data, &ret_ty);
        let lit = render_capture(&mut state, &ret_ty, &shown, row, json, &mut captured);
        // Store the captured value in the session store (copying heap records or
        // boxing scalars) so observing reads can serve it directly.
        self.pending_materialized = None;
        match captured {
            Some(Captured::Heap(root)) => self.materialize_into_session(&mut state, root, row),
            Some(Captured::Scalar(v)) => self.box_scalar_into_session(&mut state, &v, ty),
            None => {}
        }
        self.rewind(sp); // discard the throwaway cap gen
        lit.map_or(Capture::Skip, Capture::Done)
    }

    /// Discard a throwaway capture generation: both the definitions and the
    /// schema types its parse added (#618).  Always undo the two together —
    /// rolling back only the definitions strands schema names with no defs
    /// behind them, and the next capture needing the same name aborts.
    /// Mark the session state before a speculative parse, to be restored with
    /// [`rewind`](Self::rewind).  See [`Savepoint`] for why both halves travel
    /// together.
    fn savepoint(&self) -> Savepoint {
        Savepoint {
            defs: self.parser.data.definitions(),
            types: self.parser.database.types_len(),
            #[cfg(debug_assertions)]
            schema: self.parser.database.schema_fingerprint(),
        }
    }

    /// Discard everything parsed since `sp` — the definitions and the schema
    /// types registered for them.
    fn rewind(&mut self, sp: Savepoint) {
        if std::env::var_os("LOFT_TRACE_SCHEMA").is_some() {
            eprintln!(
                "[schema] rewind defs {}->{} types {}->{}",
                self.parser.data.definitions(),
                sp.defs,
                self.parser.database.types_len(),
                sp.types,
            );
        }
        self.parser.data.rollback_to(sp.defs);
        self.parser.database.rollback_types_to(sp.types);
        // A later input's function takes the number of a function that goes.
        self.parser.forget_blocks_from(sp.defs);
        #[cfg(debug_assertions)]
        debug_assert_eq!(
            self.parser.database.schema_fingerprint(),
            sp.schema,
            "a rewound speculative parse must leave the schema exactly as it found it"
        );
    }

    /// [`Self::rewind`] for DECLARATIONS that do not stay, `before` being the definitions as they
    /// were: a refused one can have changed what stood before it (a second `struct` adds its fields
    /// to the first, a method enters its type's table, an overload takes over its name), and a
    /// session goes on where a file ends.
    fn withdraw(&mut self, sp: Savepoint, before: Declared) {
        self.rewind(sp);
        self.parser.data = before.data;
        self.parser.database = before.types;
    }

    /// Everything declared so far, for [`Self::withdraw`].
    fn declared(&self) -> Declared {
        Declared {
            data: self.parser.data.clone(),
            types: self.parser.database.clone(),
        }
    }

    /// Copy `root` into the session store and park the resulting location in
    /// [`pending_materialized`](Self::pending_materialized) for [`eval`](Self::eval)
    /// to file under the bound name.
    ///
    /// The session store is adopted into this run's `State` only for the copy, then
    /// taken straight back out, so it survives the throwaway `State`.  The slot it
    /// lands at is not recorded — it differs run to run and a materialized value's
    /// interior references do not depend on it.
    fn materialize_into_session(&mut self, state: &mut State, root: crate::keys::DbRef, tp: u16) {
        let Some(row) = state.database.types.get(tp as usize) else {
            return;
        };
        let type_name = row.name.clone();
        let slot = self.session_slot(state);
        let copy = state.database.materialize(&root, tp, slot);
        self.session_store = Some(state.database.take_store(slot));
        if copy.rec != 0 {
            self.pending_materialized = Some(SessionValue {
                type_name,
                rec: copy.rec,
                pos: copy.pos,
                shape: SessionShape::Heap,
            });
        }
    }

    /// Box scalar `v` into a 1-field record in the session store so scalar bindings
    /// share the same store-resident representation as heap bindings.
    ///
    /// Bytes are written raw (never via the display literal) so reading the value
    /// back is bit-identical.
    fn box_scalar_into_session(&mut self, state: &mut State, v: &ScalarValue, type_name: &str) {
        let slot = self.session_slot(state);
        let store = &mut state.database.allocations[slot as usize];
        // One header word + one payload word; `pos = 8` is the payload, matching
        // the record shape `Stores::claim` hands out.
        let rec = store.claim(2);
        match v {
            ScalarValue::Integer(n) => {
                store.set_int(rec, 8, *n);
            }
            ScalarValue::Float(f) => {
                store.set_float(rec, 8, *f);
            }
            ScalarValue::Single(f) => {
                store.set_single(rec, 8, *f);
            }
            ScalarValue::Boolean(b) => {
                store.set_int(rec, 8, i64::from(*b));
            }
            ScalarValue::Character(c) => {
                store.set_u32_raw(rec, 8, *c);
            }
            ScalarValue::SimpleEnum(d) => {
                store.set_int(rec, 8, i64::from(*d));
            }
            ScalarValue::Text(s) => {
                // The text's BYTES are copied into the session store (`set_str`
                // claims a record for them there), so the entry owns its
                // characters rather than pointing at the run's memory — the
                // bare-`Str` raw-pointer hazard cannot follow the value here.
                let idx = store.set_str(s);
                store.set_u32_raw(rec, 8, idx);
            }
        }
        self.session_store = Some(state.database.take_store(slot));
        self.pending_materialized = Some(SessionValue {
            type_name: type_name.to_string(),
            rec,
            pos: 8,
            shape: SessionShape::Scalar(v.kind()),
        });
    }

    /// Release a session-store entry whose name has been re-bound.
    ///
    /// `n = n + 1` in a REPL replaces the env entry, and without this the old
    /// record stays claimed forever — a long session's store would grow with
    /// every re-bind. The record is owned SOLELY by the env (nothing else holds a
    /// ref into the session store), so freeing it on replace is safe.
    ///
    /// Nested heap the value owns (sub-records, in-store text) is released by
    /// `remove_claims` first, then the record itself; a boxed scalar owns nothing
    /// except a `Text`'s separate `set_str` record.
    fn free_session_value(&mut self, entry: &SessionValue) {
        let Some(store) = self.session_store.take() else {
            return;
        };
        let mut state = self.new_state(self.parser.database.clone());
        let slot = state.database.adopt_store(store);
        let db = crate::keys::DbRef {
            store_nr: slot,
            rec: entry.rec,
            pos: entry.pos,
        };
        match entry.shape {
            SessionShape::Heap | SessionShape::TextInVector => {
                let tp = state.database.name(&entry.type_name);
                if tp != u16::MAX {
                    state.database.remove_claims(&db, tp);
                }
            }
            SessionShape::Scalar(ScalarKind::Text) => {
                // The characters live in their own `set_str` record; the field
                // holds its index.
                let idx = state.database.store(&db).get_u32_raw(db.rec, db.pos);
                if idx != 0 {
                    state.database.store_mut(&db).delete(idx);
                }
            }
            SessionShape::Scalar(_) => {} // inline bytes, nothing nested
        }
        state.database.store_mut(&db).delete(db.rec);
        self.session_store = Some(state.database.take_store(slot));
    }

    /// Session store's slot in `state`, adopting the carried store or creating one
    /// on the session's first binding.  The caller must take it back out
    /// (`take_store`) before `state` is dropped.
    fn session_slot(&mut self, state: &mut State) -> u16 {
        match self.session_store.take() {
            Some(store) => state.database.adopt_store(store),
            // DEFINED: the resume image writes the session store whole (`Store::defined`).
            None => {
                state
                    .database
                    .database_defined(SESSION_STORE_WORDS)
                    .store_nr
            }
        }
    }

    /// The store type of a value this session holds.  A record's is kept under the name it is
    /// registered with; an enum's variant is kept as its literal says it, so its name is read as
    /// a program reads one: the session's own type first, the library's behind `std::`.
    fn stored_row(&self, entry: &SessionValue) -> u16 {
        let (data, stores) = (&self.parser.data, &self.parser.database);
        if entry.shape == SessionShape::Scalar(ScalarKind::SimpleEnum) {
            let name = entry.type_name.as_str();
            let d = match name.strip_prefix("std::") {
                Some(bare) => data.source_nr(STD_SOURCE, bare),
                None => data.source_nr(crate::data::MAIN_SOURCE, name),
            };
            if d != u32::MAX {
                return data.def(d).known_type();
            }
        }
        stores.name(&entry.type_name)
    }

    /// Read a binding back **from the session store** (not from the replayed body),
    /// rendered own-format.  `None` when the name has no store-resident value (an
    /// unbound name, or a bind the snapshot path declined).
    pub fn env_value(&mut self, name: &str) -> Option<String> {
        let entry = self.env.get(name)?.clone();
        let store = self.session_store.take()?;
        let mut state = self.new_state(self.parser.database.clone());
        let slot = state.database.adopt_store(store);
        let db = crate::keys::DbRef {
            store_nr: slot,
            rec: entry.rec,
            pos: entry.pos,
        };
        let tp = self.stored_row(&entry);
        let out = Self::render_session_value(&mut state, &entry, &db, tp);
        self.session_store = Some(state.database.take_store(slot));
        out
    }

    /// Render one session-store entry in the own-format the replay literal uses —
    /// the two must agree character for character, since that equality is what the
    /// shadow is checked on.
    fn render_session_value(
        state: &mut State,
        entry: &SessionValue,
        db: &crate::keys::DbRef,
        tp: u16,
    ) -> Option<String> {
        let store = state.database.store(db);
        if let SessionShape::Scalar(kind) = entry.shape
            && scalar_is_null(kind, store, db.rec)
        {
            return Some("null".to_string());
        }
        match entry.shape {
            SessionShape::Scalar(ScalarKind::Integer) => Some(store.get_int(db.rec, 8).to_string()),
            SessionShape::Scalar(ScalarKind::Float) => {
                Some(float_literal(store.get_float(db.rec, 8)))
            }
            SessionShape::Scalar(ScalarKind::Single) => {
                Some(format!("{}f", store.get_single(db.rec, 8)))
            }
            SessionShape::Scalar(ScalarKind::Boolean) => Some(
                if store.get_int(db.rec, 8) != 0 {
                    "true"
                } else {
                    "false"
                }
                .to_string(),
            ),
            SessionShape::Scalar(ScalarKind::Character) => {
                char::from_u32(store.get_u32_raw(db.rec, 8)).map(|c| format!("'{c}'"))
            }
            SessionShape::Scalar(ScalarKind::Text) => {
                let idx = store.get_u32_raw(db.rec, 8);
                Some(escape_loft_text(store.get_str(idx)))
            }
            SessionShape::Scalar(ScalarKind::SimpleEnum) => {
                let disc = u8::try_from(store.get_int(db.rec, 8)).unwrap_or(0);
                if tp == u16::MAX {
                    None
                } else {
                    Some(format!(
                        "{}.{}",
                        entry.type_name,
                        state.database.enum_val(tp, disc)
                    ))
                }
            }
            SessionShape::Heap | SessionShape::TextInVector => {
                if tp == u16::MAX {
                    return None;
                }
                let mut s = String::new();
                state.database.show_loft(&mut s, db, tp);
                if entry.shape == SessionShape::TextInVector {
                    // Stored as a single-element `vector<text?>`; unwrap it back to
                    // the bare text literal, matching `capture_binding`.
                    return s
                        .strip_prefix('[')
                        .and_then(|x| x.strip_suffix(']'))
                        .map(str::to_string);
                }
                Some(s)
            }
        }
    }

    /// Load prior names from the session store into their slots in the currently
    /// paused frame, and report the before/after differential per binding.
    ///
    /// Only locals that are BOTH in the env and live in the frame are seeded;
    /// anything else is left alone.  Returns one entry per seeded binding, or an
    /// empty vector when not paused.
    ///
    /// # Panics
    /// Panics if the session store cannot be returned to the session (an
    /// unreachable adopt/take mismatch).
    pub fn seed_paused_frame(&mut self) -> Vec<SeedReport> {
        let Some(mut state) = self.paused.take() else {
            return Vec::new();
        };
        let Some(store) = self.session_store.take() else {
            self.paused = Some(state);
            return Vec::new();
        };
        let slot = state.database.adopt_store(store);
        let data = self.parser.data.clone();
        // What the REPLAY put in the slots, read through the same renderer the
        // debugger's variables panel uses.
        state.refresh_paused_frame(&data);
        let before = Self::render_frame(&state, &data);

        let mut seeded_names = Vec::new();
        // Two names can resolve to the SAME slot: the compiler coalesces the stack
        // slots of locals whose live ranges do not overlap (an assigned-but-never-
        // read local shares with the next one).  Seeding both would silently
        // clobber the first — so seed a slot once and skip the rest.  The skipped
        // name is simply absent from the report, which makes the situation visible
        // to the caller instead of producing a quietly wrong value.
        let mut written: std::collections::HashSet<(u32, u32)> = std::collections::HashSet::new();
        for (name, entry) in self.env.clone() {
            let Some((dest, tp, _is_arg)) = state.frame_slot_addr(&name, &data) else {
                continue; // not a local of this frame
            };
            if !written.insert((dest.rec, dest.pos)) {
                continue; // slot already seeded by another (coalesced) binding
            }
            let src = crate::keys::DbRef {
                store_nr: slot,
                rec: entry.rec,
                pos: entry.pos,
            };
            if Self::seed_one_slot(&mut state, &entry, &src, &dest, &tp) {
                seeded_names.push(name);
            }
        }

        state.refresh_paused_frame(&data);
        let after = Self::render_frame(&state, &data);
        self.session_store = Some(state.database.take_store(slot));
        self.paused = Some(state);

        seeded_names.sort();
        seeded_names
            .into_iter()
            .map(|name| {
                let pick = |m: &std::collections::HashMap<String, String>| {
                    m.get(&name)
                        .cloned()
                        .unwrap_or_else(|| "<unreadable>".into())
                };
                SeedReport {
                    replayed: pick(&before),
                    seeded: pick(&after),
                    name,
                }
            })
            .collect()
    }

    /// The paused frame's locals as a name → rendered-value map.
    ///
    /// A **heap** local is rendered through `eval_frame_heap`, which dereferences
    /// its `DbRef`; the captured frame's own rendering shows the slot's raw words
    /// for those (`P{x:3,y:12884901900}` — a `DbRef` read as fields), which would
    /// make the seed differential compare garbage to garbage.  Same precedence
    /// `frame_value_of` uses.
    fn render_frame(
        state: &State,
        data: &crate::data::Data,
    ) -> std::collections::HashMap<String, String> {
        let mut out: std::collections::HashMap<String, String> = state
            .paused_frame()
            .map(|h| h.locals.iter().cloned().collect())
            .unwrap_or_default();
        let names: Vec<String> = out.keys().cloned().collect();
        for name in names {
            if let Some(heap) = state.eval_frame_heap(&name, false, data) {
                out.insert(name, heap);
            }
        }
        out
    }

    /// Write one session-store value into the frame slot `dest` holds.
    ///
    /// A scalar is written raw (bit-exact, never through its literal). A heap
    /// value is **materialized out of the session store into the run's own heap**
    /// first — the same [`Stores::materialize`](crate::database::Stores::materialize)
    /// chokepoint the bind side uses, run in the other direction — so the frame
    /// gets its own copy and the session's master is never aliased into a slot the
    /// running statement could mutate.
    fn seed_one_slot(
        state: &mut State,
        entry: &SessionValue,
        src: &crate::keys::DbRef,
        dest: &crate::keys::DbRef,
        tp: &Type,
    ) -> bool {
        match entry.shape {
            SessionShape::Heap => {
                let type_id = state.database.name(&entry.type_name);
                if type_id == u16::MAX || !matches!(tp, Type::Reference(_, _) | Type::Vector(_, _))
                {
                    return false;
                }
                // A fresh store in the RUN's heap owns the frame's copy.
                let home = state.database.database(SESSION_STORE_WORDS).store_nr;
                let copy = state.database.materialize(src, type_id, home);
                *state
                    .database
                    .store_mut(dest)
                    .addr_mut::<crate::keys::DbRef>(dest.rec, dest.pos) = copy;
                true
            }
            SessionShape::Scalar(kind) => Self::seed_scalar_slot(state, src, dest, kind),
            // `TextInVector` wraps a text binding inside a single-element vector,
            // which does not match a raw text frame slot's layout.
            SessionShape::TextInVector => false,
        }
    }

    /// Raw slot write for a boxed scalar — bit-exact, no literal round-trip.
    fn seed_scalar_slot(
        state: &mut State,
        src: &crate::keys::DbRef,
        dest: &crate::keys::DbRef,
        kind: ScalarKind,
    ) -> bool {
        // @FR-L-Narrow-Linked — seeding a frame slot is a WRITE of one, and the rule binds
        // writers too: a wide value stored here is read back decoded.
        let store = state.database.store(src);
        match kind {
            ScalarKind::Integer => {
                let v = store.get_int(src.rec, src.pos);
                *state
                    .database
                    .store_mut(dest)
                    .addr_mut::<i64>(dest.rec, dest.pos) = v;
            }
            ScalarKind::Float => {
                let v = store.get_float(src.rec, src.pos);
                *state
                    .database
                    .store_mut(dest)
                    .addr_mut::<f64>(dest.rec, dest.pos) = v;
            }
            ScalarKind::Single => {
                let v = store.get_single(src.rec, src.pos);
                *state
                    .database
                    .store_mut(dest)
                    .addr_mut::<f32>(dest.rec, dest.pos) = v;
            }
            ScalarKind::Boolean => {
                let v = u8::try_from(store.get_int(src.rec, src.pos)).unwrap_or(u8::MAX);
                *state
                    .database
                    .store_mut(dest)
                    .addr_mut::<u8>(dest.rec, dest.pos) = v;
            }
            ScalarKind::Character => {
                let v = store.get_u32_raw(src.rec, src.pos);
                *state
                    .database
                    .store_mut(dest)
                    .addr_mut::<u32>(dest.rec, dest.pos) = v;
            }
            ScalarKind::SimpleEnum => {
                let v = u8::try_from(store.get_int(src.rec, src.pos)).unwrap_or(0);
                *state
                    .database
                    .store_mut(dest)
                    .addr_mut::<u8>(dest.rec, dest.pos) = v;
            }
            // Text requires the owned-`String` / borrowed-`Str` handling used by
            // `set_frame_literal`, so direct byte seeding skips it.
            ScalarKind::Text => return false,
        }
        true
    }

    /// Turn store-backed observing on or off for this session.
    pub fn set_store_observe(&mut self, on: bool) {
        self.store_observe = on;
    }

    /// Whether observing currently reads the session store.
    #[must_use]
    pub fn store_observe(&self) -> bool {
        self.store_observe
    }

    /// How many generations this session has compiled — i.e. how many times the
    /// accumulated body has been replayed.  Observing a store-resident binding
    /// reads directly from the session store without advancing this counter.
    #[must_use]
    pub fn generations(&self) -> u32 {
        self.counter
    }

    /// `input` as the name of a store-resident binding, if that is all it is.
    /// A bare identifier only — anything else is a real expression and still goes
    /// through a generation.
    fn store_resident_name(&self, input: &str) -> Option<String> {
        let name = input.trim();
        if name.is_empty() || !self.env.contains_key(name) {
            return None;
        }
        let mut cs = name.chars();
        let first = cs.next()?;
        if !(first.is_ascii_alphabetic() || first == '_')
            || !cs.all(|c| c.is_alphanumeric() || c == '_')
        {
            return None;
        }
        Some(name.to_string())
    }

    /// Read a binding's value from the session store and render it the way loft
    /// **displays** it (`hi`, `{x:7,y:9}`, `3`) — matching echo and `:vars` — as
    /// opposed to [`env_value`](Self::env_value)'s own-format literal (`"hi"`,
    /// `P{x:7,y:9}`, `3.0`) returned by `value_of`.
    pub fn env_display(&mut self, name: &str) -> Option<String> {
        let entry = self.env.get(name)?.clone();
        let store = self.session_store.take()?;
        let mut state = self.new_state(self.parser.database.clone());
        let slot = state.database.adopt_store(store);
        let db = crate::keys::DbRef {
            store_nr: slot,
            rec: entry.rec,
            pos: entry.pos,
        };
        let tp = self.stored_row(&entry);
        let out = Self::render_session_display(&mut state, &entry, &db, tp);
        self.session_store = Some(state.database.take_store(slot));
        out
    }

    /// The display form of one session-store entry (see [`env_display`]).
    fn render_session_display(
        state: &mut State,
        entry: &SessionValue,
        db: &crate::keys::DbRef,
        tp: u16,
    ) -> Option<String> {
        let store = state.database.store(db);
        // `@FR-F-Render`: a null shows as the word, and a null character as nothing.
        if let SessionShape::Scalar(kind) = entry.shape
            && scalar_is_null(kind, store, db.rec)
        {
            return Some(if kind == ScalarKind::Character {
                String::new()
            } else {
                "null".to_string()
            });
        }
        match entry.shape {
            SessionShape::Scalar(ScalarKind::Integer) => Some(store.get_int(db.rec, 8).to_string()),
            // Display drops the own-format decimal point: `3.0` shows as `3`.
            SessionShape::Scalar(ScalarKind::Float) => Some(store.get_float(db.rec, 8).to_string()),
            SessionShape::Scalar(ScalarKind::Single) => {
                Some(store.get_single(db.rec, 8).to_string())
            }
            SessionShape::Scalar(ScalarKind::Boolean) => Some(
                if store.get_int(db.rec, 8) != 0 {
                    "true"
                } else {
                    "false"
                }
                .to_string(),
            ),
            // Display is the bare character / bare text — no quotes.
            SessionShape::Scalar(ScalarKind::Character) => {
                char::from_u32(store.get_u32_raw(db.rec, 8)).map(|c| c.to_string())
            }
            SessionShape::Scalar(ScalarKind::Text) => {
                Some(store.get_str(store.get_u32_raw(db.rec, 8)).to_string())
            }
            // Display is the variant alone, without the enum's name.
            SessionShape::Scalar(ScalarKind::SimpleEnum) => {
                let disc = u8::try_from(store.get_int(db.rec, 8)).unwrap_or(0);
                if tp == u16::MAX {
                    None
                } else {
                    Some(state.database.enum_val(tp, disc).to_string())
                }
            }
            // A `text` binding is physically a 1-element `vector<text?>`, and the
            // native renderer quotes a vector's text elements (`["hi"]`), so
            // unwrapping it yields `"hi"` where display mode prints `hi`.  Decline
            // here so display reads fall back to replay; `env_value` is unaffected
            // because own-format is quoted.
            SessionShape::TextInVector => None,
            SessionShape::Heap => {
                if tp == u16::MAX {
                    return None;
                }
                let mut out = String::new();
                state.database.show(&mut out, db, tp, false);
                Some(out)
            }
        }
    }

    /// Layout key this session's stored values depend on.
    ///
    /// `layout_algo_hash` folds the record sizes, field byte positions, narrow-int
    /// encodings, collection strides AND the host endianness of every type the env
    /// references.  If any of those differ — a different loft build, a changed
    /// struct, a different-endian machine — the key changes and the image is
    /// refused.  `None` when a referenced type fails to resolve, which also refuses
    /// the image.
    fn env_layout_key(&self) -> Option<u64> {
        let mut roots: Vec<u16> = Vec::new();
        for entry in self.env.values() {
            let tp = self.stored_row(entry);
            if tp == u16::MAX {
                // A scalar's type name is not a schema type; it carries no layout.
                if matches!(entry.shape, SessionShape::Scalar(_)) {
                    continue;
                }
                return None;
            }
            roots.push(tp);
        }
        roots.sort_unstable();
        roots.dedup();
        Some(self.parser.database.layout_algo_hash(&roots))
    }

    /// Write the session's store-resident values to `path` as a resume image: a
    /// header, the layout key, the binding environment, and the session store's
    /// raw arena.
    ///
    /// Returns `false` (writing nothing) when there is nothing to save.
    ///
    /// # Errors
    /// Returns the I/O error if the image cannot be written.
    pub fn save_session_image(&self, path: &Path) -> std::io::Result<bool> {
        let (Some(store), Some(key)) = (self.session_store.as_ref(), self.env_layout_key()) else {
            return Ok(false);
        };
        if self.env.is_empty() {
            return Ok(false);
        }
        let mut out: Vec<u8> = Vec::new();
        out.extend_from_slice(SESSION_IMAGE_MAGIC);
        out.extend_from_slice(&SESSION_IMAGE_VERSION.to_le_bytes());
        out.extend_from_slice(&key.to_le_bytes());
        let mut names: Vec<&String> = self.env.keys().collect();
        names.sort(); // deterministic image bytes
        out.extend_from_slice(&(names.len() as u32).to_le_bytes());
        for name in names {
            let e = &self.env[name];
            for text in [name.as_str(), e.type_name.as_str()] {
                out.extend_from_slice(&(text.len() as u32).to_le_bytes());
                out.extend_from_slice(text.as_bytes());
            }
            out.extend_from_slice(&e.rec.to_le_bytes());
            out.extend_from_slice(&e.pos.to_le_bytes());
            let (tag, kind) = shape_tags(e.shape);
            out.push(tag);
            out.push(kind);
        }
        let bytes = store.raw_bytes();
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(bytes);
        crate::file_access::write(path, &out)?;
        Ok(true)
    }

    /// Restore an image written by [`save_session_image`](Self::save_session_image).
    ///
    /// **Fail-closed by construction.** Every way the image can be wrong — absent,
    /// truncated, wrong magic or version, a layout key that does not match this
    /// build's schema, or a store arena `Store::from_bytes` rejects — returns a
    /// [`ImageLoad`] refusal and leaves the session **untouched**, so the caller
    /// falls back to a fresh session (or to text-replay resume).  The image is
    /// never partially applied and a mismatch never miscomputes.
    ///
    /// The caller must have replayed the session's **type definitions** first: the
    /// layout key is computed against the current schema, so an image referencing
    /// a struct this session has not defined is refused.
    pub fn load_session_image(&mut self, path: &Path) -> ImageLoad {
        let Ok(bytes) = crate::file_access::read(path) else {
            return ImageLoad::Missing;
        };
        let Some((env, store_bytes, key)) = Self::decode_session_image(&bytes) else {
            return ImageLoad::Malformed;
        };
        // Build the candidate env FIRST so the layout key is computed over exactly
        // the types the image references, then compare against this build.
        let saved_env = std::mem::replace(&mut self.env, env);
        let matches = self.env_layout_key() == Some(key);
        if !matches {
            self.env = saved_env; // untouched — nothing was applied
            return ImageLoad::SchemaMismatch;
        }
        let Some(store) = crate::store::Store::from_bytes(&store_bytes) else {
            self.env = saved_env;
            return ImageLoad::Malformed;
        };
        self.session_store = Some(store);
        ImageLoad::Loaded
    }

    /// Parse an image into `(env, store bytes, layout key)`; `None` on anything
    /// malformed.  Pure decoding — it applies nothing.
    fn decode_session_image(
        bytes: &[u8],
    ) -> Option<(
        std::collections::HashMap<String, SessionValue>,
        Vec<u8>,
        u64,
    )> {
        let mut at = 0usize;
        let take = |at: &mut usize, n: usize| -> Option<&[u8]> {
            let end = at.checked_add(n)?;
            let out = bytes.get(*at..end)?;
            *at = end;
            Some(out)
        };
        if take(&mut at, SESSION_IMAGE_MAGIC.len())? != SESSION_IMAGE_MAGIC {
            return None;
        }
        let version = u32::from_le_bytes(take(&mut at, 4)?.try_into().ok()?);
        if version != SESSION_IMAGE_VERSION {
            return None;
        }
        let key = u64::from_le_bytes(take(&mut at, 8)?.try_into().ok()?);
        let count = u32::from_le_bytes(take(&mut at, 4)?.try_into().ok()?) as usize;
        let mut env = std::collections::HashMap::with_capacity(count);
        for _ in 0..count {
            let mut text = || -> Option<String> {
                let n = u32::from_le_bytes(take(&mut at, 4)?.try_into().ok()?) as usize;
                String::from_utf8(take(&mut at, n)?.to_vec()).ok()
            };
            let name = text()?;
            let type_name = text()?;
            let rec = u32::from_le_bytes(take(&mut at, 4)?.try_into().ok()?);
            let pos = u32::from_le_bytes(take(&mut at, 4)?.try_into().ok()?);
            let tag = *take(&mut at, 1)?.first()?;
            let kind = *take(&mut at, 1)?.first()?;
            let shape = shape_from_tags(tag, kind)?;
            env.insert(
                name,
                SessionValue {
                    type_name,
                    rec,
                    pos,
                    shape,
                },
            );
        }
        let len = u32::from_le_bytes(take(&mut at, 4)?.try_into().ok()?) as usize;
        let store_bytes = take(&mut at, len)?.to_vec();
        Some((env, store_bytes, key))
    }

    /// Evaluate one line and **return** its rendered value instead of printing it:
    /// the in-process eval API for an embedder or a GUI.
    ///
    /// `Ok(Some(text))` for an expression that produced a value, `Ok(None)` for a
    /// statement that did not (a binding, a definition, a `print`), and `Err` with
    /// the diagnostics on a parse or runtime error. The session advances exactly
    /// as it would through [`eval`](Self::eval) — this is the same evaluation, with
    /// the value handed back rather than written to stdout.
    ///
    /// Bare names with store-resident values are answered directly from the
    /// session store without replaying `body`.
    ///
    /// # Errors
    /// Returns the diagnostics when the input does not parse or the run faults.
    pub fn eval_value(&mut self, input: &str) -> Result<Option<String>, Vec<DiagEntry>> {
        if crate::source_scan::statement_incomplete(input) {
            return Ok(None);
        }
        // A bare name with a store-resident value: answer from the store, no
        // generation compiled (the arc-E flip, used here regardless of the
        // observe flag — this API has no stdout to keep byte-identical).
        if self.paused.is_none()
            && let Some(name) = self.store_resident_name(input)
            && let Some(v) = self.env_value(&name)
        {
            return Ok(Some(v));
        }
        // A binding / definition advances the session but yields no value.
        if Parser::starts_top_level_def(input) || Self::binding_name(input).is_some() {
            return match self.eval(input) {
                Eval::Error(diags) => Err(diags),
                _ => Ok(None),
            };
        }
        // loft#1853 — an input that may change a session variable in place.
        if let Some(done) = self.eval_mutation(input) {
            return done;
        }
        // Otherwise it is an expression: render it.
        Ok(self.value_of(input))
    }

    /// How many records the session store currently holds (`0` before the first
    /// binding).  Exposed so the re-bind growth guard can assert that orphaned
    /// records are released; the arena's byte size is pre-allocated and therefore
    /// says nothing.
    #[must_use]
    pub fn session_store_records(&self) -> usize {
        self.session_store
            .as_ref()
            .map_or(0, crate::store::Store::claims_count)
    }

    /// Names that currently have a store-resident value.
    #[must_use]
    pub fn env_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.env.keys().cloned().collect();
        names.sort();
        names
    }

    /// If `input` is a simple binding `<name> = <expr>` or `<name>: <type> = <expr>` (not
    /// `==`/`+=`/…), return the bound name.  The caller echoes it as a trailing read so the
    /// variable keeps a stack slot in this and every later generation (an unused binding
    /// would otherwise have its slot elided).
    fn binding_name(input: &str) -> Option<String> {
        Self::binding_parts(input).map(|(name, _)| name)
    }

    /// The bound name of a binding, and the type it declares when it is written
    /// `<name>: <type> = <expr>`.  A typed binding keeps its type in the snapshot, so
    /// `x: float = 1` stays a `float` rather than becoming the `1` its literal reads as.
    fn binding_parts(input: &str) -> Option<(String, Option<String>)> {
        let t = input.trim_start();
        let name: String = t
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        let rest = t[name.len()..].trim_start();
        if let Some(after) = rest.strip_prefix(':')
            && !after.starts_with(':')
            && let Some((ty, rhs)) = after.split_once('=')
            && !rhs.starts_with('=')
            && !ty.trim().is_empty()
            && name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        {
            return Some((name, Some(ty.trim().to_string())));
        }
        Self::untyped_binding_name(input).map(|n| (n, None))
    }

    fn untyped_binding_name(input: &str) -> Option<String> {
        let t = input.trim_start();
        let name: String = t
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        let first = name.chars().next()?;
        if !(first.is_ascii_alphabetic() || first == '_') {
            return None;
        }
        let rest = t[name.len()..].trim_start();
        let mut cs = rest.chars();
        // A single `=` (assignment), not `==` (comparison).
        if cs.next() == Some('=') && cs.next() != Some('=') {
            Some(name)
        } else {
            None
        }
    }

    /// Compile the current session and emit one introspection `section`
    /// (bytecode / slots / types) to stdout, optionally restricted to
    /// named functions — the engine behind the REPL's `:bytecode` /
    /// `:slots` commands.
    pub fn introspect(&mut self, section: Section, fn_filter: Vec<String>) {
        crate::scopes::check(&mut self.parser.data, &mut self.parser.database);
        let mut state = self.new_state(self.parser.database.clone());
        compile::byte_code(&mut state, &mut self.parser.data);
        let end_def = self.parser.data.definitions();
        let opts = Options {
            sections: vec![section],
            fn_filter,
            ..Options::new()
        };
        let _ =
            crate::interp::introspect::emit_all(&mut self.parser.data, &mut state, end_def, &opts);
    }

    /// `:ops <Type>` — what a type can be written with: each operator and the
    /// definition behind it (`operator` methods, or the stdlib's own for a built-in
    /// type), the `[ ]` forms it supports, and the interfaces it meets.  Text, for the REPL.
    #[must_use]
    pub fn ops_text(&self, ty: &str) -> String {
        crate::doc_site::type_capabilities(&self.parser, ty).map_or_else(
            || {
                format!(
                    "no type `{ty}` in scope — `:ops integer`, `:ops text`, `:ops <YourType>`\n"
                )
            },
            |c| crate::doc_site::caps_text(&c),
        )
    }

    /// `:doc <name>` — a feature (`@F2`, `??`, `match`), then a function, type or
    /// method in scope (its signature and doc, read where it is defined — the hover's own
    /// route), then a library function (`time::now`) or a library from the registry index
    /// already on this machine.
    #[must_use]
    pub fn doc_text(&self, query: &str, stdlib_dir: &str) -> String {
        use std::fmt::Write as _;
        let width = crate::repl_doc::WIDTH;
        let entries = crate::repl_doc::find_entries(query);
        if !entries.is_empty() {
            return entries
                .iter()
                .map(|e| crate::repl_doc::entry_text(e, width))
                .collect::<Vec<_>>()
                .join("\n");
        }
        let (lib, name) = query.split_once("::").map_or(("", query), |(l, n)| (l, n));
        if lib.is_empty() {
            let hovers = crate::lsp::lookup_in(&self.parser.data, name, "", "<repl>", stdlib_dir);
            if !hovers.is_empty() {
                let mut out = String::new();
                for h in hovers {
                    out.push_str(&crate::doc_render::item_text(
                        &crate::doc_render::Item {
                            sig: &h.signature,
                            doc: &h.doc.join("\n"),
                        },
                        width,
                    ));
                    let _ = writeln!(out, "  — {}:{}\n", h.def_file, h.def_line);
                }
                return out;
            }
        }
        #[cfg(feature = "registry")]
        if let Ok(idx) = cached_index() {
            let idx = &idx;
            if !lib.is_empty() {
                let probe = format!("fn {name}(");
                if let Some(v) = idx
                    .packages
                    .get(lib)
                    .and_then(|p| crate::registry_index::find_best_version(p, "*", false))
                {
                    let hits: Vec<_> = v.api.iter().filter(|i| i.sig.contains(&probe)).collect();
                    if !hits.is_empty() {
                        return hits
                            .iter()
                            .map(|i| {
                                crate::doc_render::item_text(
                                    &crate::doc_render::Item {
                                        sig: &i.sig,
                                        doc: &i.doc,
                                    },
                                    width,
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                    }
                }
            } else if let Some(pkg) = idx.packages.get(name)
                && let Some(v) = crate::registry_index::find_best_version(pkg, "*", false)
            {
                let mut out = format!("{name} {} — library\n", v.semver);
                if let Some(desc) = pkg.description.as_deref() {
                    out.push_str(&crate::doc_render::wrap(desc, width, "  "));
                }
                let _ = writeln!(
                    out,
                    "  {} public item(s) · `:api {name}` lists them · `loft install {name}` fetches it",
                    v.api.len()
                );
                return out;
            }
        }
        format!("nothing named `{query}` — `:features` and `:libs` list what there is\n")
    }

    /// Print the user-defined functions entered this session (name + return
    /// type), to stdout — the `:fns` command.  Synthetic generation wrappers
    /// (`repl_*` / `replmain_*`) and stdlib functions are excluded.
    pub fn list_fns(&self) {
        let data = &self.parser.data;
        for d in 0..data.definitions() {
            let def = data.def(d);
            let def_body = data.body(d);
            if def.def_type != DefType::Function
                || !def.name.starts_with("n_")
                || def.name.starts_with("n_repl")
                || def.position.file != "<repl>"
            {
                continue;
            }
            let user = def.name.strip_prefix("n_").unwrap_or(&def.name);
            let ret = def.returned.show(data, &def_body.variables);
            println!("{user} -> {ret}");
        }
    }

    /// The identifiers Tab completion offers (the `:`-commands are added by the
    /// completer itself): every global function (user + stdlib, operators
    /// excluded), every struct/enum/base-type name, and the variables bound this
    /// session.  Synthetic and operator definitions are filtered out by
    /// [`is_plain_ident`].  Sorted + deduped; recomputed by the interactive loop
    /// after each input.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn completion_names(&self) -> Vec<String> {
        let data = &self.parser.data;
        let mut names: Vec<String> = Vec::new();
        for d in 0..data.definitions() {
            let def = data.def(d);
            match def.def_type {
                DefType::Function => {
                    // Operators and methods (`t_…`) aren't called by bare name.
                    if def.is_operator() {
                        continue;
                    }
                    if let Some(n) = def.name.strip_prefix("n_")
                        && !n.starts_with("repl")
                        && is_plain_ident(n)
                    {
                        names.push(n.to_string());
                    }
                }
                DefType::Struct | DefType::Enum | DefType::Type if is_plain_ident(&def.name) => {
                    names.push(def.name.clone());
                }
                _ => {}
            }
        }
        names.extend(self.bound_var_names());
        names.sort();
        names.dedup();
        names
    }

    /// The full completion model for the current session: the bare-identifier
    /// [`completion_names`](Self::completion_names) plus dotted-access `members`.
    /// A receiver's members are what may follow `receiver.`:
    ///
    /// - a **variable** → its type's methods (each rendered `method(` so the
    ///   completion shows it is callable and leaves the cursor inside the call),
    ///   plus, if the type is a struct, its field names (bare — a field names a
    ///   value, not a call);
    /// - an **enum type** name → its variant names (`Color.Red`, bare).
    ///
    /// Rebuilt by the interactive loop after each input.  `&mut` because
    /// resolving each variable's type runs a throwaway, rolled-back
    /// type-inference probe (no execution).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn completion_model(&mut self) -> CompletionModel {
        let names = self.completion_names();
        // Resolve variable types first (a `&mut` probe) before borrowing the
        // schema immutably below.
        let var_types = self.infer_var_types();
        let mut members: HashMap<String, Vec<String>> = HashMap::new();
        let data = &self.parser.data;
        let db = &self.parser.database;
        // Enum *type* names → their variant names (for `Color.Red` qualified
        // access).  Struct *type* names get no members — a struct is built with
        // `Type{…}`, not dotted — so only enums are added here.
        for d in 0..data.definitions() {
            let def = data.def(d);
            if def.def_type == DefType::Enum && is_plain_ident(&def.name) {
                let tp = db.name(&def.name);
                if tp != u16::MAX
                    && let Parts::Enum(variants) = &db.types[tp as usize].parts
                {
                    let mut vs: Vec<String> = variants.iter().map(|(_, n)| n.clone()).collect();
                    vs.sort();
                    members.insert(def.name.clone(), vs);
                }
            }
        }
        // *Variables* → their type's methods (`method(`) plus, for a struct, its
        // fields (bare).  The type name comes from `Type::name` — the SAME name
        // methods register under (`t_<len><name>_<method>`), so the lookup
        // matches for structs, text, vectors, and every base type uniformly.
        for (var, ty) in &var_types {
            let tname = ty.name(data);
            let mut ms: Vec<String> = methods_for_type(data, &tname);
            let tp = db.name(&tname);
            if tp != u16::MAX
                && let Parts::Struct(fields) = &db.types[tp as usize].parts
            {
                ms.extend(fields.iter().map(|f| f.name.clone()));
            }
            if !ms.is_empty() {
                ms.sort();
                ms.dedup();
                members.insert(var.clone(), ms);
            }
        }
        CompletionModel { names, members }
    }

    /// Infer the static type of every bound variable in a *single* probe: build
    /// `fn replmain_N() { <body> __cmpl0 = v0; … }`, read each temp's inferred
    /// type from the function's variable table, and roll the probe back — one
    /// parse for all variables.  Returns `var → Type` (the type indices it holds
    /// point at definitions that predate, and so survive, the rollback); a
    /// variable whose type can't be read is omitted.  Compile-time only —
    /// nothing executes, so a side-effecting binding does not run here.
    #[cfg(not(target_arch = "wasm32"))]
    fn infer_var_types(&mut self) -> HashMap<String, Type> {
        use std::fmt::Write;
        let vars = self.bound_var_names();
        let mut out = HashMap::new();
        if vars.is_empty() {
            return out;
        }
        let name = format!("replmain_{}", self.counter + 1);
        let mut probe = self.body.clone();
        for (i, v) in vars.iter().enumerate() {
            let _ = writeln!(probe, "__cmpl{i} = {v};");
        }
        let src = format!("fn {name}() {{\n{probe}}}\n");
        let sp = self.savepoint();
        let pre_diag = self.parser.diagnostics.entries().len();
        self.parse_wrapped(&src, Self::lines_before(&self.body));
        let failed = self.parser.diagnostics.entries()[pre_diag..]
            .iter()
            .any(|e| e.level >= Level::Error);
        if !failed {
            let d = self.parser.data.def_nr(&format!("n_{name}"));
            if d != u32::MAX {
                let def = self.parser.data.def(d);
                let def_body = self.parser.data.body(d);
                let v = &def_body.variables;
                for i in 0..v.count() {
                    if let Some(idx) = v
                        .name(i)
                        .strip_prefix("__cmpl")
                        .and_then(|s| s.parse::<usize>().ok())
                        && let Some(src_var) = vars.get(idx)
                    {
                        out.insert(src_var.clone(), v.tp(i).clone());
                    }
                }
            }
        }
        self.rewind(sp);
        out
    }

    /// The variables bound this session, each once in first-seen order (a rebind
    /// keeps the original position).  Derived from the binding lines accumulated
    /// in `body`.  Feeds both `:vars` and Tab completion.
    fn bound_var_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for line in self.body.lines() {
            if let Some(name) = Self::binding_name(line)
                && !names.contains(&name)
            {
                names.push(name);
            }
        }
        names
    }

    /// Print each session variable and its current value (`name = value`, in
    /// loft's native rendering) to stdout — the `:vars` command.  Returns
    /// `Ok(false)` when nothing is bound (the caller reports it) or `Ok(true)`
    /// once values are printed.  Answers from the session store when every bound
    /// name has a store-resident value, falling back to replaying `body` otherwise.
    ///
    /// # Errors
    /// Returns the diagnostics if realising a value raises a parse or runtime
    /// error.
    pub fn show_vars(&mut self) -> Result<bool, Vec<DiagEntry>> {
        use std::fmt::Write;
        let names = self.bound_var_names();
        if names.is_empty() {
            return Ok(false);
        }
        // Answer from the session store when EVERY bound name has a displayable
        // value there.  All-or-nothing on purpose: a name the snapshot path
        // declined has no store entry, and printing a partial list from one source
        // and the rest from another would be worse than replaying.
        if self.store_observe {
            let mut lines = Vec::with_capacity(names.len());
            for n in &names {
                let Some(v) = self.env_display(n) else {
                    lines.clear();
                    break;
                };
                lines.push(format!("{n} = {v}"));
            }
            if lines.len() == names.len() {
                for line in lines {
                    println!("{line}");
                }
                return Ok(true);
            }
        }
        // Append one `println("name = {name}")` per variable after the body, so
        // a single run renders every current value through the same path a bare
        // expression uses.
        let mut gen_src = self.body.clone();
        for n in &names {
            // A name bound to nothing but `null` has no type to be printed at.
            let shown = if self.current_snapshot(n) == Some("null")
                && self.infer_type(n).as_deref() == Some("null")
            {
                "null".to_string()
            } else {
                format!("{{{n}}}")
            };
            let _ = writeln!(gen_src, "println(\"{n} = {shown}\");");
        }
        self.compile_generation(&gen_src, true, false)?;
        Ok(true)
    }

    /// Infer the static type of `expr` against the current session, without
    /// running it — the `:type` command.  Returns the rendered type, or `None`
    /// if it doesn't type-check.  Compile-time only: it binds `expr` to a temp
    /// in a throwaway generation, reads the temp's inferred type from the
    /// function's variable table, and rolls the probe back — no execution.
    pub fn infer_type(&mut self, expr: &str) -> Option<String> {
        self.infer_after("", expr)
    }

    /// [`infer_type`](Self::infer_type) of `expr` where the statements of `input` have run.
    fn infer_after(&mut self, input: &str, expr: &str) -> Option<String> {
        let name = format!("replmain_{}", self.counter + 1);
        let probe = format!("{}{input};\n__t = {expr};\n", self.body);
        let src = format!("fn {name}() {{\n{probe}}}\n");
        let sp = self.savepoint();
        let pre_diag = self.parser.diagnostics.entries().len();
        self.parse_wrapped(&src, Self::lines_before(&self.body));
        let failed = self.parser.diagnostics.entries()[pre_diag..]
            .iter()
            .any(|e| e.level >= Level::Error);
        let result = if failed {
            None
        } else {
            let d = self.parser.data.def_nr(&format!("n_{name}"));
            if d == u32::MAX {
                None
            } else {
                let def = self.parser.data.def(d);
                let def_body = self.parser.data.body(d);
                let vars = &def_body.variables;
                let mut found = None;
                for i in 0..vars.count() {
                    if vars.name(i) == "__t" {
                        let show = vars.tp(i).show(&self.parser.data, vars);
                        found = Some(self.reached_name(vars.tp(i), show));
                        break;
                    }
                }
                found
            }
        };
        self.rewind(sp); // discard the probe def
        result
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod completion_tests {
    use super::{CompletionModel, complete_word};
    use std::collections::HashMap;

    /// A model mirroring a session with globals `Point dbl print println x`; a
    /// struct variable `p` with a method `scale` and fields `{x, y}`; a text
    /// variable `s` with methods `{length, starts_with}`; and an enum type
    /// `Color{Red, Green, Blue}`.  `names` is pre-sorted, as `completion_names`
    /// returns it; each `members` list is sorted with methods rendered `name(`,
    /// as `completion_model` builds them.
    fn model() -> CompletionModel {
        let names = ["Point", "dbl", "print", "println", "x"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let members = HashMap::from([
            (
                "p".to_string(),
                vec!["scale(".to_string(), "x".to_string(), "y".to_string()],
            ),
            (
                "s".to_string(),
                vec!["length(".to_string(), "starts_with(".to_string()],
            ),
            (
                "Color".to_string(),
                vec!["Blue".to_string(), "Green".to_string(), "Red".to_string()],
            ),
        ]);
        CompletionModel { names, members }
    }

    #[test]
    fn completes_identifier_prefix() {
        let (start, out) = complete_word(&model(), "pr", 2);
        assert_eq!(start, 0);
        assert_eq!(out, vec!["print".to_string(), "println".to_string()]);
    }

    /// Only the word under the cursor is replaced, not the whole line.
    #[test]
    fn completes_word_mid_line() {
        let line = "1 + db";
        let (start, out) = complete_word(&model(), line, line.len());
        assert_eq!(start, 4); // "db" begins at byte 4
        assert_eq!(out, vec!["dbl".to_string()]);
    }

    #[test]
    fn completes_colon_command() {
        let (start, out) = complete_word(&model(), ":by", 3);
        assert_eq!(start, 1); // replace after the ':'
        assert_eq!(out, vec!["bytecode".to_string()]);
    }

    /// A `:command` with an argument falls through to identifier completion of
    /// the argument (e.g. `:slots db` completes a fn name).
    #[test]
    fn colon_command_arg_completes_identifier() {
        let line = ":slots db";
        let (start, out) = complete_word(&model(), line, line.len());
        assert_eq!(start, 7);
        assert_eq!(out, vec!["dbl".to_string()]);
    }

    /// A stray Tab with no prefix offers nothing (rather than every name).
    #[test]
    fn empty_prefix_yields_nothing() {
        let (_start, out) = complete_word(&model(), "1 + ", 4);
        assert!(out.is_empty(), "{out:?}");
    }

    // ── Member completion ────────────────────────────────────────────────────

    /// `p.` with an empty prefix lists all of the struct variable's members —
    /// its methods (rendered `name(`) and its fields, together and sorted.
    #[test]
    fn dot_lists_all_struct_members() {
        let (start, out) = complete_word(&model(), "p.", 2);
        assert_eq!(start, 2); // replace after the dot
        assert_eq!(
            out,
            vec!["scale(".to_string(), "x".to_string(), "y".to_string()]
        );
    }

    /// A field prefix after the dot filters to the matching field.
    #[test]
    fn dot_filters_struct_fields_by_prefix() {
        let (start, out) = complete_word(&model(), "p.x", 3);
        assert_eq!(start, 2);
        assert_eq!(out, vec!["x".to_string()]);
    }

    /// A method completes with its trailing `(` so the user sees it is callable.
    #[test]
    fn dot_completes_method_with_paren() {
        let (start, out) = complete_word(&model(), "s.st", 4);
        assert_eq!(start, 2);
        assert_eq!(out, vec!["starts_with(".to_string()]);
    }

    /// A non-struct receiver (here a `text` variable) still completes its
    /// methods after the dot — `.` is never a dead end for a typed value.
    #[test]
    fn dot_lists_methods_for_non_struct() {
        let (start, out) = complete_word(&model(), "s.", 2);
        assert_eq!(start, 2);
        assert_eq!(out, vec!["length(".to_string(), "starts_with(".to_string()]);
    }

    /// An enum *type* name completes its variants after the dot.
    #[test]
    fn dot_completes_enum_variants() {
        let (start, out) = complete_word(&model(), "Color.G", 7);
        assert_eq!(start, 6);
        assert_eq!(out, vec!["Green".to_string()]);
    }

    /// Member completion works mid-line, replacing only the partial field.
    #[test]
    fn dot_completes_mid_line() {
        let line = "1 + p.x";
        let (start, out) = complete_word(&model(), line, line.len());
        assert_eq!(start, 6); // the `x` after `p.`
        assert_eq!(out, vec!["x".to_string()]);
    }

    /// A non-matching field prefix yields nothing — not a fall-through to globals.
    #[test]
    fn dot_unknown_field_yields_nothing() {
        let (_start, out) = complete_word(&model(), "p.zzz", 5);
        assert!(out.is_empty(), "{out:?}");
    }

    /// An unknown / non-struct receiver offers nothing, and never leaks the
    /// global list after a dot (`x` is a global but must not appear here).
    #[test]
    fn dot_unknown_receiver_yields_nothing() {
        let (_start, out) = complete_word(&model(), "foo.x", 5);
        assert!(out.is_empty(), "globals must not leak after a dot: {out:?}");
    }

    /// A non-identifier receiver (index / call result) needs live inference — the
    /// documented residual — so it yields nothing rather than guessing.
    #[test]
    fn dot_non_identifier_receiver_yields_nothing() {
        let (_start, out) = complete_word(&model(), "arr[0].x", 8);
        assert!(out.is_empty(), "{out:?}");
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod paused_prompt_tests {
    use super::{Eval, ReplSession, handle_paused, panic_message};

    /// A caught panic on the debug abandon path surfaces its payload message
    /// rather than collapsing distinct runtime faults into a single category line.
    #[test]
    fn a_caught_panic_keeps_its_message() {
        let from_literal =
            std::panic::catch_unwind(|| panic!("a literal cause")).expect_err("must unwind");
        assert_eq!(panic_message(&from_literal), "a literal cause");

        let n = 7;
        let from_format =
            std::panic::catch_unwind(|| panic!("a formatted cause: {n}")).expect_err("must unwind");
        assert_eq!(panic_message(&from_format), "a formatted cause: 7");

        // A payload with no readable text still says something, never nothing.
        let from_value =
            std::panic::catch_unwind(|| std::panic::panic_any(42u8)).expect_err("must unwind");
        let unexpected = panic_message(&from_value);
        assert!(!unexpected.is_empty(), "{unexpected:?}");
    }

    /// A bare debugger verb must not shadow a live local of the same name: at a
    /// paused prompt, a bare word (`n`, `c`, `s`) naming a live local evaluates
    /// that local, while the colon-prefixed form (`:next`, `:continue`, `:step`)
    /// always runs the verb.
    #[test]
    fn a_bare_word_naming_a_live_local_is_read_not_run() {
        let mut s = ReplSession::new("default").expect("stdlib");
        assert!(matches!(
            s.eval("fn calc(n: integer) -> integer {\n  n * 10\n}"),
            Eval::Ran
        ));
        s.debug_stepping(true);
        s.add_breakpoint("calc");
        assert!(matches!(
            s.eval("assert(calc(5) == 50, \"runs\")"),
            Eval::Paused
        ));
        let at = s.paused_frame().expect("suspended in calc").line;
        assert!(
            s.paused_frame()
                .unwrap()
                .locals
                .iter()
                .any(|(n, _)| n == "n"),
            "the local `n` must be in the frame for this test to mean anything"
        );

        let mut out = Vec::new();
        assert!(!handle_paused("n", &mut s, &mut out).expect("io"));
        let frame = s
            .paused_frame()
            .expect("still suspended — bare `n` must not have stepped");
        assert_eq!(
            frame.line, at,
            "bare `n` ran the :next verb instead of reading the local"
        );

        // The colon form keeps meaning the verb even though `n` is a local.
        assert!(!handle_paused(":next", &mut s, &mut out).expect("io"));
        assert!(
            s.paused_frame().is_none_or(|f| f.line != at),
            ":next must still step"
        );
    }

    /// The control: a bare verb with NO matching local still runs the verb — the
    /// convenience the colon-less form exists for is preserved.
    #[test]
    fn a_bare_verb_with_no_such_local_still_runs() {
        let mut s = ReplSession::new("default").expect("stdlib");
        assert!(matches!(
            s.eval("fn calc(v: integer) -> integer {\n  v * 10\n}"),
            Eval::Ran
        ));
        s.debug_stepping(true);
        s.add_breakpoint("calc");
        assert!(matches!(
            s.eval("assert(calc(5) == 50, \"runs\")"),
            Eval::Paused
        ));
        let at = s.paused_frame().expect("suspended in calc").line;
        assert!(
            !s.paused_frame()
                .unwrap()
                .locals
                .iter()
                .any(|(n, _)| n == "n"),
            "no local named `n` here — that is the point of the control"
        );

        let mut out = Vec::new();
        assert!(!handle_paused("n", &mut s, &mut out).expect("io"));
        assert!(
            s.paused_frame().is_none_or(|f| f.line != at),
            "bare `n` must still step when nothing shadows it"
        );
    }
}
