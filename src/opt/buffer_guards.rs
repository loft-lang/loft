// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps): a guard whose answer the compiler knows
//! The call-buffer guard over a buffer that is null on every run (@PLN239 P1 S5).
//!
//! A call that may build its answer in the caller's hidden buffer `buf` is bound
//! `res = f(…, buf)`, and the scope pass guards the release on each run:
//! `OpFreeRefIfDistinct(buf, res)` frees the buffer unless it is the answer, and
//! `OpFreeRefIfDistinct(res, buf)` frees the answer unless it is the buffer (`@FR-O-Buffer`,
//! `RUNTIME_LIFETIME.md` M3).  The buffer is handed BY VALUE: a callee that mints, mints into
//! its own parameter, and the caller's variable keeps what the caller put there.  So a buffer
//! the caller never puts a store in is null at every guard, and both tests have one answer —
//! the first frees null, which is nothing (`@FR-H-FreeNull`), the second is the plain free of
//! the answer.
//!
//! "Never puts a store in" is read as a whitelist, so a writer this pass does not know about
//! — a mint, a raw slot write, an `&` pass, a placement, a capture, a call through a function
//! value whose buffer the C writer parks (`@FR-R-FnRefBuffer`), a lazy buffer — keeps the
//! guard: the buffer is mentioned only by its null inits, the buffer argument of ONE named
//! call, its guards and its own free.  An answer local the interpreter never frees by name
//! (`skip_free`) keeps its guard too: a plain `OpFreeRef` of it is dropped (`generate_call`).
//!
//! Two more guards have one answer the IR states (@PLN239 P4 S1, the XS step):
//!
//! - **The answer IS the buffer.**  `v = {…; buf}` (a construction into a reuse buffer, minted
//!   only while null) followed in the same statement list by `OpFreeRefIfDistinct(v, buf)`,
//!   with neither slot written in between: `v` names `buf`'s store at the guard, which never
//!   frees, and goes.
//! - **The answer is minted, the witness never holds it.**  `OpFreeRefIfDistinct(v, w)` where
//!   every write of `v`'s slot is a null or a mint (`OpDatabase(v, …)`) and every write of `w`'s
//!   is a mint, `w` a by-value parameter or a local of the same kind: two slots that only ever
//!   receive stores minted into them never name the same live store, so the guard always frees
//!   and is the plain free of `v`.
//!
//! "A write of the slot" counts every spelling, not only `Set` ([`writes_slot`]).
//!
//! And one the callee's summary states (@PLN239 P4 S1, the reuse summary):
//!
//! - **The answer is the live buffer.**  `b` made live in a statement list (`if OpRefIsNull(b)
//!   { OpDatabase(b, …) } else OpClear(b, …)`, the pooled buffer, or a plain mint), then
//!   `v = f(…, b)` where `f` answers its buffer on every exit ([`answers_live_buffer`]), then
//!   `OpFreeRefIfDistinct(v, b)` or `(b, v)`, with neither slot written between: `v` names
//!   `b`'s store at the guard, which never frees, and goes.
//! - **Read through the enclosing lists (@PLN239 P4 S3).**  A call whose answer is only read
//!   sits inside a statement — an assert's condition, a format string, an inline container —
//!   and its pooled buffer is made live in an enclosing list.  The same rule, with `b`'s state
//!   at the call read back through every enclosing list ([`state_at`]: a loop on the way that
//!   writes `b` anywhere makes it unknown), the mint-if-absent `else null` form read as live,
//!   and the call anywhere in the statement that runs it on every run ([`binding_call`]).
//!
//! `LOFT_BUFFER_GUARDS=report` lists each decided guard without changing it; `LOFT_NO_BUFFER_GUARDS=1`
//! keeps every guard, `LOFT_NO_LIVE_BUFFER_GUARDS=1` the live-buffer ones, `LOFT_NO_BUFFER_AT_CALL=1`
//! the ones only S3 reads; `LOFT_BUFFER_GUARDS=trace`
//! lists the live-buffer guards as it removes them, `LOFT_LIVE_BUFFER_MISSES=1` the ones it keeps
//! and why.

use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::use_analysis::{slots_written_here, writes_slot_here};

/// The slots a piece of code may write, gathered in one walk ([`slots_written_here`]): what
/// [`writes_slot`] answers for every slot at once, for a body asked about many slots.
struct Writes {
    /// A call through a function value: every slot.
    all: bool,
    slots: HashSet<u16>,
}

impl Writes {
    fn of(code: &Value, data: &Data, fresh: bool) -> Writes {
        let mut w = Writes {
            all: false,
            slots: HashSet::default(),
        };
        code.any_node(&mut |n| {
            slots_written_here(n, data, fresh, &mut |x| match x {
                Some(x) => {
                    w.slots.insert(x);
                }
                None => w.all = true,
            });
            false
        });
        w
    }

    /// [`Writes::of`] the statements of a list together.
    fn of_list(ops: &[Value], data: &Data, fresh: bool) -> Writes {
        let mut w = Writes {
            all: false,
            slots: HashSet::default(),
        };
        for op in ops {
            let one = Writes::of(op, data, fresh);
            w.all |= one.all;
            w.slots.extend(one.slots);
        }
        w
    }

    /// [`writes_slot`]`(code, v, …)` for the code this was gathered from.
    fn has(&self, v: u16) -> bool {
        self.all || self.slots.contains(&v)
    }
}

/// May evaluating `code` write variable `v`'s SLOT — not a field or element through it?  A
/// `Set` (unless `fresh`: then only one of a non-null value); an operator taking the slot as its
/// destination (an init, a clear, an append, `OpPutRef`, the `&` of it, `OpCreateStack`, and —
/// unless `fresh` — a mint or a free); a call through a function value; a call handing `v` to a
/// `&` parameter; an iterator, tuple or function-value use of it.  `fresh` asks whether the slot
/// ever receives a store that was not minted into it: a null, a mint (`OpDatabase(v, …)`) and a
/// release leave it holding nothing or its own mint.
fn writes_slot(code: &Value, v: u16, data: &Data, fresh: bool) -> bool {
    code.any_node(&mut |n| writes_slot_here(n, v, data, fresh))
}

/// The value an expression answers: through spans and the tails of blocks.
fn tail(v: &Value) -> &Value {
    match v.unspan() {
        Value::Block(bl) => bl.operators.last().map_or(&Value::Null, tail),
        other => other,
    }
}

/// The answer-is-the-buffer guards: in every statement list, `Set(v, {…; buf})` followed by
/// `OpFreeRefIfDistinct(v, buf)` with no write of either slot between.  Each such guard is
/// replaced by `null` (or, in report mode, listed); answers how many.
fn drop_never_free(code: &mut Value, guarded: u32, data: &Data, report: Option<&str>) -> usize {
    let mut total = 0;
    code.map_nodes(&mut |n| {
        let (Value::Block(bl) | Value::Loop(bl)) = n else {
            return;
        };
        let ops = &mut bl.operators;
        let mut gone: Vec<usize> = Vec::new();
        for i in 0..ops.len() {
            let Value::Set(x, val) = ops[i].unspan() else {
                continue;
            };
            let Value::Var(b) = tail(val) else {
                continue;
            };
            let (x, b) = (*x, *b);
            if x == b {
                continue;
            }
            for (j, op) in ops.iter().enumerate().skip(i + 1) {
                if is_guard(op, guarded, x, b) {
                    if let Some(f) = report {
                        eprintln!("buffer-guard\t{f}\tvar {x}\tvar {b}\tnever frees");
                    } else {
                        gone.push(j);
                    }
                    total += 1;
                    break;
                }
                if writes_slot(op, x, data, false) || writes_slot(op, b, data, false) {
                    break;
                }
            }
        }
        remove_statements(ops, &gone);
    });
    total
}

/// @PLN239 P4 S1, the reuse summary — does every exit of `d` answer the store its caller handed
/// it as its hidden buffer, whenever that store is live at the call?  So a call `v = d(…, b)`
/// over a live `b` binds `v` to `b`'s store.
///
/// The buffer's slot is never rebound, freed, or handed to a `&` parameter or a function
/// value, and is minted into only in the null-guarded form (`buffer_mint_if_absent`), which
/// over a live store does nothing — so the store at every exit is the store handed in.  An
/// exit answers the buffer as the buffer variable, a local every assignment of which answers
/// it, the field view `OpGetField(buf, 0, …)`, a block or both arms of an `if` that do, or a
/// chain call handed the buffer (as its last argument only) to a callee this summary holds
/// for.  Anything else answers `false`, and so does a cycle of chain calls: a `false` keeps
/// the guard, which frees exactly as before.
pub(crate) fn answers_live_buffer(data: &Data, d: u32, active: &mut Vec<u32>) -> bool {
    live_buffer_verdict(data, d, active, false).is_ok()
}

/// [`answers_live_buffer`], where an exit may also answer null.
pub(crate) fn answers_live_buffer_or_null(data: &Data, d: u32) -> bool {
    live_buffer_verdict(data, d, &mut Vec::new(), true).is_ok()
}

/// [`live_buffer_verdict`] of a function placed from its header, which answers from it
/// (`headers::Header::buffers`); any other function with no body answers no.
fn placed_verdict(data: &Data, d: u32, nullable: bool) -> Result<(), &'static str> {
    let bit = if nullable {
        crate::headers::BUFFER_LIVE_OR_NULL
    } else {
        crate::headers::BUFFER_LIVE
    };
    match data.buffers_elsewhere.get(&d) {
        Some(bits) if bits & bit != 0 => Ok(()),
        _ => Err("no body"),
    }
}

/// [`answers_live_buffer`] with the reason it answers no: `cycle`, `no body`, `no buffer`,
/// `written`, `freed`, `unguarded mint`, `no exit`, `rebound` or `an exit answers another
/// store`.
pub(crate) fn live_buffer_reason(data: &Data, d: u32) -> Result<(), &'static str> {
    live_buffer_verdict(data, d, &mut Vec::new(), false)
}

/// The frees of `buf` under `if OpDistinctStore(buf, w)`, `w = OpRefAlias(buf)` bound once:
/// the rebound-parameter release, which runs only once the buffer names another store — over
/// a live buffer [`live_buffer_verdict`] rules that out, so these frees never run there.
fn witnessed_frees(
    code: &Value,
    buf: u16,
    assigns: &std::collections::HashMap<u16, Vec<&Value>>,
    data: &Data,
) -> usize {
    let is_buf = |a: &Value| matches!(a.unspan(), Value::Var(x) if *x == buf);
    let Some(witness) = assigns.iter().find_map(|(w, vals)| {
        matches!(vals.as_slice(), [val] if matches!(val.unspan(), Value::Call(f, a)
            if data.def(*f).name() == "OpRefAlias" && matches!(a.as_slice(), [x] if is_buf(x))))
        .then_some(*w)
    }) else {
        return 0;
    };
    let mut frees = 0usize;
    code.any_node(&mut |n| {
        if let Value::If(c, then, _) = n
            && matches!(c.unspan(), Value::Call(f, a) if data.def(*f).name() == "OpDistinctStore"
                && matches!(a.as_slice(), [x, y] if is_buf(x)
                    && matches!(y.unspan(), Value::Var(y) if *y == witness)))
        {
            then.any_node(&mut |m| {
                if matches!(m, Value::Call(f, a) if data.def(*f).name().starts_with("OpFree")
                    && a.first().is_some_and(is_buf))
                {
                    frees += 1;
                }
                false
            });
        }
        false
    });
    frees
}

/// [`answers_live_buffer`], with the reason for a `false` (the report mode's census).
///
/// `nullable` also admits an exit that answers null: the summary is then "answers its live
/// buffer or null", which decides the guard `OpFreeRefIfDistinct(v, b)` — `v` names `b`'s store
/// and the guard declines, or `v` is null and its free is nothing (`@FR-H-FreeNull`) — but not
/// `OpFreeRefIfDistinct(b, v)`, which over a null `v` frees the buffer.
fn live_buffer_verdict(
    data: &Data,
    d: u32,
    active: &mut Vec<u32>,
    nullable: bool,
) -> Result<(), &'static str> {
    if active.contains(&d) {
        return Err("cycle");
    }
    let def = data.def(d);
    if def.def_type != DefType::Function {
        return Err("no body");
    }
    if matches!(def.code(), Value::Null) {
        return placed_verdict(data, d, nullable);
    }
    let vars = def.variables();
    let Some(buf) = def
        .hidden_return_buffer_attr()
        .and_then(|i| def.attributes().get(i))
        .map(|a| vars.var(a.var_name()))
        .filter(|&v| v != u16::MAX)
    else {
        return Err("no buffer");
    };
    let code = def.code();
    let mint = data.def_nr("OpDatabase");
    let is_buf = |a: &Value| matches!(a.unspan(), Value::Var(x) if *x == buf);
    // Every write of the slot: none but the null-guarded mint.
    let mut guarded_mints = 0usize;
    code.any_node(&mut |n| {
        if buffer_mint_if_absent(n, buf, mint) {
            guarded_mints += 1;
        }
        false
    });
    let mut assigns: std::collections::HashMap<u16, Vec<&Value>> = std::collections::HashMap::new();
    let mut exits: Vec<&Value> = Vec::new();
    code.any_node(&mut |n| {
        match n {
            Value::Set(v, val) => assigns.entry(*v).or_default().push(val),
            Value::Return(e) => exits.push(e),
            _ => {}
        }
        false
    });
    let witnessed_frees = witnessed_frees(code, buf, &assigns, data);
    let mut mints = 0usize;
    let mut frees = 0usize;
    let mut rebinds: Vec<&Value> = Vec::new();
    let written = code.any_node(&mut |n| match n {
        Value::Set(x, val) if *x == buf => {
            rebinds.push(val);
            false
        }
        Value::Call(f, a)
            if a.first().is_some_and(is_buf) && data.def(*f).name().starts_with("OpFree") =>
        {
            frees += 1;
            false
        }
        Value::Call(f, a) if *f == mint && a.first().is_some_and(is_buf) => {
            mints += 1;
            false
        }
        _ => writes_slot_here(n, buf, data, true),
    });
    if written {
        return Err("written");
    }
    if frees != witnessed_frees {
        return Err("freed");
    }
    if mints != guarded_mints && !remint_keeps_store(code, buf, data, def.variables()) {
        return Err("unguarded mint");
    }
    let Value::Block(body) = code.unspan() else {
        return Err("no body");
    };
    if let Some(last) = body.operators.last()
        && !matches!(last.unspan(), Value::Return(_))
    {
        exits.push(last);
    }
    if exits.is_empty() {
        return Err("no exit");
    }
    active.push(d);
    let mut seen = Vec::new();
    // A rebind of the buffer to a value that answers it (`cv = lit(t)` over `cv`'s own
    // buffer) leaves the slot naming the same store.
    let kept = rebinds
        .iter()
        .all(|val| exit_answers(data, buf, &assigns, &mut seen, active, val, false));
    let all = kept
        && exits
            .iter()
            .all(|e| exit_answers(data, buf, &assigns, &mut seen, active, e, nullable));
    active.pop();
    if !kept {
        return Err("rebound");
    }
    if all {
        Ok(())
    } else {
        Err("an exit answers another store")
    }
}

/// Does a mint into `buf` without the null guard keep the store a live `buf` names?  A mint
/// over a live store makes it again in place on both backends (`alloc_record_at`,
/// `loft_database`), so the callee still answers its caller's store — unless a live generator
/// frame holds that store, which then mints into a fresh one (`@FR-G-Arg-Rebind`).  A frame
/// holds the stores of the arguments it is handed, so this asks that neither `buf` nor any heap
/// local assigned from it (the closure: the entry witness, the answer local) is handed to a
/// call — but `buf` itself as a chain call's buffer, its last argument, which [`exit_answers`]
/// judges — to a function value, or to an iterator.
/// `LOFT_NO_REMINT_BUFFER_GUARDS=1` refuses every unguarded mint, as before.
fn remint_keeps_store(
    code: &Value,
    buf: u16,
    data: &Data,
    vars: &crate::variables::Function,
) -> bool {
    if crate::env_once!(std::env::var_os("LOFT_NO_REMINT_BUFFER_GUARDS").is_some()) {
        return false;
    }
    let mut names = vec![buf];
    loop {
        let mut grew = false;
        code.any_node(&mut |n| {
            if let Value::Set(y, val) = n
                && !names.contains(y)
                && vars.tp(*y).base().heap_def_nr().is_some()
                && names.iter().any(|&x| val.reads_var(x))
            {
                names.push(*y);
                grew = true;
            }
            false
        });
        if !grew {
            break;
        }
    }
    let reads = |a: &Value| names.iter().any(|&x| a.reads_var(x));
    let is_buf = |a: &Value| matches!(a.unspan(), Value::Var(x) if *x == buf);
    !code.any_node(&mut |n| match n {
        Value::Call(f, args) if !data.def(*f).name().starts_with("Op") => args
            .iter()
            .enumerate()
            .any(|(i, a)| reads(a) && !(i + 1 == args.len() && is_buf(a))),
        Value::CallRef(_, args) => args.iter().any(&reads),
        Value::Iter(..) | Value::FnRef(..) | Value::TuplePut(..) => reads(n),
        _ => false,
    })
}

/// Is `v` a null reference, in either spelling (`null`, `OpNullRefSentinel()`)?
fn is_null(v: &Value, data: &Data) -> bool {
    match v.unspan() {
        Value::Null => true,
        Value::Call(f, args) => args.is_empty() && data.def(*f).name() == "OpNullRefSentinel",
        _ => false,
    }
}

/// The exit walk of [`answers_live_buffer`].
fn exit_answers(
    data: &Data,
    buf: u16,
    assigns: &std::collections::HashMap<u16, Vec<&Value>>,
    seen: &mut Vec<u16>,
    active: &mut Vec<u32>,
    v: &Value,
    nullable: bool,
) -> bool {
    match v.unspan() {
        Value::Var(x) if *x == buf => true,
        _ if is_null(v, data) => nullable,
        Value::Var(x) => {
            if seen.contains(x) {
                return false;
            }
            let Some(vals) = assigns.get(x) else {
                return false;
            };
            seen.push(*x);
            // A local's `null` is its init, which a later mint into the slot (`OpDatabase(x, …)`,
            // not a `Set`) may follow: the null an exit may answer is the exit's own value, never
            // a local's init.
            let all = vals.iter().all(|val| {
                !is_null(val, data) && exit_answers(data, buf, assigns, seen, active, val, nullable)
            });
            seen.pop();
            all
        }
        Value::Return(e) => exit_answers(data, buf, assigns, seen, active, e, nullable),
        Value::Block(b) => b
            .operators
            .last()
            .is_some_and(|last| exit_answers(data, buf, assigns, seen, active, last, nullable)),
        Value::Insert(ls) => ls
            .last()
            .is_some_and(|last| exit_answers(data, buf, assigns, seen, active, last, nullable)),
        Value::If(_, then, other) => {
            exit_answers(data, buf, assigns, seen, active, then, nullable)
                && exit_answers(data, buf, assigns, seen, active, other, nullable)
        }
        Value::Call(f, args) => {
            let def = data.def(*f);
            if def.name() == "OpGetField" {
                matches!(args.get(1).map(Value::unspan), Some(Value::Int(0)))
                    && args.first().is_some_and(|a| {
                        exit_answers(data, buf, assigns, seen, active, a, nullable)
                    })
            } else if def.name().starts_with("n_") {
                let Some((last, rest)) = args.split_last() else {
                    return false;
                };
                matches!(last.unspan(), Value::Var(x) if *x == buf)
                    && !rest.iter().any(|a| a.reads_var(buf))
                    && live_buffer_verdict(data, *f, active, nullable).is_ok()
            } else {
                false
            }
        }
        _ => false,
    }
}

/// Is `n` the null-guarded mint into `buf` — `if if OpRefIsNull(buf) false else
/// OpConvBoolFromRef(buf) null else OpDatabase(buf, …)` — which over a live store does nothing?
fn buffer_mint_if_absent(n: &Value, buf: u16, mint: u32) -> bool {
    let Value::If(cond, then, other) = n else {
        return false;
    };
    let is_buf = |a: &Value| matches!(a.unspan(), Value::Var(x) if *x == buf);
    let mints =
        matches!(other.unspan(), Value::Call(f, a) if *f == mint && a.first().is_some_and(is_buf));
    let present_test = matches!(cond.unspan(), Value::If(c, t, e)
        if matches!(c.unspan(), Value::Call(_, a) if a.len() == 1 && is_buf(&a[0]))
        && matches!(t.unspan(), Value::Boolean(false))
        && matches!(e.unspan(), Value::Call(_, a) if a.len() == 1 && is_buf(&a[0])));
    mints && present_test && matches!(then.unspan(), Value::Null)
}

/// Does statement `op` leave `b` naming a live store: the pooled buffer's `if
/// OpRefIsNull(b) { OpDatabase(b, …) } else OpClear…(b, …)`, or a plain `OpDatabase(b, …)`?
/// `wide` (@PLN239 P4 S3) also takes the mint-if-absent `if OpRefIsNull(b) { OpDatabase(b, …)
/// } else null`: after either arm `b` names a store.
fn makes_live(op: &Value, b: u16, data: &Data, wide: bool) -> bool {
    let is_b = |a: &Value| matches!(a.unspan(), Value::Var(x) if *x == b);
    // A mint arm is a block or an `Insert` of statements: its last one mints.
    let last = |v: &Value| -> Value {
        match v.unspan() {
            Value::Insert(ls) => ls.last().map_or(Value::Null, |l| tail(l).clone()),
            other => tail(other).clone(),
        }
    };
    let mint = |v: &Value| {
        matches!(last(v), Value::Call(f, a) if data.def(f).name() == "OpDatabase"
            && a.first().is_some_and(is_b))
    };
    match op.unspan() {
        Value::If(cond, then, other) => {
            matches!(cond.unspan(), Value::Call(f, a)
                if data.def(*f).name() == "OpRefIsNull" && a.len() == 1 && is_b(&a[0]))
                && mint(then)
                && (matches!(last(other), Value::Call(f, a)
                    if data.def(f).name().starts_with("OpClear") && a.first().is_some_and(is_b))
                    || (wide && matches!(other.unspan(), Value::Null)))
        }
        _ => mint(op),
    }
}

/// What a call's buffer `b` holds where the call runs (@PLN239 P4 S3).
#[derive(Clone, Copy, PartialEq, Eq)]
enum BufState {
    /// A store: made live by a statement every run passes ([`makes_live`]), untouched since.
    Live,
    /// Nothing: last set to null, untouched since.  The callee then mints a store of its own,
    /// which the guard frees, so the guard stays (`LOFT_LIVE_BUFFER_MISSES` names it apart).
    Null,
    /// Anything else — written another way, or not reached by a statement the walk reads.
    Unknown,
}

/// What a node's ancestors evaluate before it, as far as the buffer's state goes.
enum Frame<'a> {
    /// A statement list: the statements before this one, and — for a loop body — the buffers
    /// the body writes anywhere, which a later pass round brings back to this statement.
    List {
        before: &'a [Value],
        loop_writes: Option<&'a [u16]>,
    },
    /// Siblings evaluated first: an `if`'s condition before its arms, earlier call arguments.
    Before(&'a [Value]),
    /// A node with one child, or a transparent one.
    Pass,
    /// A shape this walk does not read (an iterator's parts): its state is unknown.
    Opaque,
}

/// The chain of [`Frame`]s from a node up to the function body.
struct Ctx<'a> {
    frame: Frame<'a>,
    up: Option<&'a Ctx<'a>>,
}

/// The last statement in `before` that touches `b`'s slot decides its state; `None` where none
/// does.  `wide` reads the mint-if-absent as live and a null set as null; without it (S1's
/// rule) only the live forms answer, and any other write is unknown.
fn scan_back(before: &[Value], b: u16, data: &Data, wide: bool) -> Option<BufState> {
    for op in before.iter().rev() {
        if makes_live(op, b, data, wide) {
            return Some(BufState::Live);
        }
        if wide
            && matches!(op.unspan(), Value::Set(x, v) if *x == b
                && (matches!(v.unspan(), Value::Null)
                    || matches!(v.unspan(), Value::Call(d, a) if a.is_empty()
                        && data.def(*d).name() == "OpNullRefSentinel")))
        {
            return Some(BufState::Null);
        }
        if writes_slot(op, b, data, false) {
            return Some(BufState::Unknown);
        }
    }
    None
}

/// `b`'s state where statement `i` of `ops` runs, `ops` a list under `up`: read back through
/// the list, then through every enclosing node (@PLN239 P4 S3).  A loop on the way whose body
/// writes `b` anywhere makes it unknown unless a statement inside that body already decided.
/// Without `wide`, only the list itself is read: S1's same-list rule.  The fallback is
/// `Unknown`, which keeps the guard: an unread shape can only keep a run-time test.
fn state_at(
    ops: &[Value],
    i: usize,
    loop_writes: Option<&[u16]>,
    up: Option<&Ctx<'_>>,
    b: u16,
    data: &Data,
    wide: bool,
) -> BufState {
    if let Some(s) = scan_back(&ops[..i], b, data, wide) {
        return s;
    }
    if !wide || loop_writes.is_some_and(|w| w.contains(&b)) {
        return BufState::Unknown;
    }
    let mut c = up;
    while let Some(cx) = c {
        match &cx.frame {
            Frame::List {
                before,
                loop_writes,
            } => {
                if let Some(s) = scan_back(before, b, data, wide) {
                    return s;
                }
                if loop_writes.is_some_and(|w| w.contains(&b)) {
                    return BufState::Unknown;
                }
            }
            Frame::Before(xs) => {
                if xs.iter().any(|x| writes_slot(x, b, data, false)) {
                    return BufState::Unknown;
                }
            }
            Frame::Pass => {}
            Frame::Opaque => return BufState::Unknown,
        }
        c = cx.up;
    }
    BufState::Unknown
}

/// The fixed inputs of [`drop_live_buffer`]'s walk.
struct Walk<'d> {
    data: &'d Data,
    d: u32,
    guarded: u32,
    mode: Live,
    /// @PLN239 P4 S3: the buffer's state read through the enclosing lists, and the call
    /// anywhere in the statement that runs it.
    wide: bool,
    /// The buffers some call in the function is handed: the slots a loop's writes are read for.
    buffers: Vec<u16>,
    /// Set on the collecting walk: it decides nothing and lists every call binding a slot
    /// to what its callee answers with a buffer, for [`answer_slots`].
    bindings: Option<std::cell::RefCell<Vec<Binding>>>,
    /// The deciding walk's [`answer_slots`].
    answer_slots: Vec<(u16, u16)>,
}

/// The live-buffer guards (@PLN239 P4 S1, widened by S3): a guard `OpFreeRefIfDistinct(v, b)`
/// or `(b, v)`, `v` bound by `f(…, b)` in an earlier statement of the guard's list
/// ([`binding_call`]) with neither slot written between, `b` live where that statement runs
/// ([`state_at`]) and `f` answering its buffer on every exit ([`answers_live_buffer`]): `v` names
/// `b`'s store at the guard, which never frees, and goes.  S1 read only the `Set` itself and the
/// statements before it in the same list; S3 (`LOFT_NO_BUFFER_AT_CALL=1` keeps S1's reach) reads
/// the enclosing lists too, the mint-if-absent `else null` form, and a call inside the statement
/// — an assert's condition, a format string, an inline container — which is where a call whose
/// answer is only READ puts it.  A buffer still null at the call keeps its guard: the callee
/// minted a store of its own, which the guard frees.
///
/// Each decided guard is removed (or, in report mode, listed); answers how many.
fn drop_live_buffer(code: &mut Value, guarded: u32, data: &Data, d: u32, mode: Live) -> usize {
    let wide = !crate::keys::env_set("LOFT_NO_BUFFER_AT_CALL");
    let mut buffers: Vec<u16> = Vec::new();
    code.any_node(&mut |n| {
        if let Value::Set(_, val) = n
            && let Value::Call(_, args) = tail(val)
            && let Some(Value::Var(b)) = args.last().map(Value::unspan)
            && !buffers.contains(b)
        {
            buffers.push(*b);
        }
        false
    });
    let mut w = Walk {
        data,
        d,
        guarded,
        mode,
        wide,
        buffers,
        bindings: Some(std::cell::RefCell::new(Vec::new())),
        answer_slots: Vec::new(),
    };
    if wide && !crate::keys::env_set("LOFT_NO_ANSWER_SLOT_GUARDS") {
        walk_guards(code, None, &w);
        let bindings = w
            .bindings
            .take()
            .map(std::cell::RefCell::into_inner)
            .unwrap_or_default();
        w.answer_slots = answer_slots(code, &bindings, data, guarded);
    }
    w.bindings = None;
    walk_guards(code, None, &w)
}

/// A call binding `v` to what `f` answers with buffer `b`, as the collecting walk meets it:
/// whether `b` is live where the call runs ([`state_at`] read from the `Set` itself).
struct Binding {
    v: u16,
    b: u16,
    f: u32,
    live: bool,
}

/// The pairs `(v, b)` whose slot `v` only ever holds null or `b`'s store (@PLN239 P4 S3b):
/// every write of `v` is a null or a call handed `b` while `b` is live, whose callee answers
/// its buffer or null ([`live_buffer_verdict`]); every write of `b` makes its store again in
/// place (`OpDatabase`, `OpClear`), releases it (`OpFreeRef`), or is a null set among the
/// function body's first statements, before any of those calls.  A store `b` held is then
/// released through `b`, so the guard `OpFreeRefIfDistinct(v, b)` frees nothing on any path —
/// a call in one arm of an `||`, a loop's condition, a `match` arm's early exit — where the
/// list walk needs the binding in reach.  `LOFT_NO_ANSWER_SLOT_GUARDS=1` keeps those guards.
fn answer_slots(code: &Value, bindings: &[Binding], data: &Data, guarded: u32) -> Vec<(u16, u16)> {
    let writes = SlotWrites::gather(code, data, guarded);
    let mut verdicts: HashMap<u32, bool> = HashMap::default();
    let mut pairs: Vec<(u16, u16)> = Vec::new();
    for bd in bindings {
        if pairs.contains(&(bd.v, bd.b)) {
            continue;
        }
        let mine: Vec<&Binding> = bindings.iter().filter(|o| o.v == bd.v).collect();
        if mine.iter().any(|o| o.b != bd.b || !o.live)
            || mine.iter().any(|o| {
                !*verdicts.entry(o.f).or_insert_with(|| {
                    live_buffer_verdict(data, o.f, &mut Vec::new(), true).is_ok()
                })
            })
        {
            continue;
        }
        if writes.answer_ok(bd.v, bd.b) && writes.buffer_ok(bd.v, bd.b) {
            pairs.push((bd.v, bd.b));
        }
    }
    pairs
}

/// Every write of every slot in a body, sorted by kind in one walk ([`slots_written_here`]),
/// for [`answer_slots`] to judge each pair without walking the body again.
struct SlotWrites {
    /// A call through a function value: it may write every slot.
    all: bool,
    /// A write of no kind below.
    other: HashSet<u16>,
    /// A remake in place or a release: `OpDatabase`, `OpClear`, `OpFreeRef` of the slot.
    remade: HashSet<u16>,
    /// `slot = f(…, y)`: the `y` each call answering into the slot was handed last.
    binds: HashMap<u16, HashSet<u16>>,
    /// `OpFreeRefIfDistinct(slot, y)`: the `y` of each guard.
    guards: HashMap<u16, HashSet<u16>>,
    /// `slot = null`: each one's index among the body's statements, `None` when nested.
    nulls: HashMap<u16, Vec<Option<usize>>>,
    /// The first body statement binding `v` from a call handed `b`, per `(v, b)`.
    first_bind: HashMap<(u16, u16), usize>,
}

impl SlotWrites {
    fn gather(code: &Value, data: &Data, guarded: u32) -> SlotWrites {
        let remakes = [
            data.def_nr("OpDatabase"),
            data.def_nr("OpClear"),
            data.def_nr("OpFreeRef"),
        ];
        let top: &[Value] = match code.unspan() {
            Value::Block(bl) => &bl.operators,
            _ => &[],
        };
        let mut sw = SlotWrites {
            all: false,
            other: HashSet::default(),
            remade: HashSet::default(),
            binds: HashMap::default(),
            guards: HashMap::default(),
            nulls: HashMap::default(),
            first_bind: HashMap::default(),
        };
        code.any_node(&mut |node| {
            slots_written_here(node, data, false, &mut |written| match written {
                None => sw.all = true,
                Some(slot) => sw.sort(node, slot, data, guarded, &remakes, top),
            });
            false
        });
        for (i, st) in top.iter().enumerate() {
            st.any_node(&mut |node| {
                if let Value::Set(slot, val) = node
                    && let Value::Call(_, args) = tail(val)
                    && let Some(buf) = args.last().and_then(var_of)
                {
                    sw.first_bind.entry((*slot, buf)).or_insert(i);
                }
                false
            });
        }
        sw
    }

    /// File `node`'s write of `slot` under its kind.
    fn sort(
        &mut self,
        node: &Value,
        slot: u16,
        data: &Data,
        guarded: u32,
        remakes: &[u32],
        top: &[Value],
    ) {
        match node {
            Value::Set(_, val) if is_null(val, data) => {
                let at = top.iter().position(|st| std::ptr::eq(st.unspan(), node));
                self.nulls.entry(slot).or_default().push(at);
            }
            Value::Set(_, val) => match tail(val) {
                Value::Call(_, args) if let Some(buf) = args.last().and_then(var_of) => {
                    self.binds.entry(slot).or_default().insert(buf);
                }
                _ => {
                    self.other.insert(slot);
                }
            },
            Value::Call(op, args) if *op == guarded => match args.as_slice() {
                [first, second]
                    if var_of(first) == Some(slot)
                        && let Some(against) = var_of(second) =>
                {
                    self.guards.entry(slot).or_default().insert(against);
                }
                _ => {
                    self.other.insert(slot);
                }
            },
            Value::Call(op, args)
                if remakes.contains(op) && args.first().and_then(var_of) == Some(slot) =>
            {
                self.remade.insert(slot);
            }
            _ => {
                self.other.insert(slot);
            }
        }
    }

    /// Is `v` written only by nulls, calls handed `b` last, and guards against `b`?
    fn answer_ok(&self, v: u16, b: u16) -> bool {
        let only =
            |m: &HashMap<u16, HashSet<u16>>| m.get(&v).is_none_or(|ys| ys.iter().all(|&y| y == b));
        !self.all
            && !self.other.contains(&v)
            && !self.remade.contains(&v)
            && only(&self.binds)
            && only(&self.guards)
    }

    /// Is `b` only made again in place, released, or set to null among the body's statements
    /// before the first binding of `v` from a call handed it?
    fn buffer_ok(&self, v: u16, b: u16) -> bool {
        let opening = self.first_bind.get(&(v, b)).copied();
        !self.all
            && !self.other.contains(&b)
            && !self.binds.contains_key(&b)
            && !self.guards.contains_key(&b)
            && self.nulls.get(&b).is_none_or(|ats| {
                ats.iter()
                    .all(|at| matches!((at, opening), (Some(i), Some(fb)) if *i < fb))
            })
    }
}

/// The variable `v` names, through a span.
fn var_of(v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Var(x) => Some(*x),
        _ => None,
    }
}

/// The recursion of [`drop_live_buffer`]: decide this node's list, then descend with each
/// child's [`Frame`].
fn walk_guards(n: &mut Value, up: Option<&Ctx<'_>>, walk: &Walk<'_>) -> usize {
    let mut total = 0;
    if let Some(found) = &walk.bindings
        && let Value::Set(v, val) = &*n
        && let Value::Call(f, args) = tail(val)
        && let Some(Value::Var(b)) = args.last().map(Value::unspan)
        && b != v
        && !args[..args.len() - 1].iter().any(|a| a.reads_var(*b))
        && !walk.data.def(*f).name().starts_with("Op")
    {
        let live = state_at(&[], 0, None, up, *b, walk.data, walk.wide) == BufState::Live;
        found.borrow_mut().push(Binding {
            v: *v,
            b: *b,
            f: *f,
            live,
        });
    }
    // A `Loop` is re-entered: the buffers its body writes anywhere, gathered in one walk of
    // the body for all of them.
    let loop_writes: Option<Vec<u16>> = match &*n {
        Value::Loop(bl) => {
            let writes = Writes::of_list(&bl.operators, walk.data, false);
            Some(
                walk.buffers
                    .iter()
                    .copied()
                    .filter(|&b| writes.has(b))
                    .collect(),
            )
        }
        _ => None,
    };
    match n {
        Value::Span(b) => total += walk_guards(&mut b.1, up, walk),
        Value::Block(bl) | Value::Loop(bl) => {
            if walk.bindings.is_none() {
                total += decide_list(&mut bl.operators, loop_writes.as_deref(), up, walk);
            }
            for i in 0..bl.operators.len() {
                let (before, rest) = bl.operators.split_at_mut(i);
                let cx = Ctx {
                    frame: Frame::List {
                        before,
                        loop_writes: loop_writes.as_deref(),
                    },
                    up,
                };
                total += walk_guards(&mut rest[0], Some(&cx), walk);
            }
        }
        Value::Insert(items) => {
            for i in 0..items.len() {
                let (before, rest) = items.split_at_mut(i);
                let cx = Ctx {
                    frame: Frame::List {
                        before,
                        loop_writes: None,
                    },
                    up,
                };
                total += walk_guards(&mut rest[0], Some(&cx), walk);
            }
        }
        Value::Call(_, items)
        | Value::CallRef(_, items)
        | Value::Tuple(items)
        | Value::Parallel(items) => {
            for i in 0..items.len() {
                let (before, rest) = items.split_at_mut(i);
                let cx = Ctx {
                    frame: Frame::Before(before),
                    up,
                };
                total += walk_guards(&mut rest[0], Some(&cx), walk);
            }
        }
        Value::If(cond, then, other) => {
            let cx = Ctx {
                frame: Frame::Pass,
                up,
            };
            total += walk_guards(cond, Some(&cx), walk);
            let cx = Ctx {
                frame: Frame::Before(std::slice::from_ref(&**cond)),
                up,
            };
            total += walk_guards(then, Some(&cx), walk);
            total += walk_guards(other, Some(&cx), walk);
        }
        _ => {
            // One child (a `Set`, a `Return`, …) passes the state through; an iterator's parts
            // run in an order this walk does not model, so they read it as unknown.
            let frame = if matches!(n, Value::Iter(..)) {
                Frame::Opaque
            } else {
                Frame::Pass
            };
            let cx = Ctx { frame, up };
            n.for_each_child_mut(&mut |child| total += walk_guards(child, Some(&cx), walk));
        }
    }
    total
}

/// The call that binds `v` inside statement `op`, run whenever `op` runs: `Set(v, f(…, b))`
/// reached only through positions every run evaluates (a statement of a block, a bound value,
/// a call argument, an `if` condition — never an `if` arm, a loop body or an iterator part),
/// and the only write of `v`'s slot in `op`.  Answers `(f, b)`; `None` keeps the guard.  For
/// S1's rule (`wide` off) `op` must be the `Set` itself.
fn binding_call(op: &Value, v: u16, data: &Data, wide: bool) -> Option<(u32, u16)> {
    fn always<'a>(n: &'a Value, v: u16, found: &mut Option<&'a Value>) {
        match n {
            Value::Span(b) => always(&b.1, v, found),
            Value::Set(x, val) => {
                if *x == v {
                    *found = Some(n);
                }
                always(val, v, found);
            }
            Value::Block(bl) => bl.operators.iter().for_each(|o| always(o, v, found)),
            Value::Insert(items)
            | Value::Call(_, items)
            | Value::CallRef(_, items)
            | Value::Tuple(items) => items.iter().for_each(|o| always(o, v, found)),
            Value::If(c, _, _) => always(c, v, found),
            Value::Return(x) | Value::Drop(x) => always(x, v, found),
            _ => {}
        }
    }
    let set = if wide {
        let mut writes = 0usize;
        op.any_node(&mut |n| {
            if writes_slot_here(n, v, data, false) {
                writes += 1;
            }
            false
        });
        let mut found = None;
        always(op, v, &mut found);
        if writes != 1 {
            return None;
        }
        found?
    } else {
        op.unspan()
    };
    let Value::Set(x, val) = set else {
        return None;
    };
    let Value::Call(f, args) = tail(val) else {
        return None;
    };
    let Some(Value::Var(b)) = args.last().map(Value::unspan) else {
        return None;
    };
    if *x != v || *b == v || args[..args.len() - 1].iter().any(|a| a.reads_var(*b)) {
        return None;
    }
    Some((*f, *b))
}

/// [`drop_live_buffer`]'s decision over one statement list: each guard `OpFreeRefIfDistinct`
/// over the pair `(v, b)` in either order, with `v` bound by [`binding_call`] in the last
/// earlier statement that writes either slot.
fn decide_list(
    ops: &mut Vec<Value>,
    loop_writes: Option<&[u16]>,
    up: Option<&Ctx<'_>>,
    walk: &Walk<'_>,
) -> usize {
    let data = walk.data;
    let name = data.def(walk.d).name();
    let vars = data.def(walk.d).variables();
    let mut total = 0;
    let mut gone: Vec<usize> = Vec::new();
    // Each statement's writes, gathered once for the list on its first guard.
    let mut stmt_writes: Option<Vec<Writes>> = None;
    for gi in 0..ops.len() {
        let Value::Call(op, args) = ops[gi].unspan() else {
            continue;
        };
        let [first, second] = args.as_slice() else {
            continue;
        };
        let (Value::Var(x), Value::Var(y)) = (first.unspan(), second.unspan()) else {
            continue;
        };
        if *op != walk.guarded || x == y {
            continue;
        }
        let (x, y) = (*x, *y);
        let sw = stmt_writes
            .get_or_insert_with(|| ops.iter().map(|st| Writes::of(st, data, false)).collect());
        if walk.answer_slots.contains(&(x, y)) {
            if matches!(walk.mode, Live::Report | Live::Trace) {
                eprintln!(
                    "buffer-guard\t{name}\t{}\t{}\tonly null or the buffer",
                    vars.name(x),
                    vars.name(y)
                );
            }
            if matches!(walk.mode, Live::Rewrite | Live::Trace) {
                gone.push(gi);
            }
            if walk.mode != Live::Misses {
                total += 1;
            }
            continue;
        }
        // Which of the two is the answer: the one a call handed the other binds.
        let found = [(x, y), (y, x)].into_iter().find_map(|(v, b)| {
            let at = sw[..gi].iter().rposition(|w| w.has(v) || w.has(b))?;
            if sw[at].has(b) {
                return None;
            }
            let (f, cb) = binding_call(&ops[at], v, data, walk.wide)?;
            (cb == b).then_some((v, b, at, f))
        });
        let Some((v, b, at, callee)) = found else {
            continue;
        };
        let decided = match state_at(ops, at, loop_writes, up, b, data, walk.wide) {
            // The answer's own guard reads null as nothing freed; the buffer's does not.
            BufState::Live => match live_buffer_verdict(
                data,
                callee,
                &mut Vec::new(),
                x == v && nullable_answers(),
            ) {
                Ok(()) if !crate::keys::env_set("LOFT_NO_LIVE_BUFFER_GUARDS") => {
                    Ok("the live buffer")
                }
                Ok(()) => Err("live buffers kept"),
                Err(why) => Err(why),
            },
            BufState::Null => Err("null at the call"),
            BufState::Unknown => Err("not live"),
        };
        match decided {
            Err(why) => {
                if walk.mode == Live::Misses {
                    eprintln!(
                        "live-buffer-miss\t{name}\t{}\t{}\t{}\t{why}",
                        data.def(callee).name(),
                        vars.name(v),
                        vars.name(b)
                    );
                }
            }
            Ok(how) => {
                if matches!(walk.mode, Live::Report | Live::Trace) {
                    eprintln!(
                        "buffer-guard\t{name}\t{}\t{}\t{how}",
                        vars.name(v),
                        vars.name(b)
                    );
                }
                if matches!(walk.mode, Live::Rewrite | Live::Trace) {
                    gone.push(gi);
                }
                if walk.mode != Live::Misses {
                    total += 1;
                }
            }
        }
    }
    remove_statements(ops, &gone);
    total
}

/// What [`drop_live_buffer`] does with a guard it decides: remove it, list it, both
/// (`LOFT_BUFFER_GUARDS=trace`), or list only the guards it keeps, with the reason
/// (`LOFT_LIVE_BUFFER_MISSES=1`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Live {
    Rewrite,
    Report,
    Trace,
    Misses,
}

impl Live {
    /// The rewrite, or the listing `LOFT_BUFFER_GUARDS=report|trace` asks for.
    fn from_env() -> Live {
        match std::env::var("LOFT_BUFFER_GUARDS").as_deref() {
            Ok("report") => Live::Report,
            Ok("trace") => Live::Trace,
            _ => Live::Rewrite,
        }
    }
}

/// `LOFT_LIVE_BUFFER_MISSES=1`: every guard left over a call's buffer, with the reason the
/// live-buffer rule keeps it — read after every rule here has run, and changing nothing.
fn live_buffer_misses(data: &Data, guarded: u32) {
    for d in 0..data.definitions() {
        if data.def(d).def_type != DefType::Function {
            continue;
        }
        let mut code = data.def(d).code().clone();
        drop_live_buffer(&mut code, guarded, data, d, Live::Misses);
    }
}

/// The null exit admitted for an answer's guard ([`live_buffer_verdict`]);
/// `LOFT_NO_NULL_ANSWER_GUARDS=1` keeps the strict summary there too.
fn nullable_answers() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_NULL_ANSWER_GUARDS").is_some())
}

/// Is `op` the guard `OpFreeRefIfDistinct(x, y)`?
fn is_guard(op: &Value, guarded: u32, x: u16, y: u16) -> bool {
    matches!(op.unspan(), Value::Call(g, a) if *g == guarded
        && matches!(a.as_slice(), [p, q]
            if matches!(p.unspan(), Value::Var(p) if *p == x)
            && matches!(q.unspan(), Value::Var(q) if *q == y)))
}

/// A decided guard that goes is REMOVED from its statement list, never replaced by `null`: the
/// guard can be the last statement of a block whose value is the statement before it
/// (`{v = …; OpEqInt(…); guard}`), and a `null` there becomes the block's value on the C backend.
fn remove_statements(ops: &mut Vec<Value>, gone: &[usize]) {
    let mut k = 0;
    ops.retain(|_| {
        k += 1;
        !gone.contains(&(k - 1))
    });
}

/// The slots null on every run of `code`: each mentioned only by `Set(slot, null)`, the last
/// argument of exactly one named call, the guards and its own free.  One walk counts every
/// slot, so a body with many guards is read once.
fn always_null_slots(code: &Value, data: &Data) -> HashSet<u16> {
    let guarded = data.def_nr("OpFreeRefIfDistinct");
    let plain = data.def_nr("OpFreeRef");
    // Per slot: its `Var` mentions, the mentions a guard, a free or one named call allows, the
    // named calls handed it last, and whether any other use was seen.
    let mut vars: HashMap<u16, usize> = HashMap::default();
    let mut allowed: HashMap<u16, usize> = HashMap::default();
    let mut calls: HashMap<u16, usize> = HashMap::default();
    let mut other: HashSet<u16> = HashSet::default();
    code.any_node(&mut |n| {
        match n {
            Value::Var(v) => *vars.entry(*v).or_default() += 1,
            Value::Set(v, x) => {
                let null = matches!(x.unspan(), Value::Null)
                    || matches!(x.unspan(), Value::Call(d, a) if a.is_empty()
                        && data.def(*d).name() == "OpNullRefSentinel");
                if !null {
                    other.insert(*v);
                }
            }
            Value::CallRef(v, args) => {
                other.insert(*v);
                other.extend(args.iter().filter_map(var_of));
            }
            Value::Iter(v, _, _, _)
            | Value::TupleGet(v, _)
            | Value::TuplePut(v, _, _)
            | Value::FnRef(_, v, _)
            | Value::FnRefDnr(v) => {
                other.insert(*v);
            }
            Value::Call(d, args) => {
                if *d == guarded || *d == plain {
                    for b in args.iter().filter_map(var_of) {
                        *allowed.entry(b).or_default() += 1;
                    }
                } else if !data.def(*d).name().starts_with("Op")
                    && let Some(b) = args.last().and_then(var_of)
                {
                    *calls.entry(b).or_default() += 1;
                    *allowed.entry(b).or_default() += 1;
                }
            }
            _ => {}
        }
        false
    });
    calls
        .iter()
        .filter(|&(b, &c)| {
            c == 1
                && !other.contains(b)
                && vars.get(b).copied().unwrap_or(0) == allowed.get(b).copied().unwrap_or(0)
        })
        .map(|(&b, _)| b)
        .collect()
}

/// Remove (or, in report mode, list) every call-buffer guard over an always-null buffer;
/// answers how many.
pub fn rewrite_program(data: &mut Data) -> usize {
    if crate::keys::env_set("LOFT_NO_BUFFER_GUARDS") {
        return 0;
    }
    let report = std::env::var("LOFT_BUFFER_GUARDS").as_deref() == Ok("report");
    let guarded = data.def_nr("OpFreeRefIfDistinct");
    let plain = data.def_nr("OpFreeRef");
    // @PLN239 P4 S1: the answer-is-the-buffer and the minted-pair guards.
    let answers = !crate::keys::env_set("LOFT_NO_ANSWER_GUARDS");
    let mut total = 0usize;
    for d in 0..data.definitions() {
        let def = data.def(d);
        if def.def_type != DefType::Function
            || matches!(def.code(), Value::Null)
            || def.is_operator()
            || !def.rust().is_empty()
            || !def.native().is_empty()
        {
            continue;
        }
        if answers {
            let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
            let name = data.def(d).name().to_string();
            total += drop_never_free(&mut code, guarded, data, report.then_some(&name));
            if !crate::keys::env_set("LOFT_NO_LIVE_BUFFER_GUARDS") {
                total += drop_live_buffer(&mut code, guarded, data, d, Live::from_env());
            }
            data.definitions[d as usize].code = code;
        }
        let def = data.def(d);
        let vars = def.variables();
        let pairs = guard_pairs(def.code(), guarded);
        if pairs.is_empty() {
            continue;
        }
        // Each asked of the whole body once, not once per pair.
        let null_slots = always_null_slots(def.code(), data);
        let fresh_writes = Writes::of(def.code(), data, true);
        // `(x, y)` → `None`: the guard goes; `Some(res)`: it is `OpFreeRef(res)`.
        let mut decided: Vec<((u16, u16), Option<u16>)> = Vec::new();
        for (x, y) in pairs {
            let buffer = |b: u16| {
                vars.is_caller_hidden_buf(b)
                    && !vars.is_argument(b)
                    && !vars.is_captured(b)
                    && !vars.is_lazy_buffer(b)
                    // A vector buffer's null init MINTS its store unless the lazy pass marked
                    // it (`@FR-O-LazyBuffer`, off under `LOFT_NO_LAZY_BUFFER`): only a buffer
                    // whose null init writes null is null where it is set to null.
                    && !crate::bind_lowering::vector_null_mints(vars, b)
                    && null_slots.contains(&b)
            };
            // The minted pair: `x` a local, `y` a by-value parameter or a local, each slot
            // receiving only nulls and its own mints.
            let minted = || {
                answers
                    && !vars.is_argument(x)
                    && !vars.is_captured(x)
                    && !vars.is_lazy_buffer(x)
                    && !vars.is_skip_free(x)
                    && !vars.is_captured(y)
                    && !matches!(vars.tp(y).base(), Type::RefVar(_))
                    && !fresh_writes.has(x)
                    && !fresh_writes.has(y)
            };
            let verdict = if buffer(x) {
                Some(None)
            } else if (buffer(y) && !vars.is_skip_free(x)) || minted() {
                Some(Some(x))
            } else {
                None
            };
            if let Some(v) = verdict
                && !decided.iter().any(|(p, _)| *p == (x, y))
            {
                if report {
                    eprintln!(
                        "buffer-guard\t{}\t{}\t{}\t{}",
                        def.name(),
                        vars.name(x),
                        vars.name(y),
                        if v.is_none() { "nothing" } else { "plain free" }
                    );
                }
                decided.push(((x, y), v));
            }
        }
        if decided.is_empty() {
            continue;
        }
        total += decided.len();
        if report {
            continue;
        }
        let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
        apply(&mut code, &decided, guarded, plain);
        data.definitions[d as usize].code = code;
    }
    if crate::keys::env_set("LOFT_LIVE_BUFFER_MISSES") {
        live_buffer_misses(data, guarded);
    }
    total
}

/// The pair `(x, y)` of every guard `OpFreeRefIfDistinct(x, y)` over two distinct variables
/// in `code`, in walk order.
fn guard_pairs(code: &Value, guarded: u32) -> Vec<(u16, u16)> {
    let mut pairs: Vec<(u16, u16)> = Vec::new();
    code.any_node(&mut |n| {
        if let Value::Call(g, args) = n
            && *g == guarded
            && let [x, y] = args.as_slice()
            && let (Value::Var(x), Value::Var(y)) = (x.unspan(), y.unspan())
            && x != y
        {
            pairs.push((*x, *y));
        }
        false
    });
    pairs
}

/// Rewrite every guard over a decided pair: `None` goes, `Some(res)` is `OpFreeRef(res)`.
fn apply(code: &mut Value, decided: &[((u16, u16), Option<u16>)], guarded: u32, plain: u32) {
    code.map_nodes(&mut |n| {
        // A guard that goes, standing as a statement: removed (`remove_statements`).
        if let Value::Block(bl) | Value::Loop(bl) = n {
            let gone: Vec<usize> = (0..bl.operators.len())
                .filter(|&j| {
                    decided.iter().any(|((x, y), v)| {
                        v.is_none() && is_guard(&bl.operators[j], guarded, *x, *y)
                    })
                })
                .collect();
            remove_statements(&mut bl.operators, &gone);
        }
        if let Value::Call(g, args) = n
            && *g == guarded
            && let [x, y] = args.as_slice()
            && let (Value::Var(x), Value::Var(y)) = (x.unspan(), y.unspan())
            && let Some((_, v)) = decided.iter().find(|(p, _)| *p == (*x, *y))
        {
            *n = match v {
                None => Value::Null,
                Some(res) => Value::Call(plain, vec![Value::Var(*res)]),
            };
        }
    });
}
