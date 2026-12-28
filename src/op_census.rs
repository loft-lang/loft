// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I67 — Opcode implementations

//! `LOFT_OP_CENSUS=<file>` — what the interpreter EXECUTES, per routine, and the bytes it moves.
//!
//! The question it answers is the one a timing cannot: of the time `--interpret` spends where
//! `--native` is fast, how much is work and how much is the interpreter shuffling values — onto
//! the stack and back, record by record, buffer by buffer.  Every operator is counted exactly
//! (no sampling), keyed by
//!
//! - the SEGMENT: the line of the entry function (`main`) the op ran under — the line of the
//!   call that reached it, or its own line when it ran in `main` itself.  A bench times each
//!   routine between two lines of `main`, so a segment is a routine with no bench-specific code;
//! - the FUNCTION the op belongs to, so a routine's cost splits by the bodies it ran — the unit
//!   the rewrite census counts a native rewrite in (`LOFT_REWRITE_CENSUS_FN`);
//! - the OPERATOR.
//!
//! Beside the count, the bytes the op moved through the store's three block routes:
//! `copy` (`copy_block`: a value copied into place), `relocate` (a record that outgrew its
//! claim moved to a new one) and `text` (text bytes written into a store).  Those counters
//! sit in store code the native runtime shares, so they are compiled in only with the
//! `op-census` feature; without it the bytes read as not counted.
//!
//! The per-op hook rides the debugger branch the sampler already uses (`State::debug_check`),
//! so an unarmed interpreter pays nothing for it.
//!
//! `LOFT_OP_NGRAMS=<file>` (with `LOFT_OP_CENSUS`) also counts the runs of two to four
//! operators that execute one after the other in one function — the candidates for a
//! superinstruction.  A run is dynamic, so one that continues past a jump is not adjacent
//! in the bytecode; the file therefore keeps only runs whose control operators (a goto, a
//! call, a return, an iteration step) come last, which are exactly the adjacent ones.
//!
//! Output, written when the run ends: a `# bytes: counted|not counted` line, then
//! `line<TAB>function<TAB>operator<TAB>count<TAB>copy<TAB>relocate<TAB>text`.  The tallies are
//! the interpreter's own (`State::op_census`, `@FR-C-Own`) and only the one that runs `main`
//! writes them: a `par` worker's ops are not in the file.  The bytes are its stores' (the
//! context's `store_census::Tap`).  Read by `scripts/interp_gap.py`.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// The block routes a byte can move through.
#[derive(Clone, Copy)]
pub enum Moved {
    Copy = 0,
    Relocate = 1,
    Text = 2,
}

static ARMED: AtomicBool = AtomicBool::new(false);

/// Operators are `u8` plus an extension page: 255 + 256 opcodes at most.
const OPS: usize = 512;

/// One interpreter's census: its rows, keyed by (segment line, function), and the op running.
#[derive(Default)]
pub struct Census {
    index: HashMap<(u32, u32), usize>,
    rows: Vec<Row>,
    cur_key: Option<(u32, u32)>,
    cur: usize,
    /// The op that ran last — `(row, operator)` — and the byte counters when it started:
    /// its bytes are known only when the next op begins.
    last: Option<(usize, usize)>,
    moved_at_last: [u64; 3],
    /// The call from the entry function the current callee chain hangs under, and its line.
    site: Option<(u32, u32)>,
    /// `LOFT_OP_NGRAMS`: the last three operators of the current function, newest last,
    /// and how many of them are valid; the run restarts when the function changes.
    window: [u16; 3],
    window_len: usize,
    window_fn: u32,
    /// Packed n-gram (`n` in the top bits, then up to four 10-bit opcodes) → count.
    ngrams: HashMap<u64, u64>,
}

fn ngram_target() -> Option<&'static str> {
    static PATH: OnceLock<Option<String>> = OnceLock::new();
    PATH.get_or_init(|| crate::platform::env_output("LOFT_OP_NGRAMS"))
        .as_deref()
}

fn pack(ops: &[u16]) -> u64 {
    ops.iter().fold(ops.len() as u64, |key, &op| {
        (key << 10) | u64::from(op & 0x3ff)
    })
}

fn unpack(mut key: u64) -> Vec<u16> {
    let mut ops = Vec::new();
    while key >= 1 << 10 {
        ops.push((key & 0x3ff) as u16);
        key >>= 10;
    }
    ops.reverse();
    ops
}

struct Row {
    line: u32,
    d_nr: u32,
    count: Vec<u64>,
    bytes: Vec<[u64; 3]>,
}

impl Census {
    /// Credit the bytes moved since the last op began to that op.
    fn settle(&mut self, moved: [u64; 3]) {
        if let Some((row, op)) = self.last.take() {
            for (k, b) in self.rows[row].bytes[op].iter_mut().enumerate() {
                *b += moved[k] - self.moved_at_last[k];
            }
        }
        self.moved_at_last = moved;
    }
}

fn target() -> Option<&'static str> {
    static PATH: OnceLock<Option<String>> = OnceLock::new();
    PATH.get_or_init(|| {
        let p = crate::platform::env_output("LOFT_OP_CENSUS");
        if p.is_some() {
            ARMED.store(true, Ordering::Relaxed);
        }
        p
    })
    .as_deref()
}

/// Was `LOFT_OP_CENSUS` or `LOFT_OP_NGRAMS` set?  Read when the run is armed; it also sets
/// [`armed`].
#[must_use]
pub fn enabled() -> bool {
    let census = target().is_some();
    let ngrams = ngram_target().is_some();
    if ngrams {
        ARMED.store(true, Ordering::Relaxed);
    }
    census || ngrams
}

/// Is the census counting?  One relaxed load: the per-op hook sits on the debugger's
/// branch, so it is only asked when a `Debugger` exists at all.
#[inline]
#[must_use]
pub fn armed() -> bool {
    ARMED.load(Ordering::Relaxed)
}

/// `bytes` moved through `route` by the op now running, in a store of the context `tap`
/// belongs to.  Its call sites are compiled only with the `op-census` feature: the block routes
/// are shared with the native runtime, and a shipped runtime carries no census.  Without the
/// feature the census still counts every op, and says the bytes were not counted.
#[cfg(feature = "op-census")]
#[inline]
pub fn moved(tap: Option<&crate::store_census::Tap>, route: Moved, bytes: usize) {
    use crate::store_census::{Work, note};
    match route {
        // Classified by destination at the copy site (`store_census::Tap::copied_into`).
        Moved::Copy => {}
        Moved::Text => note(Work::TextBytes, bytes as u64),
        Moved::Relocate => {
            note(Work::Relocate, 1);
            note(Work::RelocateBytes, bytes as u64);
        }
    }
    if ARMED.load(Ordering::Relaxed)
        && let Some(tap) = tap
    {
        tap.count_moved(route, bytes as u64);
    }
}

/// The bytes the stores of `db`'s context moved so far, per route; nothing without the
/// `op-census` feature.
#[must_use]
pub fn moved_so_far(db: &crate::database::Stores) -> [u64; 3] {
    #[cfg(feature = "op-census")]
    {
        db.tap.moved()
    }
    #[cfg(not(feature = "op-census"))]
    {
        let _ = db;
        [0; 3]
    }
}

/// The line of the entry function's call at `call_pos`, if it is the call the last op ran
/// under: a call is resolved once ([`set_site_line`]), not once per op of the callee chain
/// under it.
#[must_use]
pub fn site_line(c: &Census, call_pos: u32) -> Option<u32> {
    c.site.filter(|s| s.0 == call_pos).map(|s| s.1)
}

/// The entry function's call at `call_pos` is on `line`.
pub fn set_site_line(c: &mut Census, call_pos: u32, line: u32) {
    c.site = Some((call_pos, line));
}

/// Operator `opcode` of `function` (a definition number) is about to run under entry-function
/// `line`: count it, and settle the bytes the previous op moved (`moved`, the context's
/// totals so far).  Keyed before the op runs, because a call or a return changes both.
pub fn step(c: &mut Census, moved: [u64; 3], line: u32, function: u32, opcode: u16) {
    c.settle(moved);
    if c.cur_key != Some((line, function)) {
        let next = c.rows.len();
        let at = *c.index.entry((line, function)).or_insert(next);
        if at == next {
            c.rows.push(Row {
                line,
                d_nr: function,
                count: vec![0; OPS],
                bytes: vec![[0; 3]; OPS],
            });
        }
        c.cur_key = Some((line, function));
        c.cur = at;
    }
    let op = usize::from(opcode).min(OPS - 1);
    let cur = c.cur;
    c.rows[cur].count[op] += 1;
    c.last = Some((cur, op));
    if ngram_target().is_some() {
        if c.window_fn != function {
            c.window_fn = function;
            c.window_len = 0;
        }
        let mut seq = [0u16; 4];
        let have = c.window_len;
        seq[..have].copy_from_slice(&c.window[3 - have..]);
        seq[have] = opcode;
        for n in 2..=have + 1 {
            *c.ngrams.entry(pack(&seq[have + 1 - n..=have])).or_insert(0) += 1;
        }
        c.window.rotate_left(1);
        c.window[2] = opcode;
        c.window_len = (have + 1).min(3);
    }
}

/// Is `name` an operator after which the next one executed need not be the next in the
/// bytecode?
fn is_control(name: &str) -> bool {
    [
        "OpGoto",
        "OpCall",
        "OpStaticCall",
        "OpReturn",
        "OpIterate",
        "OpStep",
        "OpCoroutine",
        "OpParallel",
    ]
    .iter()
    .any(|p| name.starts_with(p))
}

fn write_ngrams(c: &Census, names: &Names) {
    let Some(path) = ngram_target() else { return };
    let name = |op: u16| (names.operator)(op).unwrap_or_else(|| format!("op#{op}"));
    let mut rows: Vec<(u64, String)> = c
        .ngrams
        .iter()
        .filter_map(|(&key, &n)| {
            let ops = unpack(key);
            let names: Vec<String> = ops.iter().map(|&o| name(o)).collect();
            // A control op anywhere but last means the run crossed a jump.
            if names[..names.len() - 1].iter().any(|n| is_control(n)) {
                return None;
            }
            Some((n, format!("{}\t{}", names.len(), names.join(" "))))
        })
        .collect();
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut out = String::from("# count<TAB>n<TAB>operators\n");
    for (n, row) in rows {
        let _ = writeln!(out, "{n}\t{row}");
    }
    crate::platform::write_env_output(path, &out, "the op n-grams");
}

/// How the census names what it counted: an operator by its opcode, a function by its
/// definition number — answered by the program the census ran (`main` passes its `Data`).
pub struct Names<'a> {
    /// The operator an opcode stands for, if the program has one there.
    pub operator: &'a dyn Fn(u16) -> Option<String>,
    /// The name of definition `d_nr`.
    pub function: &'a dyn Fn(u32) -> String,
}

/// Write census `c` to `LOFT_OP_CENSUS`, one line per (segment, function, operator); `moved`
/// is the context's byte totals at the end of the run.
pub fn write(c: &mut Census, moved: [u64; 3], names: &Names) {
    if let Some(path) = target() {
        let mut out = String::from(if cfg!(feature = "op-census") {
            "# bytes: counted\n"
        } else {
            "# bytes: not counted (build with --features op-census)\n"
        });
        c.settle(moved);
        for row in &c.rows {
            let function = if row.d_nr == u32::MAX {
                "?".to_string()
            } else {
                (names.function)(row.d_nr)
            };
            for (op, &n) in row.count.iter().enumerate() {
                if n == 0 {
                    continue;
                }
                let name = u16::try_from(op)
                    .ok()
                    .and_then(|o| (names.operator)(o))
                    .unwrap_or_else(|| format!("op#{op}"));
                let [copy, relocate, text] = row.bytes[op];
                let _ = writeln!(
                    out,
                    "{}\t{function}\t{name}\t{n}\t{copy}\t{relocate}\t{text}",
                    row.line
                );
            }
        }
        crate::platform::write_env_output(path, &out, "the op census");
    }
    write_ngrams(c, names);
}
