// Copyright (c) 2024-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I70 — Database subsystem (alloc / persistence / journal / snapshot / schema)
//! Display/debug formatting: `show`, `show_value`, `dump` functions.

use crate::database::{Field, Parts, ReadSlot, ShowDb, Stores};
use crate::keys::{self, DbRef};
use crate::store::Store;
use crate::vector;
use std::fmt::{Debug, Formatter, Write as _};

/// The nesting depth above which a text parse runs on a stack sized to the document
/// ([`Stores::read_text`]): an ordinary stack carries this many levels with room to spare.
const DEEP_TEXT_NESTING: usize = 2_000;
/// The stack one nesting level of the text parse takes, with margin: the reader's and the
/// walk's frames together.
const DEEP_TEXT_FRAME: usize = 8 * 1024;

/// What a text read answers when the machine gives no thread with the stack it needs
/// (`@FR-F-Render-Child`); `loft_parse.h` says the same.
const NO_READ_STACK: &str = "a document nested this deep could not be given a stack to read it in";

/// How deep `text` nests: the most `{`/`[` open at once outside its strings.  A scan, no parse.
fn nesting_depth(text: &str) -> usize {
    let (mut depth, mut max, mut in_str, mut esc) = (0usize, 0usize, false, false);
    for b in text.bytes() {
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' | b'[' => {
                depth += 1;
                max = max.max(depth);
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    max
}

// `Stores` crosses to the deep-parse thread by `&mut`; this keeps it able to.
const _: fn() = || {
    fn is_send<T: Send>() {}
    is_send::<crate::database::Stores>();
};

/// `@PLN226` — the state of the render in progress, shared by the nested renders of one
/// top-level render: kept in the `Stores` it renders (`Stores::render`), which one thread uses
/// at a time, rather than in a thread-local.  Each access is one short borrow, never held
/// across a nested render.
#[derive(Default)]
pub(crate) struct RenderState {
    /// `@FR-L-OutOfLine` — the out-of-line child a record's last field holds, left for
    /// [`ShowDb::write`]'s loop: its record, the position of its value, its type and its
    /// indent.
    tail: Option<(u32, u32, u16, u16)>,
    /// The closing text of the records a pending chain is inside, innermost last.
    closers: Vec<String>,
    /// `@FR-F-Render-Ref` — the reference context of the top-level render in progress, or
    /// `None` outside one (and for a value whose type reaches no reference).
    refs: Option<RefRender>,
    /// `@C177`, `(F-Mode)` — a DISPLAY render: the types with their own `operator to_text`
    /// (store type, override), and the values the walk met of those types, each left as an
    /// `OVR_MARK` for the caller to fill with the override's text.  Empty for a DATA render.
    display: Vec<(u16, u32)>,
    overridden: Vec<(DbRef, u32)>,
    /// `@FR-F-Render-Child` — how many nested [`ShowDb::write`] calls are open, the most a
    /// [`Stores::render_top`] attempt allows on the stack it runs on (0: no bound), and
    /// whether the attempt went past it.
    depth: u32,
    limit: u32,
    too_deep: bool,
}

impl RenderState {
    /// Start a render attempt that stops descending past `limit` nested writes.
    fn begin_attempt(&mut self, limit: u32) {
        self.tail = None;
        self.closers.clear();
        self.refs = None;
        self.overridden.clear();
        self.depth = 0;
        self.limit = limit;
        self.too_deep = false;
    }

    /// One nested write deeper, unless the attempt's bound is reached.
    fn enter(&mut self) -> bool {
        if self.limit > 0 && self.depth >= self.limit {
            self.too_deep = true;
            return false;
        }
        self.depth += 1;
        true
    }

    /// End a render attempt: did it go deeper than its stack allowed?
    fn end_attempt(&mut self) -> bool {
        self.depth = 0;
        self.limit = 0;
        std::mem::take(&mut self.too_deep)
    }
}

/// `@FR-F-Render-Child` — the nested writes a render makes on the stack it was called on before
/// it starts again on a stack sized to the data: an ordinary thread's stack, a `par` worker's
/// included, carries this many with room to spare.
const RENDER_DEPTH_HERE: u32 = 512;
/// The stack one nested write of a render takes, with margin.
const RENDER_FRAME: usize = 4 * 1024;

/// A top-level render handed to the thread [`Stores::render_top`] sizes for deep data.
#[derive(Clone, Copy)]
struct RenderOn<'a, 'b> {
    stores: &'a Stores,
    top: &'b ShowDb<'a>,
}

// SAFETY: the thread that holds a `RenderOn` is scoped, and the thread that made it waits in
// `join` for that thread's whole life, so the stores are used by one thread at a time.
unsafe impl Send for RenderOn<'_, '_> {}

/// The marker an overridden value leaves until its `operator to_text` has answered (`@C177`).
const OVR_MARK_OPEN: &str = "\u{1}\u{2}O";
const OVR_MARK_CLOSE: char = '\u{2}';

impl Stores {
    /// `@C177` — start a DISPLAY render: a value of a type in `overrides` is left as a marker.
    pub(crate) fn begin_display(&self, overrides: Vec<(u16, u32)>) {
        self.rendering(|r| {
            r.display = overrides;
            r.overridden.clear();
        });
    }

    /// `@C177` — end a DISPLAY render: the overridden values it met, marker `k` naming the `k`th.
    pub(crate) fn end_display(&self) -> Vec<(DbRef, u32)> {
        self.rendering(|r| {
            r.display.clear();
            std::mem::take(&mut r.overridden)
        })
    }
}

/// `@C177` — `text` with each `OVR_MARK` `k` replaced by `texts[k]`.
pub(crate) fn fill_display_marks(text: &str, texts: &[String]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(OVR_MARK_OPEN) {
        out.push_str(&rest[..at]);
        let after = &rest[at + OVR_MARK_OPEN.len()..];
        let end = after.find(OVR_MARK_CLOSE).unwrap_or(after.len());
        let k: usize = after[..end].parse().unwrap_or(usize::MAX);
        out.push_str(texts.get(k).map_or("", String::as_str));
        rest = after.get(end + OVR_MARK_CLOSE.len_utf8()..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

impl Stores {
    fn rendering<R>(&self, f: impl FnOnce(&mut RenderState) -> R) -> R {
        f(&mut self.render.borrow_mut())
    }
}

/// `@FR-F-Render-Ref` / `@FR-F-Render-Refs` — what one top-level render knows about places and
/// references: the path the walk is at, the pointer of every record it has written, and the
/// target of every reference it met (marker `k` names `targets[k]`).
#[derive(Default)]
pub(crate) struct RefRender {
    path: Vec<String>,
    at: std::collections::HashMap<(u16, u32, u32), String>,
    targets: Vec<(DbRef, u16)>,
    /// The path of the out-of-line child `RENDER_TAIL` holds, for `write`'s loop.
    tail_path: Option<Vec<String>>,
}

/// The marker a reference leaves in the text until its target's pointer is known.  Control
/// characters no renderer writes raw (text is escaped in every form), so the patch cannot meet
/// one inside a value.
const REF_MARK_OPEN: &str = "\u{1}\u{2}R";
const REF_MARK_CLOSE: char = '\u{2}';

fn with_refs<R>(stores: &Stores, f: impl FnOnce(&mut RefRender) -> R) -> Option<R> {
    stores.rendering(|r| r.refs.as_mut().map(f))
}

/// RFC 6901: `~` is `~0` and `/` is `~1` inside a segment.
fn json_pointer(path: &[String]) -> String {
    let mut p = String::from("#");
    for seg in path {
        p.push('/');
        p.push_str(&seg.replace('~', "~0").replace('/', "~1"));
    }
    p
}

impl Stores {
    /// Can a value of type `tp` hold a stored reference anywhere inside it?  The render pays
    /// for paths only where one can.  The C backend asks the same question per format site
    /// (`c::show::show_top_call`), so both runtimes track references for exactly these types.
    pub(crate) fn reaches_reference(&self, tp: u16, seen: &mut Vec<u16>) -> bool {
        if (tp as usize) >= self.types.len() || seen.contains(&tp) {
            return false;
        }
        seen.push(tp);
        match &self.types[tp as usize].parts {
            Parts::DbRef => true,
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => fields
                .iter()
                .any(|f| self.reaches_reference(f.content, seen)),
            Parts::Enum(variants) => variants
                .iter()
                .any(|(v, _)| self.reaches_reference(*v, seen)),
            Parts::Vector(c)
            | Parts::Array(c)
            | Parts::Sorted(c, _)
            | Parts::Ordered(c, _)
            | Parts::Hash(c, _)
            | Parts::Index(c, _)
            | Parts::Radix(c, _)
            | Parts::Trie(c, _)
            | Parts::ChildRec(c) => self.reaches_reference(*c, seen),
            _ => false,
        }
    }

    /// `@FR-F-Render-Ref` / `@FR-F-Render-Refs` — render `top` with every reference written as a
    /// pointer, and the targets the value does not reach appended under `$refs`.  A nested call
    /// (a render inside a render) and a value that reaches no reference render as before.
    ///
    /// # Panics
    /// When a value nests deeper than this stack carries and the machine gives no thread with a
    /// larger one.
    pub fn render_top(&self, s: &mut String, top: &ShowDb) {
        // `@FR-F-Render-Child` — the walk goes one call deeper per nested record that is not
        // a record's last field, so a tree as deep as an untrusted document can make would
        // exhaust the stack.  The render runs here bounded to [`RENDER_DEPTH_HERE`] nested
        // writes; data deeper than that renders again on a thread whose stack is sized to it,
        // growing until it fits — as [`Stores::read_text`] reads a deep document.  A render
        // inside a render runs under the outer one's bound.
        if self.rendering(|r| r.depth > 0 || r.refs.is_some() || r.tail.is_some()) {
            self.render_top_here(s, top);
            return;
        }
        let start = s.len();
        self.rendering(|r| r.begin_attempt(RENDER_DEPTH_HERE));
        self.render_top_here(s, top);
        if !self.rendering(RenderState::end_attempt) {
            return;
        }
        let mut levels = RENDER_DEPTH_HERE.saturating_mul(16);
        loop {
            s.truncate(start);
            self.rendering(|r| r.begin_attempt(levels));
            let stack = (levels as usize).saturating_mul(RENDER_FRAME).max(16 << 20);
            let on = RenderOn { stores: self, top };
            let text = std::thread::scope(|scope| {
                std::thread::Builder::new()
                    .name("loft-deep-render".to_string())
                    .stack_size(stack)
                    .spawn_scoped(scope, move || {
                        let on = on;
                        let mut t = String::new();
                        on.stores.render_top_here(&mut t, on.top);
                        t
                    })
                    .ok()
                    .map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            });
            let Some(text) = text else {
                // This stack does not carry it, so there is nothing to go on with.
                panic!("out of memory: no stack to render a value nested this deep");
            };
            s.push_str(&text);
            if !self.rendering(RenderState::end_attempt) || levels == u32::MAX {
                return;
            }
            levels = levels.saturating_mul(4);
        }
    }

    /// [`Self::render_top`] on the current thread's stack.
    fn render_top_here(&self, s: &mut String, top: &ShowDb) {
        let nested = self.rendering(|r| r.refs.is_some());
        if nested || !self.reaches_reference(top.known_type, &mut Vec::new()) {
            top.write(s, 0);
            return;
        }
        self.rendering(|r| r.refs = Some(RefRender::default()));
        let mut body = String::new();
        top.write(&mut body, 0);
        let mut refs: Vec<String> = Vec::new();
        let mut k = 0;
        while let Some((target, tp)) = with_refs(self, |r| r.targets.get(k).copied()).flatten() {
            k += 1;
            let key = (target.store_nr, target.rec, target.pos);
            if tp == u16::MAX || with_refs(self, |r| r.at.contains_key(&key)).unwrap_or(true) {
                continue;
            }
            let path = vec!["$refs".to_string(), refs.len().to_string()];
            with_refs(self, |r| {
                r.at.insert(key, json_pointer(&path));
                r.path = path;
            });
            let mut out = String::new();
            ShowDb {
                store: target.store_nr,
                rec: target.rec,
                pos: target.pos,
                known_type: tp,
                ..*top
            }
            .write(&mut out, 1);
            refs.push(out);
        }
        let ctx = self.rendering(|r| r.refs.take()).unwrap_or_default();
        // The reserved keys are no loft names, so every form quotes them (the text forms' reader
        // takes a quoted key).
        let quote = "\"";
        let mut wrapped = false;
        if !refs.is_empty() {
            let colon = if top.pretty { ": " } else { ":" };
            let list = format!("{quote}$refs{quote}{colon}[{}]", refs.join(","));
            let trimmed = body.trim_end();
            if let Some(open) = trimmed.strip_suffix('}') {
                let open = open.trim_end();
                let sep = if open.ends_with('{') { "" } else { "," };
                let nl = if top.pretty { "\n  " } else { "" };
                body = format!(
                    "{open}{sep}{nl}{list}{}}}",
                    if top.pretty { "\n" } else { "" }
                );
            } else {
                wrapped = true;
                body = format!("{{{quote}$value{quote}{colon}{body},{list}}}");
            }
        }
        // Patch every marker with its target's pointer.
        let mut rest = body.as_str();
        while let Some(at) = rest.find(REF_MARK_OPEN) {
            s.push_str(&rest[..at]);
            let after = &rest[at + REF_MARK_OPEN.len()..];
            let end = after.find(REF_MARK_CLOSE).unwrap_or(after.len());
            let k: usize = after[..end].parse().unwrap_or(usize::MAX);
            match ctx
                .targets
                .get(k)
                .and_then(|(t, _)| ctx.at.get(&(t.store_nr, t.rec, t.pos)))
            {
                // Under the `$value` wrapper a place inside the value is one level down.
                Some(p) if wrapped && !p.starts_with("#/$refs/") => {
                    write!(s, "{{{quote}$ref{quote}:\"#/$value{}\"}}", &p[1..]).unwrap();
                }
                Some(p) => write!(s, "{{{quote}$ref{quote}:\"{p}\"}}").unwrap(),
                None => s.push_str("null"),
            }
            rest = &after[(end + REF_MARK_CLOSE.len_utf8()).min(after.len())..];
        }
        s.push_str(rest);
    }
}

/// Render a walker / unified-parser failure as `"line N:M path:X"`.
///
/// The path is collected by [`Stores::walk_parsed_into`] as it
/// descends, and the (line, col) pair comes from
/// [`crate::json::line_col_of`].  Asserted-on directly by
/// `tests/data_structures.rs::record` (e.g. `"line 1:7 path:blame"`).
/// Why [`Stores::read_text`] refused a text, each with its `"line N:M path:X"` message.
enum TextErr {
    /// The text is not a well-formed document.
    Malformed(String),
    /// The document is well-formed and some of its values do not fit their types: where each
    /// stands, in document order (@C148).
    Misfit(Vec<super::structures::WalkErr>),
}

/// The place of a misfit in `text`, and what the value should have been where that is said.
fn format_misfit(text: &str, e: &super::structures::WalkErr) -> String {
    let mut out = format_walk_err(text, e.at, &e.path);
    if let Some(why) = &e.why {
        out.push_str(": ");
        out.push_str(why);
    }
    out
}

fn format_walk_err(text: &str, at: usize, path: &[String]) -> String {
    let (line, col) = crate::json::line_col_of(text, at);
    let mut out = format!("line {line}:{col} path:");
    for (i, seg) in path.iter().enumerate() {
        if i > 0 && !seg.starts_with('[') {
            out.push('.');
        }
        out.push_str(seg);
    }
    out
}

/// The bytes stdin has handed over so far, and whether it is finished.
///
/// Separate from the reader thread so a caller can inspect what has arrived
/// WITHOUT waiting for the stream to end — the distinction `host_input(0)` is
/// built on.
#[cfg(all(
    not(feature = "wasm"),
    any(not(target_arch = "wasm32"), target_os = "wasi")
))]
#[derive(Default)]
struct HostInputState {
    /// Bytes read but not yet handed to a `host_input()` call.
    pending: Vec<u8>,
    /// stdin reached EOF (or failed), so `pending` will not grow again.
    at_eof: bool,
}

/// A background drain of stdin, so that reading program input is a QUESTION
/// rather than a commitment.
///
/// Reading stdin on the calling thread can only ever block until the writer
/// closes it, which is the wrong answer for a program asking its environment
/// something optional: an absent host never closes anything, so the program
/// waits forever (loft#891).  A thread that drains continuously turns stdin into
/// a buffer any call can look at, so "nothing is pending" becomes answerable.
#[cfg(all(
    not(feature = "wasm"),
    any(not(target_arch = "wasm32"), target_os = "wasi")
))]
struct HostInputPump {
    state: std::sync::Mutex<HostInputState>,
    /// Signalled when bytes arrive and when stdin ends — the two events a
    /// waiting `host_input()` can be woken by.
    ready: std::sync::Condvar,
}

#[cfg(all(
    not(feature = "wasm"),
    any(not(target_arch = "wasm32"), target_os = "wasi")
))]
impl HostInputPump {
    /// Lock the buffer, taking a poisoned lock's contents rather than panicking:
    /// the reader thread only ever appends, so a panic elsewhere leaves the
    /// bytes perfectly usable and refusing to read them would lose input.
    fn lock(&self) -> std::sync::MutexGuard<'_, HostInputState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The process-wide stdin pump, started on the first `host_input()` call.
///
/// `None` on a target whose threads cannot start (WASI): the caller then falls
/// back to a blocking read, which is what that target did before.  Started
/// lazily because a program that never reads input must not have its stdin
/// drained out from under `loft repl` or `loft debug`.
#[cfg(all(
    not(feature = "wasm"),
    any(not(target_arch = "wasm32"), target_os = "wasi")
))]
fn host_input_pump() -> Option<&'static std::sync::Arc<HostInputPump>> {
    use std::sync::{Arc, OnceLock};
    static PUMP: OnceLock<Option<Arc<HostInputPump>>> = OnceLock::new();
    PUMP.get_or_init(|| {
        let pump = Arc::new(HostInputPump {
            state: std::sync::Mutex::new(HostInputState::default()),
            ready: std::sync::Condvar::new(),
        });
        let worker = Arc::clone(&pump);
        let started = std::thread::Builder::new()
            .name("loft-host-input".to_string())
            .spawn(move || {
                use std::io::Read as _;
                let mut stdin = std::io::stdin().lock();
                let mut chunk = [0u8; 4096];
                loop {
                    match stdin.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            worker.lock().pending.extend_from_slice(&chunk[..n]);
                            worker.ready.notify_all();
                        }
                    }
                }
                worker.lock().at_eof = true;
                worker.ready.notify_all();
            })
            .is_ok();
        started.then_some(pump)
    })
    .as_ref()
}

/// How many of `buf`'s bytes are ready to hand over — the longest prefix that is
/// complete UTF-8.
///
/// A read can land in the middle of a multi-byte character, and handing those
/// bytes over separately would turn one character into replacement characters on
/// both sides of the split.  Holding the tail back costs nothing — the next call
/// gets it once the rest arrives.  At EOF there is no rest, so everything goes,
/// and genuinely invalid bytes are handed over rather than buffered forever.
///
/// This is also what a waiting reader waits FOR, so that "some bytes arrived"
/// can never be mistaken for "a character arrived": a truncated character left
/// in the buffer would otherwise end every later wait instantly and report an
/// empty read while the stream is still live — a false "nobody is listening",
/// which is the one answer this whole channel exists to get right.
#[cfg(all(
    not(feature = "wasm"),
    any(not(target_arch = "wasm32"), target_os = "wasi")
))]
fn takeable_len(buf: &[u8], at_eof: bool) -> usize {
    if at_eof {
        return buf.len();
    }
    match std::str::from_utf8(buf) {
        Ok(_) => buf.len(),
        // A truncated final character — the remaining bytes are still coming.
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        // Malformed, not incomplete: waiting cannot repair it.
        Err(_) => buf.len(),
    }
}

/// Take the bytes [`takeable_len`] declares ready, leaving any partial character
/// behind for the next call.
#[cfg(all(
    not(feature = "wasm"),
    any(not(target_arch = "wasm32"), target_os = "wasi")
))]
fn take_utf8_prefix(buf: &mut Vec<u8>, at_eof: bool) -> String {
    let rest = buf.split_off(takeable_len(buf, at_eof));
    let taken = std::mem::replace(buf, rest);
    String::from_utf8_lossy(&taken).into_owned()
}

#[allow(dead_code)]
impl Stores {
    #[must_use]
    pub fn rec(&self, db: &DbRef, tp: u16) -> String {
        let mut res = String::new();
        self.show(&mut res, db, tp, false);
        res
    }

    pub fn dump(&self, db: &DbRef, tp: u16) {
        let mut check = String::new();
        self.show(&mut check, db, tp, true);
        println!("data: {check}");
    }

    pub fn show(&self, s: &mut String, db: &DbRef, tp: u16, pretty: bool) {
        self.valid(db);
        let top = ShowDb {
            stores: self,
            store: db.store_nr,
            rec: db.rec,
            pos: db.pos,
            known_type: tp,
            pretty,
            json: false,
            loft: false,
            dump: false,
            compact: false,
            max_depth: u16::MAX,
            max_elements: u16::MAX,
        };
        self.render_top(s, &top);
    }

    /// Serialise a record to **native loft source** — `TypeName{field: value}`,
    /// `Enum.Variant`, quoted+escaped text, forced-decimal floats, `[…]` vectors.
    /// Reuses the same `ShowDb` schema walk as [`show`](Self::show) /
    /// [`show_json`](Self::show_json) in its `loft` mode.  The output re-parses
    /// through both the database parser (`Stores::parse`) and the loft language
    /// parser, so a value round-trips to itself — the own-format serializer for
    /// REPL value-snapshot and live data migration (@PLN12 REPL.X).
    pub fn show_loft(&self, s: &mut String, db: &DbRef, tp: u16) {
        self.valid(db);
        let top = ShowDb {
            stores: self,
            store: db.store_nr,
            rec: db.rec,
            pos: db.pos,
            known_type: tp,
            pretty: false,
            json: false,
            loft: true,
            dump: false,
            compact: false,
            max_depth: u16::MAX,
            max_elements: u16::MAX,
        };
        self.render_top(s, &top);
    }

    /// `show_loft` bounded to `max_depth` nesting levels and `max_elements` per vector —
    /// the clean re-parseable literal, but truncated (`{…}` / `…+N`) so a big struct
    /// doesn't flood.  Backs the debugger's variables panel (a glance, not the whole heap);
    /// the full value is still one `eval` away.  `u16::MAX` for either = unlimited.
    pub fn show_loft_bounded(
        &self,
        s: &mut String,
        db: &DbRef,
        tp: u16,
        max_depth: u16,
        max_elements: u16,
    ) {
        self.valid(db);
        ShowDb {
            stores: self,
            store: db.store_nr,
            rec: db.rec,
            pos: db.pos,
            known_type: tp,
            pretty: false,
            json: false,
            loft: true,
            dump: false,
            compact: false,
            max_depth,
            max_elements,
        }
        .write(s, 0);
    }

    /// Serialise a record to RFC 8259 JSON text.  Backs `T.to_json()`
    /// (Q3 second half, P54).  Reuses the schema-walking machinery in
    /// `ShowDb` (every `Parts::*` arm already implemented) but engages
    /// the `json: true` formatting branches: text strings are JSON-
    /// escaped, field names are quoted, struct-enum variants are
    /// wrapped as `{"VariantName": {fields}}`, and `JsonValue` fields
    /// render their existing subtree verbatim instead of as the
    /// generic enum-variant shape.  `pretty: false` produces canonical
    /// (single-line, no spaces) output; `pretty: true` produces the
    /// 2-space-indent multi-line form mirroring `to_json_pretty`.
    pub fn show_json(&self, s: &mut String, db: &DbRef, tp: u16, pretty: bool) {
        self.valid(db);
        let top = ShowDb {
            stores: self,
            store: db.store_nr,
            rec: db.rec,
            pos: db.pos,
            known_type: tp,
            pretty,
            json: true,
            loft: false,
            dump: false,
            compact: false,
            max_depth: u16::MAX,
            max_elements: u16::MAX,
        };
        self.render_top(s, &top);
    }

    /**
    Get the Json-path inspired path to a record.
    # Panics
    When this path cannot be detected correctly.
    */
    #[must_use]
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub fn path(&self, db: &DbRef, tp: u16) -> String {
        if db.rec == 1 {
            return "/".to_string();
        }
        let p_rec = self.store(db).get_u32_raw(db.rec, 4);
        let p_tp = if self.types[tp as usize].parents.is_empty()
            || self.types[tp as usize].parents.len() > 1
        {
            self.store(db).get_short(p_rec, 8, 0) as u16
        } else {
            *self.types[tp as usize].parents.iter().next().unwrap()
        };
        let parent = DbRef {
            store_nr: db.store_nr,
            rec: p_rec,
            pos: 8,
        };
        let mut res = self.path(&parent, p_tp);
        if let Parts::Struct(fields) | Parts::EnumValue(_, fields) =
            &self.types[p_tp as usize].parts
        {
            for f in fields {
                let f_tp = &self.types[f.content as usize];
                // TODO this for now assumes that the child is linked only once.
                if f_tp.contains(tp) {
                    res += &f.name;
                    res += "[";
                    if f_tp.keys.is_empty() {
                        let data = DbRef {
                            store_nr: db.store_nr,
                            rec: db.rec,
                            pos: 8 + u32::from(f.position),
                        };
                        let mut pos = i32::MAX;
                        let mut count = 0;
                        loop {
                            vector::vector_next(&data, &mut pos, f_tp.size, &self.allocations);
                            if pos == i32::MAX {
                                res += "?";
                                break;
                            }
                            let rec = self.store(db).get_u32_raw(data.rec, data.pos);
                            if rec == db.rec {
                                write!(res, "{count}").unwrap();
                                break;
                            }
                            count += 1;
                        }
                    } else {
                        for (c_nr, c) in keys::get_key(db, &self.allocations, &f_tp.keys)
                            .iter()
                            .enumerate()
                        {
                            if c_nr > 0 {
                                res += ",";
                            }
                            write!(res, "{c}").unwrap();
                        }
                    }
                    res += "]";
                    break;
                }
                // If the field is an embedded sub-struct, check one level deeper:
                // the child type `tp` may live inside a collection that belongs to that sub-struct.
                if let Parts::Struct(sub_fields) | Parts::EnumValue(_, sub_fields) =
                    &self.types[f.content as usize].parts.clone()
                {
                    for sf in sub_fields {
                        let sf_tp = &self.types[sf.content as usize];
                        if sf_tp.contains(tp) {
                            // Build path via the sub-struct field name, then the inner field name.
                            res += &f.name;
                            res += ".";
                            res += &sf.name;
                            res += "[";
                            if sf_tp.keys.is_empty() {
                                let sub_data = DbRef {
                                    store_nr: db.store_nr,
                                    rec: db.rec,
                                    pos: 8 + u32::from(f.position) + u32::from(sf.position),
                                };
                                let mut pos = i32::MAX;
                                let mut count = 0;
                                loop {
                                    vector::vector_next(
                                        &sub_data,
                                        &mut pos,
                                        sf_tp.size,
                                        &self.allocations,
                                    );
                                    if pos == i32::MAX {
                                        res += "?";
                                        break;
                                    }
                                    let rec =
                                        self.store(db).get_u32_raw(sub_data.rec, sub_data.pos);
                                    if rec == db.rec {
                                        write!(res, "{count}").unwrap();
                                        break;
                                    }
                                    count += 1;
                                }
                            } else {
                                for (c_nr, c) in keys::get_key(db, &self.allocations, &sf_tp.keys)
                                    .iter()
                                    .enumerate()
                                {
                                    if c_nr > 0 {
                                        res += ",";
                                    }
                                    write!(res, "{c}").unwrap();
                                }
                            }
                            res += "]";
                            break;
                        }
                    }
                }
            }
        }
        res
    }

    /// The name the loft-literal form writes for type `tp` (`Stores::shown`), without the
    /// `src1::` that tells a program's own type from a library's of the same name: no program
    /// can write that qualifier, and where the literal is read the program's own is the one meant.
    #[must_use]
    pub fn shown_name(&self, tp: u16) -> &str {
        if let Some(shown) = self.shown.get(&tp) {
            return shown;
        }
        let name = self.types[tp as usize].name.as_str();
        match name.strip_prefix("src").and_then(|n| n.split_once("::")) {
            Some((nr, bare)) if !nr.is_empty() && nr.bytes().all(|b| b.is_ascii_digit()) => bare,
            _ => name,
        }
    }

    /// Read `text` into the existing `tp` record at `result`, writing each value as it is
    /// read ([`Stores::read_into`]).  `None` on success, or the read's one error as
    /// `"line N:M path:X"` (e.g. `"line 1:15 path:items[2].name"`) — the same shape for a
    /// text that is not a well-formed document and for a value that does not fit its
    /// field ([`format_walk_err`]) — filed under `json_errors()` as well.
    ///
    /// `result` keeps what was written before the fault.  `T.parse` owes its program a
    /// record no malformed document has touched, and runs [`Self::record_from_text`].
    pub fn parse(&mut self, text: &str, tp: u16, result: &DbRef) -> Option<String> {
        self.record_text_parse(text, tp, result)
    }

    /// Parse `text` into `result` AND file the outcome on both error surfaces.
    ///
    /// One-stage `Type.parse(text)` clears both `Store::parse_errors` (`#errors`) and
    /// `last_json_errors` (`json_errors()`) on entry and writes to both on failure.  The
    /// two surfaces stay separate by design (`#errors` is a `vector<text>`, `json_errors()`
    /// one text; the suite and `STDLIB.md` both rely on that), and updating them together
    /// keeps them in agreement about whether the last parse succeeded.
    fn record_text_parse(&mut self, text: &str, tp: u16, result: &DbRef) -> Option<String> {
        self.last_json_errors.clear();
        let err = self.try_parse_unified(text, tp, result).err();
        if let Some(ref e) = err {
            self.last_json_errors.push(e.clone());
        }
        err
    }

    // Used for testing, returns the interpreted data or the error path on problems.
    pub fn parse_message(&mut self, text: &str, tp: u16) -> String {
        let db = self.database(u32::from(self.types[tp as usize].size));
        self.store_mut(&db).set_u32_raw(db.rec, 4, u32::from(tp));
        match self.try_parse_unified(text, tp, &db) {
            Ok(()) => {
                let mut s = String::new();
                self.show(&mut s, &db, tp, false);
                s
            }
            Err(msg) => msg,
        }
    }

    /// [`Self::read_text`] with either refusal as its `"line N:M path:X"` message — the
    /// format `tests/data_structures.rs::record` asserts.
    fn try_parse_unified(&mut self, text: &str, tp: u16, result: &DbRef) -> Result<(), String> {
        self.read_text(text, tp, result).map_err(|e| match e {
            TextErr::Malformed(msg) => msg,
            TextErr::Misfit(failed) => failed
                .iter()
                .map(|e| format_misfit(text, e))
                .collect::<Vec<_>>()
                .join("|"),
        })
    }

    /// Read `text` into the `tp` at `result`, writing each value as it is read
    /// ([`Self::read_into`]).  A document that is not well-formed has been written as
    /// far as its fault when this answers [`TextErr::Malformed`]; the caller that owes
    /// its program an untouched record restores it ([`Self::record_from_text`]).
    fn read_text(&mut self, text: &str, tp: u16, result: &DbRef) -> Result<(), TextErr> {
        // `@FR-F-Render-Child` — the reader and the walk go one call deeper per nesting level,
        // and a chain of out-of-line children nests as deep as it is long.  A document deeper
        // than an ordinary stack carries is read on a thread whose stack is sized to it; the
        // reader is the same, so every document reads alike (D-fmt-7).
        let depth = nesting_depth(text);
        if depth > DEEP_TEXT_NESTING {
            let stack = depth.saturating_mul(DEEP_TEXT_FRAME).max(16 << 20);
            return std::thread::scope(|scope| {
                std::thread::Builder::new()
                    .name("loft-deep-parse".to_string())
                    .stack_size(stack)
                    .spawn_scoped(scope, || self.read_text_here(text, tp, result))
                    .map_or_else(
                        |_| Err(TextErr::Malformed(NO_READ_STACK.to_string())),
                        |h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)),
                    )
            });
        }
        self.read_text_here(text, tp, result)
    }

    /// [`Self::read_text`] on the current thread's stack.
    fn read_text_here(&mut self, text: &str, tp: u16, result: &DbRef) -> Result<(), TextErr> {
        use super::structures::ReadRefs;
        let (mut rd, value_at) = crate::json::JParser::open(text, crate::json::Dialect::Lenient);
        let mut failed = Vec::new();
        // `@FR-F-Read-Ref` — a type that can hold a reference reads pointers and `$refs`.
        let refs = self.reaches_reference(tp, &mut Vec::new());
        if refs {
            self.read_refs = Some(ReadRefs::default());
        }
        // A tuple is written `(…)`, no object either, and its JSON form is one: the key tells.
        let record = match &self.types[tp as usize].parts {
            Parts::Struct(_) => !(self.types[tp as usize].is_tuple() && Self::names_value(text)),
            Parts::EnumValue(_, _) => true,
            _ => false,
        };
        let wrapped = refs && !record && matches!(rd.opening(), crate::json::Opening::Object);
        let read = if wrapped {
            self.read_value_wrapper(&mut rd, &mut failed, tp, result)
        } else {
            self.read_into(&mut rd, &mut failed, value_at, tp, tp, u16::MAX, result, 0)
        };
        if refs {
            self.resolve_read_refs(&mut failed);
        }
        self.read_refs = None;
        read.and_then(|()| rd.finish())
            .map_err(|(_, at)| TextErr::Malformed(format_walk_err(text, at, &[])))?;
        if failed.is_empty() {
            Ok(())
        } else {
            Err(TextErr::Misfit(failed))
        }
    }

    /// Does `text` open as the wrapper `{"$value": …` ([`Self::read_value_wrapper`])?
    fn names_value(text: &str) -> bool {
        text.trim_start()
            .strip_prefix('{')
            .is_some_and(|t| t.trim_start().starts_with("\"$value\""))
    }

    /// `@FR-F-Render-Refs` / `@FR-F-Read-Ref` — `{"$value": …, "$refs": […]}`, the form a
    /// value that is not an object takes when it brings targets along.
    fn read_value_wrapper(
        &mut self,
        rd: &mut crate::json::JParser,
        failed: &mut Vec<super::structures::WalkErr>,
        tp: u16,
        result: &DbRef,
    ) -> Result<(), crate::json::Fault> {
        let (start, mut more) = rd.open_object();
        while more {
            let (name, _, value_at) = rd.member(start)?;
            if name == "$value" {
                if let Some(r) = self.read_refs.as_mut() {
                    r.path = vec!["$value".to_string()];
                }
                self.read_into(rd, failed, value_at, tp, tp, u16::MAX, result, value_at)?;
                if let Some(r) = self.read_refs.as_mut() {
                    r.path.clear()
                }
            } else if name == "$refs" {
                self.read_refs_list(rd, failed, result, value_at)?;
            } else {
                rd.parse_value(value_at)?;
            }
            more = rd.next_member(start)?;
        }
        Ok(())
    }

    /// The store a `T.parse` fills: one record of `tp` holding the type's final defaults,
    /// which is what a field the text does not name keeps.
    fn text_target(&mut self, tp: u16) -> DbRef {
        // The record is sized to the type, not to a fixed 8 words.  The value is written
        // at `pos: 8` (after the 8-byte record header), so it needs `8 + size` bytes =
        // `1 + size.div_ceil(8)` words.  A fixed 8 holds 56 bytes: a larger struct's tail
        // field lands on the ADJACENT block's header, and a later `claim` walks the free
        // list into a zero-sized block and never returns.  The floor of 8 words keeps
        // the slack a small struct has.
        let words = std::cmp::max(8, 1 + u32::from(self.size(tp)).div_ceil(8));
        let db = self.database(words);
        // The store's root is a `tp` record (STORE_MODEL D48, as the C's `loft_text_target`).
        self.allocations[db.store_nr as usize].set_known_type(tp);
        let into = DbRef {
            store_nr: db.store_nr,
            rec: db.rec,
            pos: 8,
        };
        self.set_final_default_value(tp, &into);
        into
    }

    /// What a text cast to type `tp` reads: a value of `tp`, or for the wrapper of a list
    /// (`Data::vector_wrapper_name`) the list, whose elements are what the wrapper's field
    /// declares (`Parser::text_list_type`).
    fn text_shape(&self, tp: u16) -> (u16, ReadSlot) {
        let row = &self.types[tp as usize];
        match &row.parts {
            Parts::Struct(fields) if row.name.starts_with("main_vector<") && fields.len() == 1 => {
                (fields[0].content, ReadSlot::of(&fields[0]).whole())
            }
            _ if self.content(tp) != u16::MAX => (tp, ReadSlot::default().whole()),
            _ => (tp, ReadSlot::default()),
        }
    }

    /// `T.parse(text)` for both backends: a new store holding the `tp` that `text`
    /// describes, with the read's errors — every value that did not fit, or none — filed
    /// under the record's `#errors` and under `json_errors()` (@C148).
    ///
    /// The record is written while the text is read, so a document that turns out not to
    /// be well-formed has already written what came before its fault.  A program must
    /// not see that: such a document answers the type's defaults, as if nothing of it
    /// had been read, so the half-written store is released and a new one made.  A
    /// well-formed document with values that do not fit their fields keeps every value
    /// that does; a field whose value did not fit holds the type's default, and
    /// `#errors` names each such value — as the staged `T.parse(JsonValue)` form does
    /// ([`Self::record_from_json_value`]).
    ///
    /// `checked` is `text as T?` (`@FR-N-Cast?`): a text that is no `T` as it stands, malformed
    /// or with a value that does not fit, is null, and only `json_errors()` says why.
    pub fn record_from_text(&mut self, text: &str, tp: u16, checked: bool) -> DbRef {
        self.last_json_errors.clear();
        self.read_record(text, tp, checked, |_, _, e| format_misfit(text, e))
    }

    /// `T.parse(JsonValue)` for a type `tp`: the tree `src` written as JSON and read as
    /// [`Self::record_from_text`] reads a text, so a value has one reader whichever form named
    /// it.  A misfit is said by its record type and kinds (`U.id: expected JNumber, got
    /// JString`), since the tree has no lines, and joins `json_errors()` without clearing it.
    pub fn record_from_json_value(&mut self, src: &DbRef, tp: u16) -> DbRef {
        let tree = crate::native::dbref_to_parsed(self, src);
        let text = crate::json::to_exact_json(&tree);
        self.read_record(&text, tp, false, |stores, tp, e| {
            stores.json_value_misfit(&tree, tp, e)
        })
    }

    /// Why the value at `path` of the document `tree`, read as a `tp`, did not fit.  The place is
    /// named from the innermost record around it, as `Type.field` with the indexes below that.
    fn json_value_misfit(
        &self,
        tree: &crate::json::Parsed,
        tp: u16,
        e: &super::structures::WalkErr,
    ) -> String {
        use crate::json::Parsed;
        let path = &e.path;
        let (mut at, mut tp, mut owner) = (tree, tp, self.payload_type(tree, tp).1);
        let mut place = String::new();
        for (n, seg) in path.iter().enumerate() {
            let (value, inner) = self.payload_type(at, tp);
            let index = seg
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .and_then(|s| s.parse::<usize>().ok());
            let found = match (value, index) {
                (Parsed::Array(items), Some(i)) => {
                    place.push_str(seg);
                    items.get(i).map(|item| (item, self.content(inner)))
                }
                (Parsed::Object(members), None) => {
                    owner = inner;
                    place = format!(".{seg}");
                    let field = self.record_fields(inner).iter().find(|f| f.name == *seg);
                    let member = members.iter().rev().find(|m| m.0 == *seg);
                    member.zip(field).map(|(m, f)| (&m.2, f.content))
                }
                _ => None,
            };
            let Some(next) = found else {
                // What the reader says of a reference (`@FR-F-Read-Ref`) names no member.
                return format!("{}: {}", self.types[tp as usize].name, path[n..].join("."));
            };
            (at, tp) = next;
        }
        let place = format!("{}{place}", self.types[owner as usize].name);
        if let Some(why) = &e.why {
            return format!("{place}: {why}");
        }
        let (value, tp) = self.payload_type(at, tp);
        let expected = match &self.types[tp as usize].parts {
            Parts::Struct(_) | Parts::EnumValue(_, _) | Parts::DbRef => "JObject",
            Parts::Enum(_) => "JString",
            Parts::Base if tp == 4 => "JBool",
            Parts::Base if tp == 5 => "JString",
            _ if self.content(tp) != u16::MAX => "JArray",
            _ => "JNumber",
        };
        let (kind, got) = match value {
            Parsed::Null => ("JNull", "JNull"),
            Parsed::Bool(_) => ("JBool", "JBool"),
            Parsed::Number(_) | Parsed::Digits(..) => ("JNumber", "JNumber"),
            Parsed::Int(_) => ("JNumber", "JInteger"),
            Parsed::Str(_) | Parsed::Ident(_) => ("JString", "JString"),
            Parsed::Array(_) => ("JArray", "JArray"),
            Parsed::Object(_) | Parsed::Constructor(..) => ("JObject", "JObject"),
        };
        // A string can be a character and an object can be a variant with fields.
        let of_kind = kind == expected
            || (tp == 6 && kind == "JString")
            || (kind == "JObject" && matches!(self.types[tp as usize].parts, Parts::Enum(_)));
        if of_kind {
            format!(
                "{place}: {} does not fit",
                crate::json::to_exact_json(value)
            )
        } else {
            format!("{place}: expected {expected}, got {got}")
        }
    }

    /// The value and the type the members of `value`, read as a `tp`, belong to: the content of
    /// an out-of-line field, the record of a present nullable one, the chosen variant of an enum.
    fn payload_type<'a>(
        &self,
        value: &'a crate::json::Parsed,
        tp: u16,
    ) -> (&'a crate::json::Parsed, u16) {
        use crate::json::Parsed;
        match &self.types[tp as usize].parts {
            Parts::ChildRec(content) => self.payload_type(value, *content),
            Parts::Enum(variants) => {
                let Parsed::Object(members) = value else {
                    return (value, tp);
                };
                if self.types[tp as usize]
                    .declared_name()
                    .starts_with("__nullable<")
                {
                    let payload = variants
                        .iter()
                        .find(|v| v.1 == "Some")
                        .and_then(|v| self.record_fields(v.0).iter().find(|f| f.name == "payload"));
                    return (value, payload.map_or(tp, |f| f.content));
                }
                if let [(tag, _, body)] = members.as_slice()
                    && let Some(v) = variants.iter().find(|v| v.1 == *tag)
                    && v.0 != u16::MAX
                {
                    return (body, v.0);
                }
                (value, tp)
            }
            _ => (value, tp),
        }
    }

    /// Read `text` into a new `tp` record, each value that did not fit worded by `say`.
    /// `checked` is [`Self::record_from_text`]'s.
    fn read_record(
        &mut self,
        text: &str,
        tp: u16,
        checked: bool,
        say: impl Fn(&Stores, u16, &super::structures::WalkErr) -> String,
    ) -> DbRef {
        self.parse_unfilled = None;
        // The text `null` is no `T`, and no fault to name either.
        if checked && text.trim_ascii() == "null" {
            return DbRef::NULL;
        }
        let (tp, slot) = self.text_shape(tp);
        self.read_slot = slot;
        self.parse_checked = checked;
        let mut into = self.text_target(tp);
        let read = self.read_text(text, tp, &into);
        self.parse_checked = false;
        self.read_slot = ReadSlot::default();
        let mut errs = match read {
            Ok(()) => Vec::new(),
            Err(TextErr::Misfit(failed)) => {
                if failed.iter().any(|e| e.path.is_empty()) {
                    self.owed_back(0);
                    self.owe_whole(tp, &into);
                }
                failed.iter().map(|e| say(self, tp, e)).collect()
            }
            Err(TextErr::Malformed(msg)) => {
                self.free(&into);
                into = self.text_target(tp);
                self.owed_back(0);
                self.owe_whole(tp, &into);
                vec![msg]
            }
        };
        // `@FR-D-Enum` — a field of an enum that has no default, left without a value by the text: the parse made no
        // value of the type.  Only the checked `text as T?` reaches here with such a type (the
        // asserting forms are refused at compile time), and it answers null.
        if let Some(field) = self.parse_unfilled.take() {
            self.free(&into);
            errs.push(format!(
                "field `{field}` has no value and no default — the parse answers null"
            ));
            self.last_json_errors.extend(errs);
            return DbRef::NULL;
        }
        self.last_json_errors.extend(errs.iter().cloned());
        if checked && !errs.is_empty() {
            self.free(&into);
            return DbRef::NULL;
        }
        self.set_parse_errors(&into, tp, errs);
        into
    }

    /**
    Get the command line arguments into a vector
    # Panics
    When the OS provided incorrect arguments (non utf8 tokens inside it)
    */
    #[must_use]
    pub fn os_arguments(&mut self) -> DbRef {
        // `user_args` is the authoritative curated list of
        // script-level args; an empty one is a correct result.  We
        // never fall back to `std::env::args_os()`, which would leak
        // the binary path + loft CLI flags.
        let args = self.user_args.clone();
        self.text_vector(&args)
    }

    /// What `record#errors` reads: the errors of the `Type.parse(text)` call that built the
    /// store `of` lives in, as a fresh `vector<text>` with one element per error.  Empty for a
    /// null reference and for a store no parse built.
    #[must_use]
    pub fn parse_errors_vector(&mut self, of: &DbRef) -> DbRef {
        let errors = self
            .allocations
            .get(of.store_nr as usize)
            .filter(|s| s.live)
            .map(|s| s.parse_errors.clone())
            .unwrap_or_default();
        self.text_vector(&errors)
    }

    /// Record what the parse that just filled `into`'s store with a `tp` reported: `errs`
    /// are its errors, one per value that did not fit, empty for a parse that succeeded
    /// (@C148).
    pub fn set_parse_errors(&mut self, into: &DbRef, tp: u16, errs: Vec<String>) {
        let store = &mut self.allocations[into.store_nr as usize];
        store.parse_errors = errs;
        store.parse_type = tp;
    }

    /// @C148 — the errors of a parse belong to the VALUE it built, so a write of a whole `tp` record
    /// into the root of another store brings the incoming value's errors with it: those of
    /// the parse that built `data`, or none when no parse did.  A write into anything but a
    /// store's whole root — a field, an element, a first field that only shares the root's
    /// address — changes no store's errors.
    pub(crate) fn deliver_parse_errors(&mut self, data: &DbRef, to: &DbRef, tp: u16) {
        let (ds, ts) = (data.store_nr as usize, to.store_nr as usize);
        if ds == ts || ds >= self.allocations.len() || ts >= self.allocations.len() {
            return;
        }
        let dest = &self.allocations[ts];
        let dest_root = if dest.known_type == u16::MAX {
            dest.parse_type
        } else {
            dest.known_type
        };
        if (to.rec, to.pos) != (1, 8) || dest_root != tp {
            return;
        }
        let source = &self.allocations[ds];
        let parsed = (data.rec, data.pos) == (1, 8) && source.parse_type == tp;
        let errors = if parsed {
            source.parse_errors.clone()
        } else {
            Vec::new()
        };
        let dest = &mut self.allocations[ts];
        dest.parse_errors = errors;
        dest.parse_type = if parsed { tp } else { u16::MAX };
    }

    /// Is `db` the vector a `vector<T>.parse(text)` call built, whole, or a vector variable
    /// that was given one?  Either is the root record of a store whose parsed type is a
    /// vector: such a store's root holds that one vector and nothing else, so the record
    /// number decides — the slot's offset in it is the backend's (`8` in a parse's store
    /// and in a `--native` buffer, `12` in the interpreter's).
    fn parsed_vector(&self, db: &DbRef) -> Option<u16> {
        let tp = self.allocations.get(db.store_nr as usize)?.parse_type;
        (db.rec == 1 && matches!(self.types.get(tp as usize)?.parts, Parts::Vector(_)))
            .then_some(tp)
    }

    /// Is `db` the vector a vector VARIABLE owns, whole: the root of a store minted for one
    /// vector (`main_vector<T>`), or of one a parse built?
    fn vector_variable_root(&self, db: &DbRef) -> bool {
        if db.rec != 1 {
            return false;
        }
        let Some(store) = self.allocations.get(db.store_nr as usize) else {
            return false;
        };
        self.parsed_vector(db).is_some()
            || self
                .types
                .get(store.known_type as usize)
                .is_some_and(|t| t.name.starts_with("main_vector<"))
    }

    /// @C148 — [`Self::deliver_parse_errors`] for a vector: `to`, a vector variable's whole value,
    /// is being given the content of `data`.  `whole` says the write REPLACES the variable's
    /// value (a rebind, a returned vector taken over), so `to` takes the incoming value's
    /// errors or none.  An append is that only when it fills an empty vector no parse built
    /// from a whole parsed one — which is how a bind of a vector to a new variable copies —
    /// and otherwise it grows `to`, whose own errors stand.
    pub(crate) fn deliver_vector_parse_errors(&mut self, data: &DbRef, to: &DbRef, whole: bool) {
        if data.store_nr == to.store_nr || !self.vector_variable_root(to) {
            return;
        }
        let parsed = self.parsed_vector(data);
        let ts = to.store_nr as usize;
        if !whole
            && (parsed.is_none()
                || self.allocations[ts].parse_type != u16::MAX
                || vector::length_vector(to, &self.allocations) != 0)
        {
            return;
        }
        let errors = match parsed {
            Some(_) => self.allocations[data.store_nr as usize]
                .parse_errors
                .clone(),
            None => Vec::new(),
        };
        let dest = &mut self.allocations[ts];
        dest.parse_errors = errors;
        dest.parse_type = parsed.unwrap_or(u16::MAX);
    }

    /// Build a `vector<text>` from an explicit string slice.
    #[must_use]
    pub fn text_vector(&mut self, args: &[String]) -> DbRef {
        self.text_vector_of(args.iter().map(String::as_str))
    }

    /// A fresh `vector<text>` holding `parts`, in order — the one builder the text kernels share.
    fn text_vector_of<'a>(&mut self, parts: impl Iterator<Item = &'a str>) -> DbRef {
        let vec = self.database(4);
        self.store_mut(&vec).set_u32_raw(vec.rec, vec.pos, 0);
        for part in parts {
            let elm = vector::vector_append(&vec, 4, &mut self.allocations);
            let s = self.store_mut(&vec).set_str(part);
            self.store_mut(&vec).set_u32_raw(elm.rec, elm.pos, s);
            vector::vector_finish(&vec, &mut self.allocations);
        }
        vec
    }

    /**
    Get all environment variables into a vector
    # Panics
    When the OS provided incorrect variable names (non utf8 tokens inside it)
    */
    #[must_use]
    pub fn os_variables(&mut self) -> DbRef {
        // Look up the stdlib `EnvVariable` type (`default/02_files.loft`) and assert
        // it is registered (`Data::name` returns `u16::MAX` for an unknown name, which
        // would size elements at 0 and fault inside `Store::claim`, loft#961).
        let elm = self.name("EnvVariable");
        assert!(
            elm != u16::MAX,
            "env_variables: the stdlib type `EnvVariable` is not loaded — \
             `default/02_files.loft` declares it and this lookup must match its name"
        );
        let size = u32::from(self.size(elm));
        let vec = self.database(size);
        self.store_mut(&vec).set_u32_raw(vec.rec, vec.pos, 0);
        #[cfg(not(feature = "wasm"))]
        for t in std::env::vars_os() {
            // `@FR-Path-Utf8` — what is not UTF-8 is shown as U+FFFD.
            let (name, value) = (t.0.to_string_lossy(), t.1.to_string_lossy());
            let elm = vector::vector_append(&vec, size, &mut self.allocations);
            let n = self.store_mut(&vec).set_str(&name);
            let v = self.store_mut(&vec).set_str(&value);
            self.store_mut(&vec).set_u32_raw(elm.rec, elm.pos, n);
            self.store_mut(&vec).set_u32_raw(elm.rec, elm.pos + 4, v);
            vector::vector_finish(&vec, &mut self.allocations);
        }
        vec
    }

    /**
    Get the value of an environment variable as an owned `String`, or text-null when the
    variable is not set.

    @PLN10 (Phase 2): returns owned `String` instead of a scratch-backed `Str`.
    The interpreter caller (`n_env_variable`) and its dest-passing variant own the
    String (push to a dest / scratch fallback); the native `#rust` template
    bridges `String` → `Str` via `Deref` (the @P304 path, like `to_lowercase`).

    **Unset and set-to-empty are different answers**, which is the whole point of the
    distinction: an unset variable is the null text and an empty one is `""`.  This returned
    `""` for both, so the `== null` test its own documentation invited could never fire and
    a program could not tell a variable it must supply from one deliberately blanked
    (loft#1302).  `text` carries null in-band, so the signature never stood in the way —
    only the `unwrap_or_default()` did.

    ONE home: the interpreter's `n_env_variable` / `n_env_variable_dest` and the `#rust`
    body on the declaration in `default/02_files.loft` both come through here, so the two
    backends cannot disagree about what "not set" answers.
    */
    #[cfg(not(feature = "wasm"))]
    #[must_use]
    pub fn os_variable(&mut self, name: &str) -> String {
        std::env::var_os(name).map_or_else(crate::text_null::null_string, |s| {
            s.to_string_lossy().into_owned()
        })
    }

    /**
    Get the value of an environment variable (WASM stub — always returns empty).
    */
    #[cfg(feature = "wasm")]
    #[must_use]
    pub fn os_variable(&mut self, name: &str) -> String {
        crate::wasm::host_env_variable(name)
    }

    /// Read program input as one text — the headless input channel for a compute
    /// program: read it, compute, print the result.  Backs the `host_input()`
    /// stdlib function.  The source is per-target: stdin on native and WASI; the
    /// JS host queue on `--html`; empty on the IDE `make wasm` build.
    ///
    /// `wait_ms` says how long to wait for input that has not arrived yet.  A
    /// negative value waits for the whole stream (stdin to EOF) — the bare
    /// `host_input()` — and `0` or more waits at most that many milliseconds for
    /// the first byte, then hands back whatever has arrived.  A timed read is how
    /// a program ASKS its environment something optional: with no host on the
    /// other end of stdin the drain never ends, so only a bounded read can answer
    /// "nobody is listening" (loft#891).
    ///
    /// Empty string when there is no input.  A read that stops mid-character
    /// holds the trailing bytes back for the next call, so no timing can split a
    /// multi-byte character into replacement characters.
    #[cfg(all(
        not(feature = "wasm"),
        any(not(target_arch = "wasm32"), target_os = "wasi")
    ))]
    #[must_use]
    pub fn host_input_native(&mut self, wait_ms: i64) -> String {
        let Some(pump) = host_input_pump() else {
            // No worker thread on this target (WASI), so the blocking drain is
            // the only read there is and a timed request degrades to it.  That
            // keeps the VALUE right everywhere — a target that cannot poll must
            // not answer "nothing pending" while bytes are waiting.
            use std::io::Read as _;
            let mut s = String::new();
            let _ = std::io::stdin().read_to_string(&mut s);
            return s;
        };
        let mut state = pump.lock();
        if wait_ms < 0 {
            while !state.at_eof {
                state = pump
                    .ready
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        } else if takeable_len(&state.pending, state.at_eof) == 0 && !state.at_eof {
            let wait = std::time::Duration::from_millis(wait_ms.unsigned_abs());
            state = pump
                .ready
                .wait_timeout_while(state, wait, |s| {
                    takeable_len(&s.pending, s.at_eof) == 0 && !s.at_eof
                })
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        let at_eof = state.at_eof;
        take_utf8_prefix(&mut state.pending, at_eof)
    }

    /// `--html` build: pop one message off the JS host queue, via the `loft_io`
    /// `len`+`copy` host imports (declared in `src/lib.rs`).
    ///
    /// `wait_ms` is accepted and ignored: a page reads its queue without
    /// blocking already, and the only way to WAIT here would be to spin the one
    /// thread the JS host needs in order to push the very message being waited
    /// for.  So every `--html` read is the poll that `wait_ms = 0` asks for.
    #[cfg(all(target_arch = "wasm32", not(target_os = "wasi"), not(feature = "wasm")))]
    #[must_use]
    pub fn host_input_native(&mut self, _wait_ms: i64) -> String {
        let n = crate::loft_host_input_len();
        let mut buf = vec![0u8; n];
        if n > 0 {
            crate::loft_host_input_copy(buf.as_mut_ptr());
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    /// WASM (IDE `make wasm`) build: no OS stdin, so an empty channel.
    #[cfg(feature = "wasm")]
    #[must_use]
    pub fn host_input_native(&mut self, _wait_ms: i64) -> String {
        String::new()
    }

    /// `host_output(msg)` — the outbound mirror of `host_input`: a STRUCTURED
    /// message to the host shell (e.g. a fetch request the JS page performs),
    /// distinct from user-facing print.  Per target: a line on stderr for
    /// native and WASI (machine channel, scriptable by the invoking process);
    /// the `loft_io.loft_host_output` import on `--html` (the page routes it
    /// to `globalThis.loftOutput`); a no-op on the IDE wasm build.
    #[cfg(all(
        not(feature = "wasm"),
        any(not(target_arch = "wasm32"), target_os = "wasi")
    ))]
    pub fn host_output_native(&mut self, msg: &str) {
        use std::io::Write as _;
        let mut err = std::io::stderr().lock();
        let _ = writeln!(err, "{msg}");
    }

    /// `--html` build: hand the message to the JS host.
    #[cfg(all(target_arch = "wasm32", not(target_os = "wasi"), not(feature = "wasm")))]
    pub fn host_output_native(&mut self, msg: &str) {
        crate::loft_host_output(msg.as_ptr(), msg.len());
    }

    /// WASM (IDE `make wasm`) build: no host shell — a no-op.
    #[cfg(feature = "wasm")]
    pub fn host_output_native(&mut self, msg: &str) {
        let _ = msg;
    }

    /// Append `sub` to directory `base`, the one home for the optional subpath
    /// that `directory` / `user_directory` / `program_directory` take.
    ///
    /// An empty `sub` gives `base` unchanged.  An empty `base` gives "" whatever
    /// `sub` says: base is empty only when the OS could not answer, and a bare
    /// relative "assets" handed back as though it were an absolute path is worse
    /// than no answer — "" is what these already return in that case, and what
    /// `source_dir()` means by "no anchor".
    ///
    /// `Path::join` picks the platform separator, matching `resolve_path`.
    fn dir_with_sub(base: &str, sub: &str) -> String {
        // `@FR-Path-Sep` — a directory loft gives a program is in the portable form.
        if sub.is_empty() || base.is_empty() {
            return crate::file_access::given(base);
        }
        crate::file_access::given(&std::path::Path::new(base).join(sub).to_string_lossy())
    }

    /**
    Get the current directory, with `s`'s incoming text appended as a subpath.

    `s` is both the argument and the scratch buffer the result is returned
    through — read the subpath before overwriting.  It used to be cleared
    first, so `directory("sub")` silently ignored "sub" and returned the bare
    cwd, though the signature and docs have always offered the subpath.
    */
    #[must_use]
    pub fn os_directory(s: &mut String) -> crate::keys::Str {
        *s = Self::os_directory_native(s);
        crate::keys::Str::new(s)
    }

    /**
    Get the home directory, with `s`'s incoming text appended as a subpath.
    See [`Stores::os_directory`] on why `s` is both argument and buffer.
    */
    #[must_use]
    pub fn os_home(s: &mut String) -> crate::keys::Str {
        *s = Self::os_home_native(s);
        crate::keys::Str::new(s)
    }

    /**
    Get the executable's directory, with `s`'s incoming text appended as a
    subpath.  See [`Stores::os_directory`] on why `s` is both argument and
    buffer.
    */
    #[must_use]
    pub fn os_executable(s: &mut String) -> crate::keys::Str {
        *s = Self::os_executable_native(s);
        crate::keys::Str::new(s)
    }

    /// Native-codegen variant of `os_directory` that returns an owned `String`.
    /// `sub` is the optional subpath argument (empty for none).
    #[must_use]
    pub fn os_directory_native(sub: &str) -> String {
        #[cfg(not(feature = "wasm"))]
        let base = {
            let mut s = String::new();
            if let Ok(v) = std::env::current_dir() {
                s += &v.to_string_lossy();
            }
            s
        };
        #[cfg(feature = "wasm")]
        let base = crate::wasm::host_fs_cwd();
        Self::dir_with_sub(&base, sub)
    }

    /// Return the byte at position `idx` (0..len) as i64 0-255.
    /// Out-of-bounds (idx < 0 or idx >= len) returns 0 — same
    /// neutral value `text_character` uses for OOB.  Unlike
    /// `text_character` which walks back through UTF-8
    /// continuation bytes and decodes a codepoint, this is a
    /// pure O(1) byte read.  Use for ASCII-heavy scanning hot
    /// paths (tokenisers, regex-like scanners) where the UTF-8
    /// decode is wasted work — every non-ASCII byte still
    /// returns a valid 0-255 number; the caller compares against
    /// ASCII constants so it doesn't matter what the byte means.
    #[must_use]
    pub fn text_byte_at_native(s: &str, idx: i64) -> i64 {
        let bytes = s.as_bytes();
        let len = bytes.len() as i64;
        let i = if idx < 0 { idx + len } else { idx };
        if i < 0 || i >= len {
            return 0;
        }
        i64::from(bytes[i as usize])
    }

    /// Build a `text` from the raw bytes of a `vector<u8>` — the inverse of
    /// `byte_at`.  Decodes the bytes as UTF-8; returns the decoded owned
    /// `String` so every binary decoder (CBOR text, HPKE byte composition)
    /// can turn an assembled byte buffer back into text.
    ///
    /// `bytes` is the argument `DbRef` (it points at the OWNING field, the
    /// same shape `n_json_array` reads): the inner vector record is read from
    /// `(bytes.rec, bytes.pos)`, the element count lives at offset 4 of that
    /// record, and the payload starts at offset 8 (`Store::buffer`) — the
    /// `vector::alloc_vector_from_bytes` layout.
    ///
    /// Invalid UTF-8 returns the empty string rather than panicking — the
    /// stdlib convention for a loft-safe primitive (`text_byte_at_native`
    /// returns 0 for an out-of-bounds read for the same reason).  A caller
    /// that needs to distinguish "empty input" from "invalid bytes" should
    /// validate before decoding.
    #[must_use]
    /// `text_from_bytes(bytes, lo, hi)`: the text of the byte range `lo..hi`, read in
    /// place — no slice vector is built.  Bounds clamp to the live length as a slice's do;
    /// a reversed or empty range, a null buffer and invalid UTF-8 answer "".
    pub fn text_from_bytes_range(&mut self, bytes: DbRef, lo: i64, hi: i64) -> String {
        let length = i64::from(vector::length_vector(&bytes, &self.allocations));
        if bytes.rec == 0 || bytes.pos == 0 || length == 0 {
            return String::new();
        }
        // @FR-Slice-Value — a negative bound counts from the END (`size + bound`, floored at the
        // start), as `bytes[lo..hi]` does, which this function stands in for; a clamp alone read
        // `text_from_byte_range(b, -3, 2)` as `b[0..2]` where the slice answers "".
        let bound = |b: i64| {
            if b < 0 {
                (b + length).max(0)
            } else {
                b.min(length)
            }
        };
        let lo = bound(lo);
        let hi = bound(hi);
        if hi <= lo {
            return String::new();
        }
        let store = self.store(&bytes);
        let vec_rec = store.get_u32_raw(bytes.rec, bytes.pos);
        if vec_rec == 0 {
            return String::new();
        }
        let raw = &store.bytes_of(vec_rec)[lo as usize..hi as usize];
        String::from_utf8(raw.to_vec()).unwrap_or_default()
    }

    pub fn text_from_bytes_native(&mut self, bytes: DbRef) -> String {
        let length = vector::length_vector(&bytes, &self.allocations);
        if bytes.rec == 0 || bytes.pos == 0 || length == 0 {
            return String::new();
        }
        let store = self.store(&bytes);
        let vec_rec = store.get_u32_raw(bytes.rec, bytes.pos);
        if vec_rec == 0 {
            return String::new();
        }
        // `bytes_of` is the payload slice starting at offset 8; the live length
        // (offset 4) bounds it — trailing capacity slack is ignored.  A READ, so a
        // foreign store (@PLN174) answers it too.
        let raw = &store.bytes_of(vec_rec)[..length as usize];
        String::from_utf8(raw.to_vec()).unwrap_or_default()
    }

    /// Modification time of `path` as Unix epoch SECONDS (i64).
    /// Returns 0 on missing file, IO error, or pre-epoch dates.
    /// SECONDS not milliseconds — matches scan.sh's `stat -c %Y`
    /// / `stat -f %m` semantics so date-window filters
    /// (plans_recent's 60-day cutoff) get the same boundary
    /// behaviour as the bash port.  Use `ymd_days_ago(N)` for
    /// the cutoff and convert the seconds-since-epoch to
    /// YYYY-MM-DD for the lexicographic compare.
    #[must_use]
    pub fn os_mtime_native(path: &str) -> i64 {
        crate::file_access::modified(crate::file_access::at(path))
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs() as i64)
    }

    /// `YYYY-MM-DD` of today minus `days`, UTC.  Wraps the
    /// `days_to_ymd` algorithm in `src/logger.rs`.  Reused by the
    /// loft `ymd_days_ago(days)` builtin (interp + native via the
    /// `#rust` template).  Negative `days` clamps to today.
    #[must_use]
    pub fn ymd_days_ago_native(days: i64) -> String {
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let today_days = now_secs / 86_400;
        let target_days = today_days.saturating_sub(days.max(0) as u64);
        let (y, m, d) = crate::logger::days_to_ymd(target_days);
        format!("{y:04}-{m:02}-{d:02}")
    }

    /// Human-readable snapshot of every LIVE store's internal memory
    /// utilisation — total capacity vs actual claimed data vs free space,
    /// record / free-block counts, and the largest stores by capacity
    /// with their creation site and type.  Exposed to loft as
    /// `store_memory()` for diagnosing memory growth in a running program.
    ///
    /// Each per-store line shows `bc:<created_at>` — the bytecode position
    /// where the store was allocated.  On the interpreter that maps back
    /// to source via the `LOFT_LOG=static` bytecode dump; on `--native`
    /// there are no bytecode positions so it reads `bc:0` and only the
    /// `type` name identifies the origin.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn memory_report(&self) -> String {
        let mut live = 0u32;
        let (mut cap, mut data, mut free, mut recs, mut free_blk, mut mergeable) =
            (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
        // (store index, usage, created_at bytecode pos, known_type)
        let mut rows: Vec<(usize, crate::store::StoreUsage, u32, u16)> = Vec::new();
        for (i, s) in self.allocations.iter().enumerate() {
            // The program's heap stores only: a state's value stack and its constant store are
            // how the interpreter executes (STORE_MODEL D26), and a compiled program has
            // neither, so the report answers the same on both backends.
            if !s.live || s.runtime_own {
                continue;
            }
            let u = s.usage();
            live += 1;
            cap += u64::from(u.capacity_words);
            data += u64::from(u.claimed_words);
            free += u64::from(u.free_words);
            recs += u64::from(u.claimed_count);
            free_blk += u64::from(u.free_count);
            mergeable += u64::from(u.mergeable_free_pairs);
            rows.push((i, u, s.created_at, s.known_type));
        }
        rows.sort_by_key(|r| std::cmp::Reverse(r.1.capacity_words));
        let mb = |w: u64| (w as f64) * 8.0 / 1_048_576.0;
        let pct = |a: u64, b: u64| {
            if b == 0 {
                0.0
            } else {
                100.0 * (a as f64) / (b as f64)
            }
        };
        let mut out = format!(
            "stores: {live} live | cap {:.2} MB | data {:.2} MB ({:.0}%) | free {:.2} MB | records {recs} | free-blocks {free_blk} | mergeable-pairs {mergeable}",
            mb(cap),
            mb(data),
            pct(data, cap),
            mb(free)
        );
        use std::fmt::Write as _;
        for (i, u, created_at, kt) in rows.iter().take(8) {
            let tname = if (*kt as usize) < self.types.len() {
                self.types[*kt as usize].name.clone()
            } else {
                "?".to_string()
            };
            let _ = write!(
                out,
                "\n  #{i:<5} {:>8.3} MB  used {:>3.0}%  recs {:<5} free-blk {:<4} mergeable {:<4} largest-free {:<7}w  tail {:>3.0}% inner {:>3.0}%  type {tname} bc:{created_at}",
                mb(u64::from(u.capacity_words)),
                u.used_pct(),
                u.claimed_count,
                u.free_count,
                u.mergeable_free_pairs,
                u.largest_free_words,
                // Where this store's free space actually sits.  `tail` is above
                // the last record — a persisted image already drops it.  `inner`
                // is between records, and only relocation recovers that, so a
                // high `inner` is what makes a shrunk store persist large.
                pct(
                    u64::from(u.capacity_words.saturating_sub(u.live_end_words)),
                    u64::from(u.capacity_words)
                ),
                pct(
                    u64::from(u.live_end_words.saturating_sub(u.claimed_words)),
                    u64::from(u.capacity_words)
                ),
            );
        }
        out
    }

    /// Native-codegen variant of `os_home` that returns an owned `String`.
    /// `sub` is the optional subpath argument (empty for none).
    #[must_use]
    pub fn os_home_native(sub: &str) -> String {
        #[cfg(not(feature = "wasm"))]
        let base = {
            let mut s = String::new();
            if let Some(v) = dirs::home_dir() {
                s += &v.to_string_lossy();
            }
            s
        };
        #[cfg(feature = "wasm")]
        let base = crate::wasm::host_fs_user_dir();
        Self::dir_with_sub(&base, sub)
    }

    /// Native-codegen variant of `os_executable` that returns an owned `String`.
    /// `sub` is the optional subpath argument (empty for none).
    ///
    /// Returns the DIRECTORY containing `current_exe()` (optionally joined with
    /// `sub`), matching `program_directory` and the wasm host.
    #[must_use]
    pub fn os_executable_native(sub: &str) -> String {
        #[cfg(not(feature = "wasm"))]
        let base = {
            let mut s = String::new();
            if let Ok(v) = std::env::current_exe()
                && let Some(dir) = v.parent()
            {
                s += &dir.to_string_lossy();
            }
            s
        };
        #[cfg(feature = "wasm")]
        let base = crate::wasm::host_fs_program_dir();
        Self::dir_with_sub(&base, sub)
    }

    /// What `source_dir()` answers in code the rustc writer emits (`default/03_text.loft`'s
    /// `#rust"stores.source_dir_given()"` template): the directory THIS `Stores` holds, the
    /// one home the interpreter's native and every file operation read (`resolve_path`).
    ///
    /// A library's functions compiled for the interpreter run inside the interpreter's
    /// process on its `Stores`.  Read from the process there (the environment, the
    /// executable's place) and `source_dir()` inside a library answers where the `loft`
    /// binary is, while the program beside it answers where the program is.  A native
    /// program's `main` fills the field from [`Stores::source_dir_native`] before anything
    /// runs, so it answers the same as before; an entry that left the field empty still
    /// gets that answer.
    #[must_use]
    pub fn source_dir_given(&self) -> String {
        if self.source_dir.is_empty() {
            return Self::source_dir_native();
        }
        // `@FR-Path-Sep` — given in the portable form, like every directory loft gives.
        crate::file_access::given(&self.source_dir)
    }

    /// What a native program's `main` fills `Stores::source_dir` with at start.
    ///
    /// #255 / @PLN9 Phase 1: under `--native` the program's "own directory" is
    /// the **executable's directory** for a standalone bundle (a compiled
    /// binary has no source tree, so the binary's location is the
    /// program-relative anchor) — but in DRIVER mode the executable is a
    /// generated artifact in the cache/tmp dir, so the driver hands the real
    /// program dir down via `LOFT_SOURCE_DIR`, which wins when set.  This
    /// mirrors `current_exe()` use in `native_utils::loft_lib_dir_for`.
    /// Returns "" only when `current_exe()` is unavailable (e.g. some
    /// sandboxed wasm hosts) — callers treat empty as "no anchor, fall back
    /// to cwd".
    #[must_use]
    pub fn source_dir_native() -> String {
        // #255 / @PLN9 Phase 1w: under wasm there is no executable path
        // (`current_exe()` is unreliable / empty under WASI).  The program's
        // effective "own directory" is the host's working directory — the WASI
        // preopen under wasmtime, or the asset base the browser host serves from
        // — which is also where relative file ops already resolve.  Under the
        // browser (no filesystem) `current_dir()` returns Err → "", and an empty
        // anchor makes `resolve_path` fall back to passthrough, letting the host
        // bridge resolve — the correct behaviour there.
        #[cfg(target_arch = "wasm32")]
        {
            return std::env::current_dir()
                .ok()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Driver mode: the executable is a generated artifact in the
            // cache/tmp dir — ITS dir is never where the program's assets
            // live.  The driver hands the real program dir down at spawn
            // (`LOFT_SOURCE_DIR`); a standalone bundle runs without the env
            // and keeps the executable-dir anchor.
            // `@FR-Path-Sep` — given in the portable form, like every directory loft gives.
            if let Ok(d) = std::env::var("LOFT_SOURCE_DIR") {
                return crate::file_access::given(&d);
            }
            std::env::current_exe()
                .ok()
                .as_deref()
                .and_then(std::path::Path::parent)
                .map(|d| crate::file_access::given(&d.to_string_lossy()))
                .unwrap_or_default()
        }
    }

    /// Native backend for the stdlib `temp_dir()` (#635): the OS temporary
    /// directory, curated so a program does not hand-roll the `TMPDIR` vs
    /// `TEMP`/`TMP` platform branch (which silently returns the wrong value
    /// cross-platform, and misses the `/tmp` fallback where those vars are unset).
    ///
    /// Empty ONLY where the target has no OS temp dir — the browser, which has no
    /// filesystem. The `temp_dir()` wrapper maps that empty to `null`, so the
    /// absence is loud rather than a silently-wrong path (the mistake #620 made
    /// for the clock). Native and WASI always yield a path.
    #[must_use]
    pub fn os_temp_dir_native() -> String {
        #[cfg(all(target_arch = "wasm32", not(target_os = "wasi")))]
        {
            String::new()
        }
        #[cfg(not(all(target_arch = "wasm32", not(target_os = "wasi"))))]
        {
            crate::file_access::given(&std::env::temp_dir().to_string_lossy())
        }
    }

    /// Native backend for the stdlib `cache_dir()` (#635): loft's own per-user
    /// cache root — `$XDG_CACHE_HOME/loft`, else `$HOME/.cache/loft` — the same
    /// directory the engine caches into ([`crate::cache::cache_base_dir`]). Empty
    /// on the browser (no filesystem), mapped to `null` by the `cache_dir()`
    /// wrapper.
    #[must_use]
    pub fn os_cache_dir_native() -> String {
        #[cfg(all(target_arch = "wasm32", not(target_os = "wasi")))]
        {
            String::new()
        }
        #[cfg(not(all(target_arch = "wasm32", not(target_os = "wasi"))))]
        {
            crate::file_access::given(&crate::cache::cache_base_dir().to_string_lossy())
        }
    }
}

impl Debug for ShowDb<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "({},{}):{}({})",
            self.rec, self.pos, self.stores.types[self.known_type as usize].name, self.known_type
        )
    }
}

impl ShowDb<'_> {
    fn store(&self) -> &Store {
        let r = DbRef {
            store_nr: self.store,
            rec: 0,
            pos: 0,
        };
        self.stores.store(&r)
    }

    /// True when the slot this walker points at holds NULL — one call to the same
    /// `Stores::is_null` a struct field's omission asks, so a render and an omission
    /// cannot disagree about whether a value is there.
    fn is_null_slot(&self) -> bool {
        self.stores
            .is_null(self.store(), self.rec, self.pos, self.known_type)
    }

    /**
    Write data from the database into String s.
    # Panics
    When the database is not correct.
    */
    pub fn write(&self, s: &mut String, indent: u16) {
        if !self.stores.rendering(RenderState::enter) {
            return;
        }
        self.write_chain(s, indent);
        self.stores.rendering(|r| r.depth -= 1);
    }

    /// [`Self::write`] once the nesting bound allowed it.
    fn write_chain(&self, s: &mut String, indent: u16) {
        // `@FR-L-OutOfLine` — a chain of out-of-line children is rendered as a LOOP: the last
        // field's child is left in `RENDER_TAIL` by the frame that met it, and the closing
        // text of every frame it leaves waits in `RENDER_CLOSERS` until the chain ends.
        let mark = self.stores.rendering(|r| r.closers.len());
        // `@FR-F-Render-Ref` — a chained child is written at the path its field had.
        let saved_path = with_refs(self.stores, |r| r.path.clone());
        self.write_one(s, indent);
        while let Some((rec, pos, known_type, ind)) = self.stores.rendering(|r| r.tail.take()) {
            with_refs(self.stores, |r| {
                if let Some(p) = r.tail_path.take() {
                    r.path = p;
                }
            });
            let sub = ShowDb {
                rec,
                pos,
                known_type,
                ..*self
            };
            sub.write_one(s, ind);
        }
        self.stores.rendering(|r| {
            while r.closers.len() > mark {
                let text = r.closers.pop().unwrap_or_default();
                s.push_str(&text);
            }
        });
        if let Some(p) = saved_path {
            with_refs(self.stores, |r| r.path = p);
        }
    }

    /// Closing text of a record: written now, or — while a child chain is pending in
    /// `RENDER_TAIL` — after the chain, in the order the frames close.
    fn write_close(&self, s: &mut String, text: &str) {
        let pending = self.stores.rendering(|r| {
            if r.tail.is_some() {
                r.closers.push(text.to_string());
            }
            r.tail.is_some()
        });
        if !pending {
            s.push_str(text);
        }
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn write_one(&self, s: &mut String, indent: u16) {
        if self.dump {
            // Trace form (`#store.rec` references + truncation) — its own emission rules.
            self.write_dump(s, indent);
            return;
        }
        if self.rec == 0 {
            write!(s, "null").unwrap();
            return;
        }
        // `@C177`, `(F-Mode)` — in a DISPLAY render a type's own `operator to_text` renders it,
        // at any depth: leave a marker, filled once the walk is done (the walk cannot run loft).
        if !self.json && !self.loft {
            let db = DbRef {
                store_nr: self.store,
                rec: self.rec,
                pos: self.pos,
            };
            let k = self.stores.rendering(|r| {
                let o = r
                    .display
                    .iter()
                    .find(|(t, _)| *t == self.known_type)
                    .map(|(_, o)| *o)?;
                r.overridden.push((db, o));
                Some(r.overridden.len() - 1)
            });
            if let Some(k) = k {
                write!(s, "{OVR_MARK_OPEN}{k}{OVR_MARK_CLOSE}").unwrap();
                return;
            }
        }
        // `@FR-F-Render-Ref` — a record's pointer is the path the walk wrote it at, first one wins.
        if matches!(
            self.stores
                .types
                .get(self.known_type as usize)
                .map(|t| &t.parts),
            Some(Parts::Struct(_) | Parts::EnumValue(_, _) | Parts::Enum(_))
        ) {
            with_refs(self.stores, |r| {
                r.at.entry((self.store, self.rec, self.pos))
                    .or_insert_with(|| json_pointer(&r.path));
            });
        }
        if self.known_type == 0 || self.known_type == 1 {
            // A wide integer's null IS `i64::MIN` — the sentinel `Stores::is_null` reads,
            // and a value the `integer` range excludes, so no real number can be mistaken
            // for it.  Rendering it raw printed `-9223372036854775808` where the element
            // read of the same slot answers `null`: one absent value, two answers.  (The
            // schema carries no nullable flag for the wide widths — nullability is a
            // schema fact per `@FR-L-Null` (`formal/layout.md`) and the base type is shared —
            // so the sentinel is the only thing that can say it, for both.)
            if self.is_null_slot() {
                s.push_str("null");
            } else if self.known_type == 0 {
                write!(s, "{}", self.store().get_int(self.rec, self.pos)).unwrap();
            } else {
                write!(s, "{}", self.store().get_long(self.rec, self.pos)).unwrap();
            }
        } else if self.known_type == 2 {
            let v = self.store().get_single(self.rec, self.pos);
            // `@FR-F-Render` — a float or single null (its NaN) renders as the word `null`, in
            // an element or a field exactly as in a hole (`ops::format_float`).  Written raw it
            // was `NaN`, which `:j` then put on the wire as invalid JSON.
            if v.is_nan() {
                s.push_str("null");
            } else if self.loft {
                s.push_str(&ensure_decimal(&crate::ops::shortest_f32(v)));
            } else {
                s.push_str(&crate::ops::shortest_f32(v));
            }
        } else if self.known_type == 3 {
            let v = self.store().get_float(self.rec, self.pos);
            if v.is_nan() {
                s.push_str("null");
            } else if self.loft {
                s.push_str(&ensure_decimal(&crate::ops::shortest_f64(v)));
            } else {
                s.push_str(&crate::ops::shortest_f64(v));
            }
        } else if self.known_type == 4 {
            // 255 = @PLN17's three-state-boolean null sentinel (@C73); inert for two-state.
            s.push_str(match self.store().get_byte(self.rec, self.pos, 0) {
                0 => "false",
                255 => "null",
                _ => "true",
            });
        } else if self.known_type == 5 {
            let text_nr = self.store().get_u32_raw(self.rec, self.pos);
            if text_nr != 0 && text_nr >= self.store().capacity_words() {
                // A handle pointing OUTSIDE the store is corruption, not absence — the two
                // must not render alike, or a broken store reads as an empty field.  JSON and
                // loft have no spelling for "corrupt", so they still say `null`.
                if self.json || self.loft {
                    s.push_str("null");
                } else {
                    write!(s, "<bad-text:{text_nr}>").unwrap();
                }
            } else if self.store().text_is_null(self.rec, self.pos) {
                // @FR-F-Render — a null text renders as the word `null` in EVERY mode, and
                // @FR-L-Null-Text says which slots are null (`Store::text_is_null`); in JSON
                // and loft it also keeps SQL NULL distinct from `''` across a round trip rather
                // than collapsing both to a string.
                s.push_str("null");
            } else {
                let text_val = self.store().get_str(text_nr);
                if self.json || self.loft {
                    // loft string literals accept the same escapes as JSON
                    // (`\"`, `\n`, `\\`, …), so the JSON escaper produces a
                    // re-parseable loft text literal too.
                    write_json_escaped(s, text_val);
                } else {
                    s.push('\"');
                    s.push_str(text_val);
                    s.push('\"');
                }
            }
        } else if self.known_type == 6 {
            // `character`: its in-band null is CODEPOINT 0 (`formal/types.md`), matching
            // `Stores::is_null`.
            let i = self.store().get_u32_raw(self.rec, self.pos);
            let ch = if i == 0 { None } else { char::from_u32(i) };
            match ch {
                // JSON has no character literal, so JSON mode emits a one-character
                // STRING (keeping `to_json()` round-trippable through loft's JSON parser)
                // while loft render emits `'q'`.
                Some(c) if self.json => {
                    let mut one = String::new();
                    one.push(c);
                    write_json_escaped(s, &one);
                }
                Some(c) => write!(s, "'{c}'").unwrap(),
                // Every mode spells absence the same way, as the other widths do — a
                // `vector<integer?>` element renders `null` in the plain display too, and
                // a character that rendered as NOTHING put `['a',,'c']` on the screen.
                None => s.push_str("null"),
            }
        } else if (self.known_type as usize) < self.stores.types.len() {
            match &self.stores.types[self.known_type as usize].parts {
                Parts::Enum(vals) => {
                    // P54 Q3 second half — when serialising in JSON mode
                    // and the parent enum is JsonValue, render the
                    // *value* of the variant (the JSON the JsonValue
                    // semantically represents), not the
                    // discriminant-tagged debug shape.  E.g. an inline
                    // JString { value: "hi" } renders as `"hi"`, not as
                    // `JString { value: "hi" }` or `{"JString":...}`.
                    if self.json && self.stores.types[self.known_type as usize].name == "JsonValue"
                    {
                        self.write_jsonvalue(s, indent);
                        return;
                    }
                    // @PLN25 single-payload — a synthetic `__nullable<S>` enum formats
                    // TRANSPARENTLY: a present element renders as the dense `S` (no `Some`
                    // wrapper), an absent one as `null`.  The dense `S` lives in the `Some`
                    // variant's inline `payload` field, so render a sub-view at the payload
                    // offset typed as the dense struct — its own `write` emits the loft type
                    // name / `{…}` body.  Without this, `{v[i]}` showed `{payload: {…}}`.
                    if self.stores.types[self.known_type as usize]
                        .name
                        .starts_with("__nullable<")
                    {
                        let v = self.store().get_byte(self.rec, self.pos, 0);
                        if v <= 0 {
                            s.push_str("null");
                        } else if (v as usize - 1) < vals.len() {
                            let some_tp = vals[v as usize - 1].0;
                            if some_tp != u16::MAX
                                && let Parts::EnumValue(_, st) =
                                    &self.stores.types[some_tp as usize].parts
                                && let Some(pf) = st.iter().find(|f| f.name == "payload")
                            {
                                let sub = ShowDb {
                                    stores: self.stores,
                                    store: self.store,
                                    rec: self.rec,
                                    pos: self.pos + u32::from(pf.position),
                                    known_type: pf.content,
                                    pretty: self.pretty,
                                    json: self.json,
                                    loft: self.loft,
                                    dump: self.dump,
                                    compact: self.compact,
                                    max_depth: self.max_depth,
                                    max_elements: self.max_elements,
                                };
                                sub.write(s, indent);
                            }
                        }
                        return;
                    }
                    let v = self.store().get_byte(self.rec, self.pos, 0);
                    let known = v > 0 && (v as usize - 1) < vals.len();
                    // loft#768 — in JSON an enum-TYPED position wraps its variant the
                    // same way an enum-VALUE position does (`Parts::EnumValue` below):
                    // `{"Circle":{"r":2}}`. Writing the tag bare produced
                    // `{"kind":Circle {"r":2}}`, which is not JSON at all — an unquoted
                    // token in value position — so `json_parse` rejected the WHOLE
                    // document and a struct holding an enum could not be read back at
                    // all. The reader already accepts this shape (`walk_parsed_into`
                    // takes a one-entry object as a tagged variant), so writer and
                    // reader now name one shape between them.
                    //
                    // An absent discriminant, and one naming no variant this schema
                    // has, are both `null`: JSON has no way to spell "a variant I
                    // cannot name", and the reader already degrades an unknown tag to
                    // the null sentinel rather than guessing a variant.
                    if self.json {
                        if !known {
                            s.push_str("null");
                            return;
                        }
                        let (variant_tp, variant_name) = &vals[v as usize - 1];
                        write!(s, "{{\"{variant_name}\":").unwrap();
                        // A variant with no payload type at all still gets a body, so
                        // every variant reads back through one code path.
                        if *variant_tp != u16::MAX
                            && let Parts::EnumValue(_, st) =
                                &self.stores.types[*variant_tp as usize].parts
                        {
                            self.write_struct(s, st, indent);
                        } else {
                            s.push_str("{}");
                        }
                        self.write_close(s, "}");
                        return;
                    }
                    // `@FR-F-Render` — a plain enum's null is the `0xFF` discriminant (`0` reads
                    // absent too): both render `null`, as the cast to text answers.  Reaching
                    // the `?` below for it printed `e:?` for a null enum FIELD (@C143).
                    let enum_val = if v == 0 || v == 255 {
                        "null"
                    } else if known {
                        &vals[v as usize - 1].1
                    } else {
                        "?"
                    };
                    let tp_nr = if v <= 0 || (v as usize - 1) >= vals.len() {
                        u16::MAX
                    } else {
                        vals[v as usize - 1].0
                    };
                    let payload = match tp_nr {
                        u16::MAX => None,
                        _ => match &self.stores.types[tp_nr as usize].parts {
                            Parts::EnumValue(_, st) => Some(st),
                            _ => None,
                        },
                    };
                    if self.json {
                        // Reached when the value is typed as the ENUM (a field, a
                        // vector element, a nested record); the `Parts::EnumValue`
                        // arm below is reached when it is typed as the VARIANT
                        // (a bare construction). Both are the same value, so both
                        // emit the same JSON: a quoted variant name, or a
                        // single-key object keyed by it when the variant carries
                        // fields. Rendering the name bare — `{"kind":Circle {…}}` —
                        // is not JSON at all, and `json_parse` rejected the whole
                        // document rather than just that field (loft#768).
                        if let Some(st) = payload {
                            write!(s, "{{\"{enum_val}\":").unwrap();
                            self.write_struct(s, st, indent);
                            self.write_close(s, "}");
                        } else {
                            // Payload-less (and the absent discriminant): the
                            // same rule the SCALAR route uses, asked in one place.
                            // A discriminant outside a byte is already corrupt;
                            // 0 is the absent case, which renders as `null`.
                            let discr = u8::try_from(v).unwrap_or(0);
                            s.push_str(&self.stores.enum_val_json(self.known_type, discr));
                        }
                        return;
                    }
                    // loft qualifies a real variant so it re-parses unambiguously (a bare
                    // `Variant` can't infer its enum type in the language parser):
                    // `Enum.Variant`, and `Enum::Variant {…}` for one written with its fields,
                    // the only spelling that takes them.
                    if self.loft && v > 0 && (v as usize - 1) < vals.len() {
                        let of = if payload.is_some() { "::" } else { "." };
                        write!(s, "{}{of}", self.stores.shown_name(self.known_type)).unwrap();
                    }
                    s.push_str(enum_val);
                    if let Some(st) = payload {
                        s.push(' ');
                        self.write_struct(s, st, indent);
                    }
                }
                Parts::Struct(st) => {
                    // loft prefixes the type name → `TypeName{…}`, a re-parseable
                    // constructor; debug/JSON emit a bare object.
                    if self.loft && !self.as_tuple() {
                        s.push_str(self.stores.shown_name(self.known_type));
                    }
                    self.write_struct(s, st, indent);
                }
                Parts::EnumValue(_, st) => {
                    // wrap struct-enum variant in a discriminant object so JSON
                    // round-trip can identify the variant: {"VariantName":{fields}}.
                    if self.json {
                        let variant_name = &self.stores.types[self.known_type as usize].name;
                        write!(s, "{{\"{variant_name}\":").unwrap();
                        self.write_struct(s, st, indent);
                        self.write_close(s, "}");
                    } else {
                        // loft emits the variant as its own constructor `V{…}`; display text
                        // names it as its enum does, `V {…}`, so one value has one text
                        // whether it is held as its variant or as its enum (`@FR-F-Render`).
                        s.push_str(&self.stores.types[self.known_type as usize].name);
                        if !self.loft {
                            s.push(' ');
                        }
                        self.write_struct(s, st, indent);
                    }
                }
                Parts::Vector(tp)
                | Parts::Sorted(tp, _)
                | Parts::Array(tp)
                | Parts::Ordered(tp, _)
                | Parts::Hash(tp, _)
                | Parts::Index(tp, _)
                | Parts::Radix(tp, _)
                | Parts::Trie(tp, _) => {
                    // `(F-Render)`: a null of any type renders `null`.  A collection field or
                    // local is addressed AT its slot, so its absence is the slot's
                    // (`is_absent_collection`, the one home `== null` asks) — rendered as the
                    // slot's empty list it answered `[]` while `== null` answered true.
                    let here = DbRef {
                        store_nr: self.store,
                        rec: self.rec,
                        pos: self.pos,
                    };
                    if !self.dump
                        && crate::vector::is_absent_collection(&here, &self.stores.allocations)
                    {
                        s.push_str("null");
                    } else {
                        self.write_list(s, *tp, indent);
                    }
                }
                // The four narrow widths ask the ONE null home (`Stores::is_null`, the
                // same one a struct field's omission asks) rather than re-deriving the
                // sentinel here.  Each re-derivation tested a DECODED value against a
                // RAW sentinel, which is only right at `min == 0`: a nullable
                // `limit(10, 255)` element rendered its null as `265`, and the two-byte
                // encodings could not match theirs at all, so a null `u16?` rendered as
                // `-2147483648` — a number, in the place of an absent value.
                Parts::Byte(from, _) => {
                    if self.is_null_slot() {
                        s.push_str("null");
                    } else {
                        write!(s, "{}", self.store().get_byte(self.rec, self.pos, *from)).unwrap();
                    }
                }
                Parts::Short(from, _) => {
                    if self.is_null_slot() {
                        s.push_str("null");
                    } else {
                        write!(s, "{}", self.store().get_short(self.rec, self.pos, *from)).unwrap();
                    }
                }
                Parts::ShortRaw(from, _) => {
                    if self.is_null_slot() {
                        s.push_str("null");
                    } else {
                        write!(s, "{}", self.store().get_i16_raw(self.rec, self.pos, *from))
                            .unwrap();
                    }
                }
                Parts::Int(_, _) => {
                    if self.is_null_slot() {
                        s.push_str("null");
                    } else if self.stores.types[self.known_type as usize].is_function() {
                        self.write_function(s);
                    } else {
                        write!(s, "{}", self.store().get_i32_raw(self.rec, self.pos)).unwrap();
                    }
                }
                // The unsigned twin: the same four bytes, read WITHOUT sign extension.
                Parts::IntRaw(_, _) => {
                    if self.is_null_slot() {
                        s.push_str("null");
                    } else {
                        write!(s, "{}", self.store().get_u32_raw(self.rec, self.pos)).unwrap();
                    }
                }
                // Format a stored DbRef pointer as the three u32 components.
                // Closures don't round-trip through textual format anyway; this
                // gives a recognisable shape for debug output.
                Parts::DbRef => {
                    let store = self.store();
                    let store_nr = store.get_u32_raw(self.rec, self.pos) as u16;
                    let rec = store.get_u32_raw(self.rec, self.pos + 4);
                    let pos = store.get_u32_raw(self.rec, self.pos + 8);
                    // `@FR-H-Removed` — a reference whose target fails `reference_removed`
                    // reads null.  Record 0 is no record: a reference holding it is null,
                    // whatever store number the slot's default left beside it.
                    if rec == 0 || self.stores.reference_removed(store_nr, rec) {
                        s.push_str("null");
                    } else if is_generator_handle(store_nr) {
                        s.push_str("iterator");
                    } else {
                        write!(s, "DbRef({store_nr},{rec},{pos})").unwrap();
                    }
                }
                // `@FR-L-OutOfLine` — an out-of-line field renders as the value it holds: the
                // record number followed, then the content's own routine.  A closure record's
                // child keeps its debug shape: closures do not round-trip through text.
                Parts::ChildRec(content) => {
                    let rec = self.store().get_u32_raw(self.rec, self.pos);
                    if rec == 0 {
                        s.push_str("null");
                    } else if self.stores.child_rec_is_value(*content) {
                        let sub = ShowDb {
                            stores: self.stores,
                            store: self.store,
                            rec,
                            pos: 8,
                            known_type: *content,
                            pretty: self.pretty,
                            json: self.json,
                            loft: self.loft,
                            dump: self.dump,
                            compact: self.compact,
                            max_depth: self.max_depth,
                            max_elements: self.max_elements,
                        };
                        sub.write(s, indent);
                    } else {
                        write!(s, "ChildRec({rec})").unwrap();
                    }
                }
                Parts::Base => {
                    panic!(
                        "Not matching parts:{:?} type:{} name:{}",
                        self.stores.types[self.known_type as usize].parts,
                        self.known_type,
                        self.stores.types[self.known_type as usize].name
                    )
                }
            }
        } else {
            panic!("Undefined known type {}", self.known_type)
        }
    }

    fn write_indent(&self, complex: bool, s: &mut String, indent: u16, zero_test: bool) {
        if complex && zero_test {
            s.push_str(&ShowDb::new_line(indent.saturating_add(1)));
        } else if self.pretty {
            s.push(' ');
        }
    }

    /// `@FR-F-Render` — is this value a tuple, written the way loft writes one: `(1,"a")`?  The
    /// JSON form keeps the object of its members, `{"_0":1,"_1":"a"}`.
    fn as_tuple(&self) -> bool {
        !self.json && self.stores.types[self.known_type as usize].is_tuple()
    }

    fn write_struct(&self, s: &mut String, fields: &[Field], indent: u16) {
        let (open, shut) = if self.as_tuple() {
            ('(', ')')
        } else {
            ('{', '}')
        };
        // Bounded render (the debugger's variables glance): stop descending past the depth
        // limit.  In loft mode the type name is already emitted, so this reads `TypeName{...}`.
        // Never fires for the round-tripping serializers (they pass `max_depth == u16::MAX`),
        // so `show_loft` / `to_json` output stays byte-identical.
        if self.max_depth != u16::MAX && indent >= self.max_depth {
            write!(s, "{open}...{shut}").unwrap();
            return;
        }
        // P54 Q3 second half — when serialising in JSON pretty mode,
        // ALWAYS use the multi-line shape regardless of the type's
        // `complex` flag.  `complex` is set on collection types
        // (vectors, hashes, etc.) for debug-display purposes; it
        // doesn't reflect whether the JSON output should be pretty
        // (newlines + indent vs. inline spaces).  For canonical JSON
        // pretty output, every non-empty struct should multi-line.
        let complex =
            self.pretty && (self.json || self.stores.types[self.known_type as usize].complex);
        let any_visible = Self::has_visible_field(fields);
        // TODO reference to an object inside a field instead of the object itself, show the key
        s.push(open);
        // JSON pretty mode opens the body with a newline + indent
        // (when there's something to emit).  Debug-pretty mode opens
        // with a single space (compact `{ a: 1 }` shape) to match
        // the existing dump format.
        if complex && self.json && any_visible {
            s.push_str(&ShowDb::new_line(indent.saturating_add(1)));
        } else if self.pretty {
            s.push(' ');
        }
        self.write_fields(s, fields, indent, complex);
        let mut close = String::new();
        if complex && any_visible {
            close.push_str(&ShowDb::new_line(indent));
        } else if self.pretty && !complex {
            close.push(' ');
        }
        close.push(shut);
        self.write_close(s, &close);
    }

    /// `@FR-D-Function` — a stored function value is written as the name a text knows it by.  A
    /// list keeps its length: an element without a name is `null` there
    /// ([`Self::has_no_name`]).
    fn write_function(&self, s: &mut String) {
        let nr = self.store().get_u32_raw(self.rec, self.pos);
        match self.stores.types[self.known_type as usize].function_name(nr) {
            Some(name) if self.loft => s.push_str(name),
            Some(name) => write_json_escaped(s, name),
            None => s.push_str("null"),
        }
    }

    /// `@FR-D-Function` — does field `f` hold a function without a name, a closure or a lambda?
    /// The render of the record leaves such a field out.
    fn has_no_name(&self, f: &Field) -> bool {
        let row = &self.stores.types[f.content as usize];
        if !row.is_function() {
            return false;
        }
        let nr = self
            .store()
            .get_u32_raw(self.rec, self.pos + u32::from(f.position));
        nr != 0 && row.function_name(nr).is_none()
    }

    /// Return true iff `fields` contains at least one entry that
    /// `write_fields` would emit — every field but the ones [`Field::is_shown`]
    /// leaves out.  Used by `write_struct` so the JSON-pretty open-brace newline only
    /// fires when there's something inside.
    fn has_visible_field(fields: &[Field]) -> bool {
        (0..fields.len()).any(|i| Field::is_shown(fields, i))
    }

    /// A member's `name:` in front of its value.
    fn write_name(&self, s: &mut String, name: &str) {
        let quote = if self.json { "\"" } else { "" };
        let gap = if self.pretty { " " } else { "" };
        write!(s, "{quote}{name}{quote}:{gap}").unwrap();
    }

    fn write_fields(&self, s: &mut String, fields: &[Field], indent: u16, complex: bool) {
        let mut first = true;
        let last = (0..fields.len()).rfind(|i| Field::is_shown(fields, *i));
        // A tuple's members go by their place, so one holding a function without a name is not
        // left out: it is `null`, as a list's element is.
        let tuple = self.as_tuple();
        for (f_nr, fld) in fields.iter().enumerate() {
            if !Field::is_shown(fields, f_nr) || (!tuple && self.has_no_name(fld)) {
                continue;
            }
            if first {
                first = false;
            } else {
                s.push(',');
                self.write_indent(complex, s, indent, true);
            }
            if !tuple {
                self.write_name(s, &fld.name);
            }
            // `@FR-F-Render-Ref` — the field's name is its segment of the path; a reference field
            // leaves a marker its target's pointer replaces once the render knows it.
            let tracked = with_refs(self.stores, |r| r.path.push(fld.name.clone())).is_some();
            if tracked
                && matches!(self.stores.types[fld.content as usize].parts, Parts::DbRef)
                && self.write_reference_marker(s, u32::from(fld.position), fld.target)
            {
                with_refs(self.stores, |r| r.path.pop());
                continue;
            }
            // `@FR-L-OutOfLine` — the LAST field's child is rendered by `write`'s loop.
            if Some(f_nr) == last
                && let Parts::ChildRec(content) = self.stores.types[fld.content as usize].parts
                && self.stores.child_rec_is_value(content)
            {
                let rec = self
                    .store()
                    .get_u32_raw(self.rec, self.pos + u32::from(fld.position));
                if rec != 0 {
                    self.stores.rendering(|r| {
                        r.tail = Some((rec, 8, content, indent.saturating_add(1)));
                    });
                    with_refs(self.stores, |r| {
                        r.tail_path = Some(r.path.clone());
                        r.path.pop();
                    });
                    continue;
                }
            }
            let sub = ShowDb {
                stores: self.stores,
                store: self.store,
                rec: self.rec,
                pos: self.pos + u32::from(fld.position),
                known_type: fld.content,
                pretty: self.pretty,
                json: self.json,
                loft: self.loft,
                dump: self.dump,
                compact: self.compact,
                max_depth: self.max_depth,
                max_elements: self.max_elements,
            };
            sub.write(s, indent.saturating_add(1));
            with_refs(self.stores, |r| r.path.pop());
        }
    }

    /// `@FR-F-Render-Ref` — write the reference stored at field offset `at` as a marker naming
    /// its target (of known type `target`), under a render that tracks references.  `false`
    /// leaves the slot to the ordinary renderer: a null or removed reference (`null`,
    /// `@FR-H-Removed`) and a generator handle (`iterator`) are no pointers.
    fn write_reference_marker(&self, s: &mut String, at: u32, target: u16) -> bool {
        let store = self.store();
        let store_nr = store.get_u32_raw(self.rec, self.pos + at) as u16;
        let rec = store.get_u32_raw(self.rec, self.pos + at + 4);
        let pos = store.get_u32_raw(self.rec, self.pos + at + 8);
        if rec == 0
            || store_nr == u16::MAX
            || self.stores.reference_removed(store_nr, rec)
            || is_generator_handle(store_nr)
        {
            return false;
        }
        let k = with_refs(self.stores, |r| {
            r.targets.push((DbRef { store_nr, rec, pos }, target));
            r.targets.len() - 1
        });
        let Some(k) = k else {
            return false;
        };
        write!(s, "{REF_MARK_OPEN}{k}{REF_MARK_CLOSE}").unwrap();
        true
    }

    fn new_line(indent: u16) -> String {
        let mut res = "\n".to_string();
        for _ in 0..indent {
            res += "  ";
        }
        res
    }

    /// The format walk's element step.  `Stores::next` strides a vector by its
    /// element type's own size, which holds for every element shape — including
    /// a NESTED vector (`Data::vector_element_type` registers a real
    /// `vector<inner>` whose row is the inner vector's 4-byte handle).
    fn next_element(&self, data: &DbRef, pos: &mut i32) -> DbRef {
        self.stores.next(data, pos, self.known_type)
    }

    fn write_list(&self, s: &mut String, content: u16, indent: u16) {
        let data = DbRef {
            store_nr: self.store,
            rec: self.rec,
            pos: self.pos,
        };
        // Bounded render: a vector past the depth limit collapses to `[...]` (debugger
        // glance).  Unlimited (`max_depth == u16::MAX`) never triggers, so round-trip output
        // is unchanged.
        if self.max_depth != u16::MAX && indent >= self.max_depth {
            s.push_str("[...]");
            return;
        }
        let complex = self.pretty && self.stores.types[content as usize].complex;
        s.push('[');
        // The kinds whose elements are not reached by `next`: each is walked by the module
        // that owns its layout — a hash in key order, a spatial in its tree's order, a trie in
        // key order — and rendered as the list of those records (`@FR-F-Render`).
        let walked = match self.stores.types[self.known_type as usize].parts {
            Parts::Hash(_, _) => Some(crate::hash::records_sorted(
                &data,
                &self.stores.allocations,
                self.stores.keys(self.known_type),
            )),
            Parts::Radix(_, _) => Some(record_refs(
                &data,
                crate::radix_db::records(&data, &self.stores.allocations),
            )),
            Parts::Trie(_, _) => Some(record_refs(
                &data,
                crate::trie_db::records(&data, &self.stores.allocations),
            )),
            _ => None,
        };
        if let Some(recs) = walked {
            self.write_records(s, content, indent, &recs, complex);
            return;
        }
        let mut pos = i32::MAX;
        let mut first_elm = true;
        let mut count: u32 = 0;
        loop {
            if data.rec == 0 {
                break;
            }
            let rec = self.next_element(&data, &mut pos);
            if rec.rec == 0 {
                break;
            }
            // Bounded render: stop after `max_elements` and mark the tail.  `count` is `u32`
            // (never wraps) and the guard is gated on a finite limit, so the unlimited
            // serializers emit every element exactly as before.
            if self.max_elements != u16::MAX && count >= u32::from(self.max_elements) {
                s.push_str(",...");
                break;
            }
            if first_elm {
                if self.pretty {
                    self.write_indent(complex, s, indent, true);
                }
                first_elm = false;
            } else {
                s.push(',');
                if self.pretty {
                    if matches!(
                        self.stores.types[content as usize].parts,
                        Parts::Struct(_) | Parts::EnumValue(_, _)
                    ) {
                        self.write_indent(true, s, indent, true);
                    } else {
                        self.write_indent(complex, s, indent, false);
                    }
                }
            }
            let sub = ShowDb {
                stores: self.stores,
                store: self.store,
                rec: rec.rec,
                pos: rec.pos,
                known_type: content,
                pretty: self.pretty,
                json: self.json,
                loft: self.loft,
                dump: self.dump,
                compact: self.compact,
                max_depth: self.max_depth,
                max_elements: self.max_elements,
            };
            // `@FR-F-Render-Ref` — an element's position is its segment of the path.
            with_refs(self.stores, |r| r.path.push(count.to_string()));
            sub.write(s, indent.saturating_add(1));
            with_refs(self.stores, |r| r.path.pop());
            count += 1;
        }
        if self.pretty {
            s.push(' ');
        }
        s.push(']');
    }

    /// The elements `recs` of a hash, a spatial or a trie, in the order their owning
    /// module's walk gives them.
    ///
    /// For a hash, [`crate::hash::records_sorted`] walks the packed arena `(rec, pos)`
    /// entries directly so struct fields holding a `hash<…>` format through the same
    /// layout rules as lookups.
    fn write_records(
        &self,
        s: &mut String,
        content: u16,
        indent: u16,
        recs: &[DbRef],
        complex: bool,
    ) {
        let mut first_elm = true;
        for (n, r) in recs.iter().enumerate() {
            // Bounded render (the debugger's glance) — the same cap `write_list` applies
            // to a vector; the round-tripping serializers pass `u16::MAX` and never hit it.
            if self.max_elements != u16::MAX && n >= usize::from(self.max_elements) {
                s.push_str(",...");
                break;
            }
            if first_elm {
                if self.pretty {
                    self.write_indent(complex, s, indent, true);
                }
                first_elm = false;
            } else {
                s.push(',');
                if self.pretty {
                    if matches!(self.stores.types[content as usize].parts, Parts::Struct(_)) {
                        self.write_indent(true, s, indent, true);
                    } else {
                        self.write_indent(complex, s, indent, false);
                    }
                }
            }
            let sub = ShowDb {
                stores: self.stores,
                store: r.store_nr,
                rec: r.rec,
                pos: r.pos,
                known_type: content,
                pretty: self.pretty,
                json: self.json,
                loft: self.loft,
                dump: self.dump,
                compact: self.compact,
                max_depth: self.max_depth,
                max_elements: self.max_elements,
            };
            // `@FR-F-Render-Ref` — a keyed element's segment is its POSITION in this list.
            with_refs(self.stores, |r| r.path.push(n.to_string()));
            sub.write(s, indent.saturating_add(1));
            with_refs(self.stores, |r| r.path.pop());
        }
        if self.pretty {
            s.push(' ');
        }
        s.push(']');
    }

    /// Render a JsonValue inline subtree as canonical RFC 8259 JSON.
    /// `self.rec` / `self.pos` point at the JsonValue's discriminant
    /// byte; the variant payload immediately follows at offsets given
    /// by `position(<variant_tp>, <field>)`.  Mirrors the dispatch
    /// in `src/native.rs::json_to_text_at` so a JsonValue field
    /// inside a struct round-trips identically whether it was
    /// rendered standalone via `json_value.to_json()` or as part of
    /// the parent struct via `parent.to_json()`.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn write_jsonvalue(&self, s: &mut String, indent: u16) {
        const JV_NULL: i32 = 1;
        const JV_BOOL: i32 = 2;
        const JV_NUMBER: i32 = 3;
        const JV_STRING: i32 = 4;
        const JV_ARRAY: i32 = 5;
        const JV_OBJECT: i32 = 6;
        // @PLN109 — integer-shaped numbers preserve their exact i64 as JInteger.
        const JV_INT: i32 = 7;
        let store = self.store();
        let discr = store.get_byte(self.rec, self.pos, 0);
        match discr {
            JV_NULL => s.push_str("null"),
            JV_INT => {
                let int_tp = self.stores.name("JInteger");
                let val_pos = u32::from(self.stores.position(int_tp, "value")) + self.pos;
                write!(s, "{}", store.get_int(self.rec, val_pos)).unwrap();
            }
            JV_BOOL => {
                let bool_tp = self.stores.name("JBool");
                let val_pos = u32::from(self.stores.position(bool_tp, "value")) + self.pos;
                let b = store.get_byte(self.rec, val_pos, 0);
                s.push_str(if b != 0 { "true" } else { "false" });
            }
            JV_NUMBER => {
                let num_tp = self.stores.name("JNumber");
                let val_pos = u32::from(self.stores.position(num_tp, "value")) + self.pos;
                let n = store.get_float(self.rec, val_pos);
                let at = u32::from(self.stores.position(num_tp, "digits")) + self.pos;
                let digits = store.get_u32_raw(self.rec, at);
                if digits != 0 && crate::json::digits_of(store.get_str(digits), n) {
                    s.push_str(store.get_str(digits));
                } else if n.is_finite() {
                    write!(s, "{n}").unwrap();
                } else {
                    s.push_str("null");
                }
            }
            JV_STRING => {
                let str_tp = self.stores.name("JString");
                let val_pos = u32::from(self.stores.position(str_tp, "value")) + self.pos;
                let s_rec = store.get_u32_raw(self.rec, val_pos);
                if s_rec == 0 {
                    s.push_str("null");
                } else {
                    let raw = store.get_str(s_rec).to_string();
                    write_json_escaped(s, &raw);
                }
            }
            JV_ARRAY => {
                let array_tp = self.stores.name("JArray");
                let items_pos = u32::from(self.stores.position(array_tp, "items")) + self.pos;
                let items_rec = store.get_i32_raw(self.rec, items_pos);
                if items_rec <= 0 {
                    s.push_str("[]");
                    return;
                }
                let length = i64::from(store.get_u32_raw(items_rec as u32, 4));
                if length <= 0 {
                    s.push_str("[]");
                    return;
                }
                let jv_tp = self.stores.name("JsonValue");
                let jv_size = u32::from(self.stores.size(jv_tp));
                s.push('[');
                for i in 0..length {
                    if i > 0 {
                        s.push(',');
                    }
                    if self.pretty {
                        s.push('\n');
                        for _ in 0..=indent {
                            s.push_str("  ");
                        }
                    }
                    let elm_offset = 8u32 + u32::try_from(i).expect("non-negative") * jv_size;
                    let sub = ShowDb {
                        stores: self.stores,
                        store: self.store,
                        rec: items_rec as u32,
                        pos: elm_offset,
                        known_type: jv_tp,
                        pretty: self.pretty,
                        json: true,
                        loft: false,
                        dump: self.dump,
                        compact: self.compact,
                        max_depth: self.max_depth,
                        max_elements: self.max_elements,
                    };
                    sub.write_jsonvalue(s, indent.saturating_add(1));
                }
                if self.pretty {
                    s.push('\n');
                    for _ in 0..indent {
                        s.push_str("  ");
                    }
                }
                s.push(']');
            }
            JV_OBJECT => {
                let obj_tp = self.stores.name("JObject");
                let fields_pos = u32::from(self.stores.position(obj_tp, "fields")) + self.pos;
                let fields_rec = store.get_i32_raw(self.rec, fields_pos);
                if fields_rec <= 0 {
                    s.push_str("{}");
                    return;
                }
                let length = i64::from(store.get_u32_raw(fields_rec as u32, 4));
                if length <= 0 {
                    s.push_str("{}");
                    return;
                }
                let jfield_tp = self.stores.name("JsonField");
                let jf_size = u32::from(self.stores.size(jfield_tp));
                let name_field_pos = u32::from(self.stores.position(jfield_tp, "name"));
                let value_field_pos = u32::from(self.stores.position(jfield_tp, "value"));
                let jv_tp = self.stores.name("JsonValue");
                s.push('{');
                for i in 0..length {
                    if i > 0 {
                        s.push(',');
                    }
                    if self.pretty {
                        s.push('\n');
                        for _ in 0..=indent {
                            s.push_str("  ");
                        }
                    }
                    let elm_offset = 8u32 + u32::try_from(i).expect("non-negative") * jf_size;
                    let name_rec =
                        store.get_u32_raw(fields_rec as u32, elm_offset + name_field_pos);
                    let raw = store.get_str(name_rec).to_string();
                    write_json_escaped(s, &raw);
                    s.push(':');
                    if self.pretty {
                        s.push(' ');
                    }
                    let sub = ShowDb {
                        stores: self.stores,
                        store: self.store,
                        rec: fields_rec as u32,
                        pos: elm_offset + value_field_pos,
                        known_type: jv_tp,
                        pretty: self.pretty,
                        json: true,
                        loft: false,
                        dump: self.dump,
                        compact: self.compact,
                        max_depth: self.max_depth,
                        max_elements: self.max_elements,
                    };
                    sub.write_jsonvalue(s, indent.saturating_add(1));
                }
                if self.pretty {
                    s.push('\n');
                    for _ in 0..indent {
                        s.push_str("  ");
                    }
                }
                s.push('}');
            }
            _ => s.push_str("null"),
        }
    }
}

/// JSON-escape a string and wrap with `"`.  Escapes `"`, `\`, and
/// control characters per RFC 8259.  Used by `ShowDb` (json: true)
/// so `T.to_json()` produces canonical JSON for any text field
/// containing quotes, backslashes, or control bytes.
/// Ensure a default-formatted float carries a decimal point or exponent, so the
/// loft serializer emits `3.0` not `3` — the latter would re-parse as an
/// integer and mismatch a `float`/`single` field.  Leaves `3.14`, `1e10`, and
/// the non-numeric `inf`/`NaN` forms untouched.
fn ensure_decimal(formatted: &str) -> String {
    let has_dot_or_exp = formatted
        .bytes()
        .any(|b| b == b'.' || b == b'e' || b == b'E');
    let has_digit = formatted.bytes().any(|b| b.is_ascii_digit());
    if has_dot_or_exp || !has_digit {
        formatted.to_string()
    } else {
        format!("{formatted}.0")
    }
}

pub(crate) fn write_json_escaped(out: &mut String, raw: &str) {
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                write!(out, "\\u{:04x}", c as u32).unwrap();
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

// ─── DumpDb: structured debug dump with references and limits ────────────────

impl Stores {
    /// Produce a structured debug dump string showing store/record references.
    /// Multi-line with indentation when `compact` is false.
    #[must_use]
    pub fn dump_data(&self, db: &DbRef, tp: u16, max_depth: u16, max_elements: u16) -> String {
        let mut s = String::new();
        ShowDb {
            stores: self,
            store: db.store_nr,
            rec: db.rec,
            pos: db.pos,
            known_type: tp,
            pretty: false,
            json: false,
            loft: false,
            dump: true,
            compact: false,
            max_depth,
            max_elements,
        }
        .write(&mut s, 0);
        s
    }

    /// Compact single-line dump for inline trace output.
    #[must_use]
    pub fn dump_compact(&self, db: &DbRef, tp: u16, max_depth: u16, max_elements: u16) -> String {
        let mut s = String::new();
        ShowDb {
            stores: self,
            store: db.store_nr,
            rec: db.rec,
            pos: db.pos,
            known_type: tp,
            pretty: false,
            json: false,
            loft: false,
            dump: true,
            compact: true,
            max_depth,
            max_elements,
        }
        .write(&mut s, 0);
        s
    }
}

impl ShowDb<'_> {
    /// A child walker carrying *this* walker's mode + limits — the one place the dump
    /// recursion constructs a sub-record (so every field/element inherits `dump`, `compact`,
    /// and the depth/element limits).
    fn dump_child(&self, rec: u32, pos: u32, known_type: u16) -> ShowDb<'_> {
        ShowDb {
            stores: self.stores,
            store: self.store,
            rec,
            pos,
            known_type,
            pretty: false,
            json: false,
            loft: false,
            dump: true,
            compact: self.compact,
            max_depth: self.max_depth,
            max_elements: self.max_elements,
        }
    }

    fn dump_sep(&self, s: &mut String, level: u16) {
        if self.compact {
            s.push(' ');
        } else {
            s.push('\n');
            for _ in 0..level {
                s.push_str("  ");
            }
        }
    }

    /// The **dump** mode (the old `DumpDb`): the structured trace form with `#store.rec`
    /// references and depth/element truncation.  `indent` doubles as the nesting depth.
    pub fn write_dump(&self, s: &mut String, indent: u16) {
        if self.rec == 0 {
            s.push_str("null");
            return;
        }
        // Guard: ensure the record is within the store's buffer before reading.
        let store = self.store();
        if u64::from(self.rec) * 8 + u64::from(self.pos) + 8 > store.byte_capacity() {
            write!(s, "<oob:rec={},pos={}>", self.rec, self.pos).unwrap();
            return;
        }
        match self.known_type {
            0 => write!(s, "{}", self.store().get_int(self.rec, self.pos)).unwrap(), // integer
            1 => write!(s, "{}l", self.store().get_long(self.rec, self.pos)).unwrap(), // long
            2 => write!(
                s,
                "{}f",
                crate::ops::shortest_f32(self.store().get_single(self.rec, self.pos))
            )
            .unwrap(), // single
            3 => s.push_str(&crate::ops::shortest_f64(
                self.store().get_float(self.rec, self.pos),
            )), // float
            // 255 = @PLN17's three-state-boolean null sentinel (@C73); inert for two-state.
            4 => s.push_str(match self.store().get_byte(self.rec, self.pos, 0) {
                0 => "false",
                255 => "null",
                _ => "true",
            }),
            5 => {
                // text
                let text_nr = self.store().get_u32_raw(self.rec, self.pos);
                if text_nr == 0 || text_nr >= self.store().capacity_words() {
                    write!(s, "<bad-text:{text_nr}>").unwrap();
                } else {
                    let text_val = self.store().get_str(text_nr);
                    write!(s, "\"{}\"", text_val.replace('"', "\\\"")).unwrap();
                }
            }
            6 => {
                // character
                let i = self.store().get_u32_raw(self.rec, self.pos);
                if let Some(ch) = char::from_u32(i) {
                    write!(s, "'{ch}'").unwrap();
                } else {
                    write!(s, "'?{i}'").unwrap();
                }
            }
            tp if (tp as usize) < self.stores.types.len() => {
                self.write_dump_typed(s, indent);
            }
            tp => write!(s, "?type({tp})").unwrap(),
        }
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn write_dump_typed(&self, s: &mut String, indent: u16) {
        match &self.stores.types[self.known_type as usize].parts.clone() {
            Parts::Enum(vals) => {
                let v = self.store().get_byte(self.rec, self.pos, 0);
                let name = if v <= 0 {
                    "null"
                } else if (v as usize - 1) < vals.len() {
                    &vals[v as usize - 1].1
                } else {
                    "?"
                };
                s.push_str(name);
                let tp_nr = if v <= 0 || (v as usize - 1) >= vals.len() {
                    u16::MAX
                } else {
                    vals[v as usize - 1].0
                };
                if tp_nr != u16::MAX
                    && let Parts::EnumValue(_, st) = &self.stores.types[tp_nr as usize].parts
                {
                    s.push(' ');
                    self.write_dump_struct(s, st, indent);
                }
            }
            Parts::Struct(st) | Parts::EnumValue(_, st) => {
                self.write_dump_struct(s, st, indent);
            }
            Parts::Vector(tp)
            | Parts::Sorted(tp, _)
            | Parts::Array(tp)
            | Parts::Ordered(tp, _)
            | Parts::Index(tp, _) => {
                self.write_dump_list(s, *tp, indent);
            }
            Parts::Hash(_, _) | Parts::Radix(_, _) | Parts::Trie(_, _) => {
                // Hash and Radix don't support sequential next() — show count only.
                let data = DbRef {
                    store_nr: self.store,
                    rec: self.rec,
                    pos: self.pos,
                };
                let len = vector::length_vector(&data, &self.stores.allocations);
                write!(s, "#{}.? [{len} items]", self.store).unwrap();
            }
            // Same one null home as the user-facing render above.
            Parts::Byte(from, _) => {
                if self.is_null_slot() {
                    s.push_str("null");
                } else {
                    write!(s, "{}", self.store().get_byte(self.rec, self.pos, *from)).unwrap();
                }
            }
            Parts::Short(from, _) => {
                if self.is_null_slot() {
                    s.push_str("null");
                } else {
                    write!(s, "{}", self.store().get_short(self.rec, self.pos, *from)).unwrap();
                }
            }
            Parts::ShortRaw(from, _) => {
                if self.is_null_slot() {
                    s.push_str("null");
                } else {
                    write!(s, "{}", self.store().get_i16_raw(self.rec, self.pos, *from)).unwrap();
                }
            }
            Parts::Int(_, nullable) => {
                let v = self.store().get_i32_raw(self.rec, self.pos);
                if *nullable && v == i32::MIN {
                    s.push_str("null");
                } else {
                    write!(s, "{v}").unwrap();
                }
            }
            // The unsigned twin: no sign extension, and the reserved code is the TOP
            // one (`u32::MAX`) rather than `i32::MIN` — read as signed, absence here
            // renders as the value -1 and a present 3000000000 as -1294967296.
            Parts::IntRaw(_, nullable) => {
                let v = self.store().get_u32_raw(self.rec, self.pos);
                if *nullable && v == u32::MAX {
                    s.push_str("null");
                } else {
                    write!(s, "{v}").unwrap();
                }
            }
            Parts::DbRef => {
                let store_nr = self.store().get_u32_raw(self.rec, self.pos);
                let rec = self.store().get_u32_raw(self.rec, self.pos + 4);
                let pos = self.store().get_u32_raw(self.rec, self.pos + 8);
                if rec == 0 || self.stores.reference_removed(store_nr as u16, rec) {
                    s.push_str("null");
                } else if is_generator_handle(store_nr as u16) {
                    s.push_str("iterator");
                } else {
                    write!(s, "DbRef({store_nr},{rec},{pos})").unwrap();
                }
            }
            // `@FR-L-OutOfLine` — an out-of-line field dumps the value it holds; a closure
            // record's child keeps its debug shape.
            Parts::ChildRec(content) => {
                let rec = self.store().get_u32_raw(self.rec, self.pos);
                if rec == 0 {
                    s.push_str("null");
                } else if self.stores.child_rec_is_value(*content) {
                    self.dump_child(rec, 8, *content).write_dump(s, indent);
                } else {
                    write!(s, "ChildRec({rec})").unwrap();
                }
            }
            Parts::Base => {
                write!(s, "?base({})", self.known_type).unwrap();
            }
        }
    }

    fn write_dump_struct(&self, s: &mut String, fields: &[Field], indent: u16) {
        // Show store:record reference
        write!(s, "#{}.{}", self.store, self.rec).unwrap();
        if self.max_depth != u16::MAX && indent >= self.max_depth {
            s.push_str(" {...}");
            return;
        }
        s.push_str(" {");
        let mut first = true;
        for fld in fields {
            // @C143 — a null field is shown as `null`, as the ordinary rendering shows it.
            if fld.name == "enum" || fld.name.starts_with('#') {
                continue;
            }
            if !first {
                s.push(',');
            }
            first = false;
            self.dump_sep(s, indent.saturating_add(1));
            s.push_str(&fld.name);
            s.push_str(": ");
            self.dump_child(self.rec, self.pos + u32::from(fld.position), fld.content)
                .write_dump(s, indent.saturating_add(1));
        }
        self.dump_sep(s, indent);
        s.push('}');
    }

    fn write_dump_list(&self, s: &mut String, content: u16, indent: u16) {
        let data = DbRef {
            store_nr: self.store,
            rec: self.rec,
            pos: self.pos,
        };
        // Show the vector record reference
        let vec_rec = if data.rec > 0 {
            self.store().get_u32_raw(data.rec, data.pos)
        } else {
            0
        };
        write!(s, "#{}.{}", self.store, vec_rec).unwrap();
        if self.max_depth != u16::MAX && indent >= self.max_depth {
            let len = vector::length_vector(&data, &self.stores.allocations);
            write!(s, " [{len} items...]").unwrap();
            return;
        }
        s.push_str(" [");
        let mut pos = i32::MAX;
        let mut count: u16 = 0;
        loop {
            if data.rec == 0 {
                break;
            }
            let rec = self.next_element(&data, &mut pos);
            if rec.rec == 0 {
                break;
            }
            if count >= self.max_elements {
                self.dump_sep(s, indent.saturating_add(1));
                let remaining =
                    vector::length_vector(&data, &self.stores.allocations) as u16 - count;
                write!(s, "...{remaining} more").unwrap();
                break;
            }
            if count > 0 {
                s.push(',');
            }
            self.dump_sep(s, indent.saturating_add(1));
            self.dump_child(rec.rec, rec.pos, content)
                .write_dump(s, indent.saturating_add(1));
            count += 1;
        }
        self.dump_sep(s, indent);
        s.push(']');
    }
}

/// Is a stored `DbRef` with this store number a generator handle (loft#1585)?  The two
/// backends number the coroutine table differently — the interpreter's handle carries the null
/// store number with a slot in `rec`, a native one its own reserved number — so a field or an
/// element holding one renders as its kind rather than as either backend's numbers.
pub(crate) fn is_generator_handle(store_nr: u16) -> bool {
    store_nr == super::COROUTINE_STORE || store_nr == super::NATIVE_COROUTINE_STORE
}

/// A record-per-element collection's record numbers as references to their payloads, which
/// start at byte 8 of each record.
fn record_refs(coll: &DbRef, recs: Vec<u32>) -> Vec<DbRef> {
    recs.into_iter()
        .map(|rec| DbRef {
            store_nr: coll.store_nr,
            rec,
            pos: 8,
        })
        .collect()
}

#[cfg(test)]
mod json_escape_tests {
    //! Unit-level coverage for `write_json_escaped` — backs the JSON
    //! string-emitting paths in `Stores::show_json` (P54 Q3 second
    //! half: `T.to_json()`).  Higher-level coverage exercising the
    //! loft method-call surface lives in
    //! `tests/issues/json_writing.rs::q3b_struct_to_json_*`.
    use super::write_json_escaped;

    fn esc(s: &str) -> String {
        let mut out = String::new();
        write_json_escaped(&mut out, s);
        out
    }

    #[test]
    fn empty_string_renders_as_quoted_empty() {
        assert_eq!(esc(""), r#""""#);
    }

    #[test]
    fn ascii_passes_through_unchanged() {
        assert_eq!(esc("hello world"), r#""hello world""#);
    }

    #[test]
    fn double_quote_is_backslash_escaped() {
        assert_eq!(esc(r#"a"b"#), r#""a\"b""#);
    }

    #[test]
    fn backslash_is_doubled() {
        assert_eq!(esc(r"a\b"), r#""a\\b""#);
    }

    #[test]
    fn newline_uses_short_form() {
        assert_eq!(esc("a\nb"), r#""a\nb""#);
    }

    #[test]
    fn tab_uses_short_form() {
        assert_eq!(esc("a\tb"), r#""a\tb""#);
    }

    #[test]
    fn carriage_return_uses_short_form() {
        assert_eq!(esc("a\rb"), r#""a\rb""#);
    }

    #[test]
    fn backspace_uses_short_form() {
        assert_eq!(esc("a\x08b"), r#""a\bb""#);
    }

    #[test]
    fn form_feed_uses_short_form() {
        assert_eq!(esc("a\x0cb"), r#""a\fb""#);
    }

    #[test]
    fn other_low_control_chars_use_unicode_escape() {
        // 0x01 hits the catch-all `(c as u32) < 0x20` arm —
        // emits canonical `\uXXXX`, not a literal control byte.
        assert_eq!(esc("a\x01b"), "\"a\\u0001b\"");
        // 0x1f is the highest control char that takes the unicode form.
        assert_eq!(esc("\x1f"), "\"\\u001f\"");
    }

    #[test]
    fn space_passes_through_as_first_non_control_char() {
        // 0x20 is space — boundary case for the `< 0x20` test.
        assert_eq!(esc(" "), r#"" ""#);
    }

    #[test]
    fn utf8_multibyte_passes_through_unchanged() {
        // RFC 8259 allows literal UTF-8 bytes; we don't `\u`-escape
        // them.  The Rust crab emoji and accented chars round-trip
        // as their literal UTF-8 bytes.
        assert_eq!(esc("🦀"), r#""🦀""#);
        assert_eq!(esc("café"), r#""café""#);
    }

    #[test]
    fn quotes_inside_unicode_string_still_escape() {
        // Mixed ASCII + UTF-8 + quote — proves the per-char dispatch
        // doesn't fall back to "everything passes through" for
        // non-ASCII strings.
        assert_eq!(esc(r#"x"é"y"#), r#""x\"é\"y""#);
    }
}
