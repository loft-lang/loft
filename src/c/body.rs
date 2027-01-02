// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native C99 generator: a second compiled target, C

//! One function's body as C: statements, expressions and their C shapes.
//!
//! Every temporary is declared at the top of the function, so one created inside a branch is
//! still in scope where it is freed.  An owned text temporary is freed after the statement
//! that made it; every `return` first copies its value out, then frees the function's texts.

mod apart;
mod apart_value;
mod chain;
pub(crate) mod cold;
pub(crate) mod decode_structure;
mod decode_view;
mod deferred;
mod files;
mod gen_live;
mod generator;
mod keyed;
mod loop_record;
mod misc;
mod par;
mod parallel;
mod peel;
mod spec_chain;
mod sticky;
mod switch;
mod table_handle;
pub(super) mod transient;
mod value;
mod version;

use super::{CType, Cx, c_name, held, is_operator, type_word};
use crate::data::{Block, Value};
use crate::variables::Function;
use std::borrow::Borrow;
use std::fmt::Write as _;

/// A C-safe name for variable `v` of `d`: its number first, so two loft names that sanitise
/// alike stay apart.  The number is its RANK among the variables C writes ([`Cx::c_rank`]): a
/// work text only a call through a function value names ([`fnref_only_texts`]) takes none, so a
/// local after it is named alike whether the file is built alone or with the whole program
/// (@PLN249 Q14) — and a name a pass gave its own number (`_walk_len_<n>`, `add_unique`) is
/// renumbered with it.  Such a text, never written, is spelled `vf<n>_…`, apart from every rank.
/// Every C name of a variable is made here, from `(cx, d, v)`, so no two spellings of one
/// variable can meet.
/// A placed function's parameter `i` in its prototype, by its attribute's name: a position in
/// the signature, not a variable of a body this unit writes.
pub(crate) fn param_name(name: &str, i: u16) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("v{i}_{clean}")
}

/// The first line of a body whose variables lie in a record of the frame's (`FnWriter::rooms`): its
/// size follows.
pub(crate) const ROOM: &str = "/*loft_room:";

pub(crate) fn var_name(cx: &Cx, d: u32, v: u16) -> String {
    let name = cx.data.body(d).variables().name(v);
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect()
    };
    match cx.c_rank(d, v) {
        // A name the compiler made carries the count of its kind its pass had minted, which
        // the pass's history decides; the rank tells such variables apart (@PLN253 B7).
        Some(r) if crate::keys::renumber_vars_enabled() && name.starts_with('_') => {
            let base = name.trim_end_matches(|c: char| c.is_ascii_digit());
            let base = if base.len() < name.len() {
                base.strip_suffix('_').unwrap_or(base)
            } else {
                name
            };
            format!("v{r}_{}", clean(base))
        }
        Some(r) if r == v => format!("v{v}_{}", clean(name)),
        Some(r) => {
            let own = name
                .strip_suffix(&format!("_{v}"))
                .map_or_else(|| name.to_string(), |b| format!("{b}_{r}"));
            format!("v{r}_{}", clean(&own))
        }
        None => format!("vf{v}_{}", clean(name)),
    }
}

/// The shape of a C expression's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum K {
    /// `int64_t`.
    Int,
    /// @PLN204 — `int32_t`, null `LOFT_NULL32` (`CType::Int32`).
    Int32,
    /// A C condition, 0 or 1.
    Cond,
    /// A stored boolean, `uint8_t` 0, 1 or `LOFT_BOOL_NULL`.
    Bool,
    /// A `loft_str` view.
    View,
    /// A `loft_ref`.
    Ref,
    /// A plain enum value, `uint8_t`.
    Enum,
    /// `double`.
    Float,
    /// `float`.
    Single,
    /// A character's code point, `uint32_t`; 0 is null.
    Char,
    /// A function value, `loft_fn`.
    Fn,
    /// A tuple struct, by its number.
    Tup(u32),
    /// `@FR-B-RefType-Return` — a stack-backed `&scalar` / `&text` pointer (`int64_t *`, `loft_text *`).
    Ptr(super::LinkTarget),
    /// No value.
    Void,
}

/// The collection a new record is added to (`FnWriter::record_collection`).
pub(super) enum Coll {
    /// A plain vector.
    Vector,
    /// A record collection of this type (`Cx::keyed`).
    Keyed(u16),
    /// A member of a linked group: the parent read once, and each member's byte position and
    /// type, the one written first.
    Group(String, Vec<(u16, u16)>),
}

/// A C expression and the shape of its value.
struct E {
    code: String,
    kind: K,
}

/// What a loop's verdict hands its push headers: the minted record paths and the scalar pushed
/// paths, each with the vector operand the prelude evaluates, and whether the loop's one
/// growth is its one pushed path's pushes (`hoist::LoopHoist::sole_push`).
type Pushed = (
    Vec<(crate::opt::writes::PathKey, Value)>,
    Vec<(crate::opt::writes::PathKey, Value)>,
    bool,
);

impl E {
    fn new(code: impl Into<String>, kind: K) -> E {
        E {
            code: code.into(),
            kind,
        }
    }
}

/// Is `v` the block that settles who releases what a returned closure captured
/// (`capture_takeover`)?
fn is_takeover(v: &Value) -> bool {
    matches!(v.unspan(), Value::Block(b) if b.name == "capture takeover")
}

/// `@FR-R-RecPtr` — is `n` a record copy into an inline sub-record of view `r`
/// (`OpCopyRecord(_, OpGetField(r, off, Sub), _)`)?  A value-record copy writes it through
/// `r`'s address (`vr_copy`), so it is a write through the address and a use of it.
fn copy_into_sub(data: &crate::data::Data, n: &Value, r: u16) -> bool {
    matches!(n, Value::Call(d, a) if (*d as usize) < data.definitions.len()
        && data.def(*d).name() == "OpCopyRecord"
        && a.len() == 3
        && crate::opt::body_writes::sub_record(data, &a[1]).is_some_and(|(root, _, _)| root == r))
}

/// Is `v` a number read from a vector's element at one of `counters` —
/// `OpGet…(OpGetVector…(v, size, counter), field)`?
fn element_at_counter(data: &crate::data::Data, v: &Value, counters: &[u16]) -> bool {
    let Value::Call(get, args) = v.unspan() else {
        return false;
    };
    if !matches!(data.def(*get).name(), "OpGetFloat" | "OpGetSingle") {
        return false;
    }
    let Some(Value::Call(elem, at)) = args.first().map(Value::unspan) else {
        return false;
    };
    matches!(
        data.def(*elem).name(),
        "OpGetVector" | "OpGetVectorNullable"
    ) && matches!(at.get(2).map(Value::unspan), Some(Value::Var(i)) if counters.contains(i))
}

/// `if x != null { x } else { d }` over a float or a single `x` with `d` a literal or a
/// variable — a number's `x ?? d` — answers `x` and whether it is a single; anything else `None`.
fn null_default(
    data: &crate::data::Data,
    cond: &Value,
    t: &Value,
    e: &Value,
) -> Option<(u16, bool)> {
    let Value::Call(op, args) = cond.unspan() else {
        return None;
    };
    let single = match data.def(*op).name() {
        "OpConvBoolFromSingle" => true,
        "OpConvBoolFromFloat" => false,
        _ => return None,
    };
    let [arg] = args.as_slice() else {
        return None;
    };
    let (Value::Var(x), Value::Var(y)) = (arg.unspan(), t.unspan()) else {
        return None;
    };
    let cheap = matches!(
        e.unspan(),
        Value::Float(_) | Value::Single(_) | Value::Var(_)
    );
    (x == y && cheap).then_some((*x, single))
}

/// How [`FnWriter::value_args`] evaluates a call's ordinary arguments.
#[derive(Clone, Copy)]
struct ArgOrder {
    /// The callee runs no store write, so a text argument is read in place, as a text value
    /// op reads it (`@FR-F-ParamText`).
    reads: bool,
    /// Tuple arguments are read after these (`@FR-R-ValueRecord`'s argument order clause): an
    /// argument that may write is evaluated in order, never inside the call's own expression.
    hoist_writers: bool,
}

/// `LOFT_NO_FIELD_VIEW=1`: every text field operand is copied (`text_reads`).
fn no_field_view() -> bool {
    crate::env_once!(std::env::var("LOFT_NO_FIELD_VIEW").is_ok_and(|v| v != "0"))
}

/// The expression kind that reads a held value of shape `c`.
fn kind_of(c: CType) -> K {
    match c {
        CType::Int => K::Int,
        CType::Int32 => K::Int32,
        CType::Bool => K::Bool,
        CType::Text => K::View,
        CType::Ref => K::Ref,
        CType::Enum => K::Enum,
        CType::Float => K::Float,
        CType::Single => K::Single,
        CType::Char => K::Char,
        CType::Fn => K::Fn,
        CType::Tuple(id) => K::Tup(id),
        CType::Ptr(lt) => K::Ptr(lt),
        // A transient pointer has no expression kind: it never reaches the ordinary path.
        CType::Tr(_) | CType::TrVec | CType::Void => K::Void,
    }
}

/// Admission bound on `__nn` parameter seeding per call (`@FR-R-NonSentinelParam`).
const NN_TWIN_PARAMS: usize = 22;

/// One function's body under construction.
// Its flags are independent per-rewrite facts about one function, not one state to enumerate.
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct FnWriter<'a> {
    cx: &'a Cx<'a>,
    /// The function's definition number.
    d: u32,
    vars: &'a Function,
    code: &'a Value,
    /// The C shape of every variable, parameters first.
    shapes: Vec<CType>,
    /// Which variables are the function's parameters (`Function::arguments`).
    params: Vec<bool>,
    /// Which parameters are `&` links: a pointer to the caller's variable, read and written
    /// through (`(*v)`), as the bytecode reads and writes through the stack reference.
    links: Vec<bool>,
    /// The locals whose copy is deferred to the first statement that may write its source
    /// (`@FR-R-DeferredCopy`, `deferred::deferred_plan`).
    dc: deferred::DeferredCopies,
    /// `@FR-R-FnRefBuffer`: the records a function value fills that this function keeps.
    lr: loop_record::LoopRecordPort,
    /// `@FR-R-FnRefBuffer`: the store the next function-value call is handed, set by the bind.
    callref_buf: Option<String>,
    /// Which value-record parameters arrive as `const loft_tupN *` (`Cx::vr_ptr_params`,
    /// `@FR-R-ValueRecord`'s pointer clause): read through (`(*v)`), never written.
    vr_ptr: Vec<bool>,
    /// Which `&` locals link a STORE place (`c = &v[1]`, `f = &o.x`): every bind names an
    /// element or a field, never a variable.  Held as the place's `loft_ref`; a read or a
    /// write goes through the place's own operator, as the bytecode's `OpGetInt`/`OpSetInt`
    /// through the link's `DbRef`.  A link bound to a variable on one path and a place on
    /// another is not carried.
    store_links: Vec<bool>,
    /// The variables a store link names beside other places, and where each lies in the record
    /// the frame makes for them (`super::place_form::Links`).
    rooms: Vec<(u16, super::place_form::Room, String)>,
    /// The store links, and the variables of `rooms`.
    in_store: Vec<bool>,
    /// The bytes of that record, as C writes them.
    room_size: String,
    ret: CType,
    body: String,
    /// Every temporary: its name and shape, declared at the top.
    temps: Vec<(String, CType)>,
    /// The temporaries only a `LOFT_VERIFY` proof reads (`invariant_use`): declared under the
    /// same `#ifdef`, or every other build would hold a local nothing names.
    verify_temps: std::collections::HashSet<String>,
    /// In a generator: the temporaries written and read with no `yield` between, which the
    /// frame does not hold (`@FR-R-GenFrame`).
    scratch: std::collections::HashSet<String>,
    /// `@FR-R-GenStep` — the step and the end test that open a `for` over a cursor, each
    /// keyed by where its arguments lie, with the pair's number; found on first use.
    step_pairs: Option<std::collections::HashMap<*const Value, usize>>,
    /// The flag each pair's step leaves for its end test.
    step_flags: std::collections::HashMap<usize, String>,
    /// The statements written so far, line markers aside, and the pair whose step the last
    /// of them made: an end test reads the step's flag only in the statement right after.
    stmt_seq: u64,
    step_at: Option<(usize, u64)>,
    /// The owned text temporaries the current statement made.
    pending: Vec<String>,
    /// `@FR-R-BufferReturn`'s bind clause: the work buffers a `__wr` call of the current statement
    /// filled that were made for that call alone, so a text target may take their buffer.
    pending_work: Vec<String>,
    /// The label number of each enclosing loop, innermost last.
    loops: Vec<u32>,
    labels: u32,
    /// The vectors each enclosing loop holds (`loft_vh`), innermost last (@FR-R-Header), each
    /// with whether its element base stays valid for the loop's extent (`@FR-R-Base`: the
    /// loop grows no store).  An `__inv` twin starts with its inputs as one frame.
    headers: Vec<Vec<(crate::opt::writes::PathKey, String, bool)>>,
    /// Per open loop, the functions its body calls: `@FR-R-Inline`'s twin clause makes them
    /// roots of `Cx::hot_helpers` when the loop calls an `__inv` twin.
    loop_calls: Vec<std::collections::BTreeSet<u32>>,
    /// Per enclosing loop: the variables whose `??` is written as a mask select there
    /// (`select_vars`, `null_select`); empty for a loop that is not straight.
    straight_loops: Vec<Vec<u16>>,
    /// `@FR-R-Header`'s growth half: the held headers derived again after every statement
    /// that grows their vector (`refresh_grown_header`), and the paths the verdict just
    /// admitted under it, which `hold_vectors` binds.
    grown_headers: std::collections::HashSet<String>,
    pending_grown: Vec<crate::opt::writes::PathKey>,
    /// The grown headers the statement being emitted handed to a `__kh` twin, which kept them
    /// current: the refresh after it skips them.
    kh_passed: std::collections::HashSet<String>,
    /// A `__nn` twin (`Assumption::NonSentinel`): the parameters its caller's arguments prove.
    nn_seed: Vec<u16>,
    /// A `__rg` twin (`Assumption::Interval`): its integer parameters seeded within `[-L, L]`, the
    /// base of its range facts (`nn_facts`).
    rg_seed: crate::opt::range::Ranges,
    /// `@FR-R-RangedCall`'s guarded copy: the facts the copy being written runs under, which
    /// `range_operator` and `ranged_call` read before the function's own (`nn_facts`).
    range_override: Vec<std::rc::Rc<crate::opt::range::Ranges>>,
    /// Inside either copy of a guarded `For` block: no guard nests in it.
    in_range_copy: bool,
    /// The record scalars each enclosing loop reads once before it (`@FR-R-Scalar`): the
    /// `(variable, field offset)` key, the local holding it and its shape, innermost last.
    scalars: Vec<Vec<(crate::opt::hoist::ScalarKey, String, CType)>>,
    /// `@FR-R-Invariant` — the invariant integer chains the enclosing loops memoise
    /// (`hoist::invariant_chains`), by the address of each node that spells one: the memo's
    /// local, and the chain its first use evaluates.
    invariants: Vec<std::collections::HashMap<usize, std::rc::Rc<(String, Value)>>>,
    /// `@FR-R-Invariant`'s hoist clause: the memos evaluated at their loop's prelude, whose
    /// uses read the memo with no first-use test.
    hoisted_memos: std::collections::HashSet<String>,
    /// `@FR-R-StickySum`: the sums enclosing loops took, each with its loop's flag.
    sticky: Vec<(u16, String)>,
    /// `@FR-R-StickySum`'s staged temps: `(t, acc)` for `t = acc ± e; …; acc = t`.
    sticky_temps: Vec<(u16, u16)>,
    /// `@FR-R-ValueRecord`'s facts for this function (`value::VrFn`), when the plan has any.
    vr: Option<Box<value::VrFn>>,
    /// The arm each open `set_stmt` took, innermost last, for `LOFT_TRACE_BIND_C` (the lowering
    /// census): a value's own assignments are lowered inside its arm.
    bind_arm: Vec<&'static str>,
    /// Did the innermost open `set_stmt` release the store its rebind copied out of
    /// ([`Self::release_aliased_prior`])?
    prior_released: bool,
    /// The joined rebind just lowered freed a promoted buffer ARGUMENT's displaced store with
    /// no entry witness (loft#2686): the census names that arm apart (`join-arg-bare`), a store
    /// effect the bytecode writer never takes.
    join_arg_bare: bool,
    /// `@FR-R-Transient`: this body's transient variables, when it is a twin or holds a site.
    tr: Option<Box<transient::TrFn>>,
    /// `@FR-H-KeepRoom`: vector wrappers just minted by `loft_database_room`, with their type,
    /// until a statement other than a binding of one of their fields follows: the zero of the
    /// vector field that comes next is the mint's own empty vector, and is not written.
    room_minted: std::collections::HashMap<u16, u16>,
    /// `@FR-R-SameRead`'s filed clause: the record the previous statement filed into a hash
    /// with one integer key — the hash's path, its type and the record's variable — handed to
    /// the next statement only (`filed_next`), whose lookup of that key may answer the record.
    filed: Option<(crate::opt::writes::PathKey, u16, u16)>,
    filed_next: Option<(crate::opt::writes::PathKey, u16, u16)>,
    /// `(R-TableHandle)`: the hash places whose keyed operations share a handle
    /// (`table_handle::places`), and the handle each has been declared as.
    table_places: std::collections::HashSet<crate::opt::writes::PathKey>,
    table_names: std::collections::HashMap<crate::opt::writes::PathKey, String>,
    /// The leaf being written as its dense self inside its widening (`value::vr_assign`).
    widening: Option<usize>,
    /// A value staged into a C temporary, by the temporary's name, with its kind: what a
    /// `Value::RawExpr` the writer built for a rewrite reads (`keyed::keyed_in_place`).
    raw: std::collections::HashMap<String, K>,
    /// Set by a text VALUE op (`@FR-R-TextBorrow`) for the one operand it reads at once: the
    /// generic `OpGetText` answers the field's bytes where the store holds them instead of a
    /// copy (`text_reads`).  Taken by the first `OpGetText` that sees it.
    field_view: bool,
    /// `@FR-R-DecodeView`: this body's part of the plan — a `__dv` twin's or a root's
    /// (`decode_view.rs`) — and the statement its lazy holder is writing as itself.
    dv: Option<decode_view::DvBody>,
    dv_bypass: usize,
    /// `@FR-R-DecodeView`'s structure clause: this body's positional mode (`decode_structure.rs`).
    ps: Option<decode_structure::PsBody>,
    /// `@FR-R-HandOver`'s rotate clause: in a `__nk` twin, the keep statement the body skips
    /// (by node address); at a rotate site, the callee whose next call goes to that twin.
    nk_skip: Option<usize>,
    /// `@FR-R-AppendTwin` — in an `__ap` twin, the return buffer (the caller's vector) and every
    /// local that views it; the statement-level call site's rewritten call, matched by callee
    /// and argument slice so its emission asks for the callee's twin; the eligibility memo.
    ap_buf: Option<u16>,
    ap_views: std::collections::HashSet<u16>,
    /// `@FR-R-AppendTwin`'s window clause: in an `__ap` twin that takes its caller's window
    /// (`loft_apw`), the element size; its buffer and every view of it are window paths.
    apw: Option<u32>,
    /// A loop window opened as a local copy of the caller's window, with the window it gives
    /// itself back to at the loop's exit.
    window_parents: std::collections::HashMap<String, String>,
    /// The loop windows whose prelude decided `pr_<window>`: did the vector have NO record
    /// when the loop began?  (`Self::window_record_flag`.)
    window_flags: std::collections::HashSet<String>,
    ap_site: Option<(u32, usize)>,
    ap_memo: std::collections::HashMap<u32, bool>,
    /// `@FR-R-AppendTwin`'s loop clause: the buffers a loop around their append sites holds
    /// ONE window for, and that window's name, innermost loop last.
    ap_loop_windows: Vec<(u16, String)>,
    /// `@FR-R-PushFill`'s text clause: the texts an enclosing loop holds a push window for —
    /// the variable, its C place and the window.
    text_windows: Vec<(u16, String, String)>,
    /// `@FR-R-Destination` — in a `__d` twin, the shape (its buffer is the caller's element,
    /// its scalar fields the locals `loft_ds<k>`); the call site's rewritten call, matched by
    /// callee and argument slice so its emission asks for the callee's twin.
    ds: Option<crate::lower::destination::Shape>,
    ds_site: Option<(u32, usize)>,
    nk_call: Option<u32>,
    /// `@FR-R-GuardedChain` — per guarded loop, the argument-slice addresses of its admitted
    /// chain operators, and the guard they branch on (`None` in the plain copy of an innermost
    /// loop, where every one is plain).
    plain_chains: Vec<(std::collections::HashSet<usize>, Option<String>)>,
    /// `@FR-R-Version` — a fast twin's leaf plan (`Assumption::Fast`), and per enclosing loop the
    /// facts of an innermost counted one (`None` for any other loop).
    vf: Option<std::rc::Rc<crate::opt::version::Leaf>>,
    versions: Vec<Option<version::VLoop>>,
    /// `@FR-R-GuardedChain`'s version clause: the `@FR-R-Version` flags the copy being written
    /// runs under, so each of their calls is the fast twin's, untested.
    versions_hold: Vec<String>,
    /// `@FR-R-Peel` — the constants the statements just before a loop gave its counters.
    peel_seeds: Vec<(u16, i64)>,
    /// `@FR-R-Base`'s counter clause: the vector whose length the statements just before a
    /// loop gave its range end (`end = len(v)`), and per enclosing such loop the counters
    /// proven inside the held vector (counter, header), and the locals that hold that
    /// vector's length for the loop (local, header): a wrapped counter's divisor.
    range_lens: Vec<peel::RangeLen>,
    in_range: Vec<(u16, String)>,
    in_range_lens: Vec<(u16, String)>,
    /// `n = len(v)` as the statement right before the `for` block being written (`v` by `n`).
    len_alias: Option<(u16, Value)>,
    /// `@FR-R-Base`'s grid clause: the facts `0 <= x < bound` that hold where the code is
    /// being written (a range counter, an enclosing test), and the integer locals bound in an
    /// enclosing block, by their expression.
    grid_facts: Vec<(u16, Value)>,
    grid_binds: Vec<(u16, Value)>,
    /// The values the statements just before a loop gave its range ends (`end = x`).
    range_ends: Vec<(u16, Value)>,
    set_once: Option<std::rc::Rc<std::collections::HashSet<u16>>>,
    /// `@FR-R-Base`'s counter clause, length-local form: the locals that hold a local vector's
    /// length for the rest of the function (`@FR-N-Index`'s `length_locals`), as (local, vector).
    length_locals: Option<std::rc::Rc<Vec<(u16, u16)>>>,
    /// `@FR-R-Base`'s guard clause: the index nodes a passed test keeps below their vector's
    /// length (`opt::below_len`), by address.
    guarded: Option<std::rc::Rc<std::collections::HashSet<usize>>>,
    /// `@FR-R-Transient`'s work clause: the `&text` parameter a `__wr` twin answers (its result
    /// is the caller's buffer), and the call a transient body sends to such a twin.
    work_ret: Option<u16>,
    wr_call: Option<usize>,
    /// `@FR-R-Cold`'s loft clause: whether this body may outline its cold exits, the arms it
    /// outlined (by node address, with the helper's name), and the variables only those arms
    /// use — which this body neither declares nor initialises, holds or frees.
    cold_on: bool,
    cold_arms: std::collections::HashMap<usize, (String, Value)>,
    undeclared: std::collections::HashSet<u16>,
    /// The helpers the plan made, written once the body has called them: (name, arm, the
    /// arm's own variables, the helper's parameter list, its shapes, whether a call was
    /// written).
    cold_pending: Vec<cold::Pending<'a>>,
    /// The guards written so far, which numbers each one's flag.
    chain_guards: u32,
    /// `@FR-R-RecPtr` — the record views whose address the enclosing blocks hold: the view,
    /// the address local and its store's lock flag, innermost last.
    rec_ptrs: Vec<(u16, String, String)>,
    /// `@FR-R-RecPtr`'s text clause — the addresses of `rec_ptrs` taken under the base clause
    /// (a held vector's element), the only ones that serve a text field read.
    text_ptrs: std::collections::HashSet<String>,
    /// A formatted value's work text written straight into the text it is appended to
    /// (`format_into_dest`): the work variable and the destination's C name.
    work_alias: Option<(u16, String)>,
    /// `@FR-R-SliceArg`: the wrapper variables of slices the call being emitted hands to `const`
    /// parameters — their `OpDatabase` takes a pooled carrier (`loft_slice_take`).
    slice_carriers: Vec<u16>,
    /// The record push headers each enclosing loop binds (`loft_ph`, `@FR-R-PushRec`): the
    /// path, the header, the element size and whether its pushes write through the record
    /// address it holds (`@FR-R-Push`'s sole-growth clause), innermost last.
    push_heads: Vec<Vec<(crate::opt::writes::PathKey, String, u32, bool)>>,
    /// The locals `(R-Place)` put in another record's store (`hoist::placed_locals`), for
    /// the store facts the loop verdict proves bases apart with.
    placed: std::collections::HashSet<u16>,
    /// The hosts of `placed` (`hoist::placed_hosts`): never a fresh store.
    hosts: std::collections::HashSet<u16>,
    /// `@FR-R-Alias`'s versioned clause: the variable pairs the loop copy being written may
    /// take as holding apart stores, tested at its entry.  Empty outside such a copy.
    assumed: Vec<(u16, u16)>,
    /// `@FR-R-Range` (`opt::range`, native's proof): this function's non-null and range facts,
    /// computed on first use.
    range_facts: Option<
        std::rc::Rc<(
            std::collections::HashMap<u16, bool>,
            crate::opt::range::Ranges,
        )>,
    >,
    /// Declarations beside the temporaries: the held vectors.
    decls: Vec<String>,
    /// `set_stmt` is assigning a tuple local this function owns: a call's tuple moving into it
    /// frees the old value's texts first (`assign`).
    frees_old_tuple: bool,
    /// Which variables a statement written so far has bound: a later `Set` is a rebind.
    bound: Vec<bool>,
    /// A generator's element shape (`body::generator`): its `yield`s and its `return` differ.
    gen_elem: Option<CType>,
    /// The `yield`s written so far, each a resume label.
    yields: u32,
    /// The source line the statements now being written come from (`Value::Line`), which a
    /// call records as its frame's site when the unit keeps frames (`Cx::frames`).
    cur_line: u32,
    /// `@FR-E-Report` — the source position of the innermost fault-prone construct being
    /// written (`Value::Span`): the file (a C string literal) and line a fault there reports
    /// at, as the interpreter's pc→span table answers it.
    span_site: Option<(String, u32)>,
    /// The loft line the statements being written belong to (`Cx::source_lines`), 0 before
    /// the first; each C line is marked with it, and its file (a C string literal).
    marked_line: u32,
    marked_file: String,
    /// `LOFT_C_WHERE` reported this function's refusal already.
    where_told: bool,
    /// `@FR-R-RetAdopt` — the result local that IS the hidden return buffer
    /// (`opt::ret_adopt::ret_adopt`, the analysis the Rust generator reads): it builds in
    /// the caller's buffer, its witness store is never minted, and the delivery copy at the
    /// exit has nothing to move.  `LOFT_NO_RETBUF_ADOPT=1` keeps the copies.
    adopt: Option<crate::opt::ret_adopt::RetAdopt>,
    /// Inside an adopted function's `one_buffer_vec_copy` delivery block.
    in_delivery: u32,
    /// `@FR-R-PushFill`'s window clause — the push windows the enclosing counted loops hold:
    /// each path, its `loft_win`, the `loft_ref` the vector operand was read into, and the
    /// element width.
    windows: Vec<(crate::opt::writes::PathKey, String, String, u32)>,
    /// `@FR-R-TextBorrow` (`opt::text_borrow::borrowed_text_walks`, the analysis native reads): the
    /// text locals a walk binds to an element it only READS, under a loop that writes no store —
    /// each a `loft_str` view of the element, as a text parameter is, never a copy.
    borrowed: Vec<bool>,
    /// The borrowed text locals every bind of which is a literal: a view of bytes nothing
    /// rewrites, which `@FR-E-Left`'s operand rule reads in place (`may_write_var`).
    literal_views: std::collections::HashSet<u16>,
    /// `@FR-R-TextBorrow`'s tested clause: the borrowed locals that view a parameter's text only
    /// while each root parameter's store is not the return buffer's, with those roots.
    tested: std::collections::HashMap<u16, Vec<u16>>,
    /// `@FR-R-SliceBorrow`: how many of the borrowed locals are a value slice of a text
    /// parameter (counted by the census beside `R-TextBorrow`, as native counts them).
    slice_borrows: usize,
    /// `@FR-R-CharWalk` (`opt::char_walk::char_walks`, which the interpreter and native read):
    /// this function's `for c in t` walks by loop scope — their step takes an ASCII byte without
    /// decoding it, and their null test is asked once where the loop never writes `t`.
    /// `LOFT_NO_CHAR_WALK=1` writes every step as the lowering gives it.
    char_walks: std::collections::BTreeMap<u16, crate::opt::char_walk::CharWalk>,
    /// `@FR-R-LazySplit` (`hoist::lazy_splits`, native's analysis): the hidden vectors of
    /// `for piece in t.split(c)` loops, by variable — each walked as a `loft_ls` over the text,
    /// the vector never built.  `LOFT_NO_LAZY_SPLIT=1` builds them, as on native.
    lazy: std::collections::BTreeMap<u16, crate::opt::lazy_split::LazySplit>,
    /// `@FR-R-SplitTable` (`hoist::split_tables`): each bound split's local, as a `loft_stab`
    /// `st<var>` declared up front; the walks' hidden vectors map to their table.
    split_tabs: std::collections::BTreeMap<u16, crate::opt::text_borrow::SplitTable>,
    tab_alias: std::collections::BTreeMap<u16, u16>,
    /// `@FR-R-Apart` instance 4: this body's apart records of record vectors and their push
    /// groups' elements, or its `__apr` twin's parameter (`apart.rs`), and the program's plan.
    apr: crate::lower::apart_records::RecRoles,
    apr_plan: Option<std::rc::Rc<crate::lower::apart_records::RecPlan>>,
    /// `@FR-R-Apart` instance 3: this body's apart `vector<float>` locals and their companions.
    apv: crate::lower::apart_vector::VecRoles,
    /// `@FR-R-Apart` instance 2: this body's apart and dead records of fixed-length float
    /// vectors (its twin's, or its region's), whether it is an `__apv` twin, the program's plan
    /// and the function's return buffer (`apart_value.rs`).
    av: crate::lower::apart_value::Roles,
    av_twin: bool,
    av_plan: Option<std::rc::Rc<crate::lower::apart_value::ApartPlan>>,
    av_rb: Option<u16>,
    /// `@FR-R-FileHold` (`lower::file_hold::held_file`, native's gate): the files the enclosing
    /// loops read through a held cursor, each with its `loft_fcur` and the index in `loops` of
    /// the loop that holds it.
    file_holds: Vec<(u16, String, usize)>,
    /// `parallel { … }` (`@FR-C-Arms`, `parallel.rs`): the arms this body runs on threads, each
    /// a function of its own written once the body's declarations are known.
    arm_fns: Vec<parallel::ArmFn>,
    /// Each parameter's declaration as the function's C signature spells it, by variable: what
    /// an arm that reads one declares it as (`param_decls`).
    param_decls: std::collections::HashMap<u16, String>,
}

/// A counted loop a push window is opened for (`FnWriter::window_loop`): the pushed path,
/// its vector operand, the range that counts its passes and the pushes one pass runs at most.
struct WindowLoop<'b> {
    path: crate::opt::writes::PathKey,
    vector: std::borrow::Cow<'b, Value>,
    hi: &'b Value,
    index_var: u16,
    next_var: Option<u16>,
    inclusive: bool,
    pushes: u32,
    size: u32,
}

/// The borrowed text locals of `code` that only ever hold a literal: every `Set` of each binds
/// a text literal.
fn literal_views(code: &Value, borrowed: &[bool]) -> std::collections::HashSet<u16> {
    let mut lit = std::collections::HashSet::new();
    let mut other = std::collections::HashSet::new();
    code.walk(&mut |n| {
        if let Value::Set(x, v) = n
            && borrowed.get(*x as usize).copied().unwrap_or(false)
        {
            if matches!(v.unspan(), Value::Text(_)) {
                lit.insert(*x);
            } else {
                other.insert(*x);
            }
        }
    });
    lit.retain(|x| !other.contains(x));
    lit
}

/// `@FR-R-TextBorrow` — the text locals of function `d` the C holds as a `loft_str` view rather
/// than an owned copy: the walk variables `opt::text_borrow::borrowed_text_walks` admits and the
/// plain borrows of `hoist::borrowed_store_texts`, its `?` temps included (its run-time-tested and work-text clauses need
/// emitter support the C does not have, so they keep their copies).  A local is kept only when
/// EVERY bind of it is a shape the view form writes without a temporary — another borrowed
/// local or a text parameter, a literal, a text field read, a block ending in one — so
/// admitting it never turns a carried program into a refused one.
/// `LOFT_NO_TEXT_BORROW=1` keeps every copy, as on native.  The third answer is the
/// `@FR-R-SliceBorrow` candidates (a value slice of a text parameter), for the census.
fn borrowed_texts(
    cx: &Cx,
    d: u32,
) -> (
    Vec<bool>,
    std::collections::HashMap<u16, Vec<u16>>,
    std::collections::HashSet<u16>,
) {
    let def_body = cx.data.body(d);
    let vars = def_body.variables();
    let n = vars.count() as usize;
    let mut b = vec![false; n];
    if std::env::var("LOFT_NO_TEXT_BORROW").is_ok_and(|v| v != "0") {
        return (
            b,
            std::collections::HashMap::new(),
            std::collections::HashSet::new(),
        );
    }
    // As native's setup: the lazy splits' and the split tables' walks need no store
    // condition — their pieces are slices of a text — and a `?` discharge of a table's
    // element borrows the piece too.
    let tables = if cx.switches.split_table_disabled {
        std::collections::BTreeMap::new()
    } else {
        crate::opt::hoist::split_tables(cx.data, d)
    };
    let lazy = if std::env::var("LOFT_NO_LAZY_SPLIT").is_ok_and(|v| v != "0") {
        std::collections::BTreeMap::new()
    } else {
        crate::opt::lazy_split::lazy_splits(cx.data, d)
    };
    let sliced: std::collections::BTreeSet<u16> = lazy
        .keys()
        .copied()
        .chain(tables.values().flat_map(|t| t.aliases.iter().copied()))
        .collect();
    let mut walks = crate::opt::text_borrow::borrowed_text_walks(cx.data, d, &sliced, &tables);
    walks.extend(crate::opt::hoist::borrowed_discharge_temps(
        cx.data, d, &tables,
    ));
    // `@FR-R-SliceBorrow` rides on the same analysis: a value slice of a text parameter.
    let versioned = versioned_walks(cx, d, &sliced, &tables);
    let already = with_versioned(&walks, &versioned);
    let store = crate::opt::store_text_borrow::borrowed_store_texts(cx.data, d, &already, true);
    // Every variable the clause admits — the `?` / `??` temps it borrows a parameter's text
    // for as well as its statement-bound locals, as native's `walks.extend(store.borrows)`.
    let plain = store
        .borrows
        .keys()
        .filter(|v| !store.tested.contains_key(v) && !store.work.contains(v))
        .copied();
    // The format clause: a local bound only to literals and to format strings whose work text
    // is the format's own (`store.work`) views that work text, which only another run of the
    // same format rewrites — and that run binds the local again.  The call clause keeps its
    // copy: its view would be of the callee's answer.
    let work: std::collections::HashSet<u16> =
        if crate::env_once!(std::env::var("LOFT_NO_C_WORK_BORROW").is_ok_and(|v| v != "0")) {
            std::collections::HashSet::new()
        } else {
            store.work.clone()
        };
    let tested = tested_locals(cx, d, &store, versioned);
    for v in walks
        .keys()
        .copied()
        .chain(plain)
        .chain(work.iter().copied())
        .chain(tested.keys().copied())
    {
        let i = v as usize;
        if i < n
            && !vars.is_argument(v)
            && matches!(vars.tp(v).base(), crate::data::Type::Text(_))
            && !matches!(vars.tp(v).base(), crate::data::Type::RefVar(_))
        {
            b[i] = true;
        }
    }
    // Every bind of a candidate, gathered once.
    let mut binds: Vec<(u16, &Value)> = Vec::new();
    def_body.code().any_node(&mut |node| {
        if let Value::Set(v, x) = node
            && b.get(*v as usize).copied().unwrap_or(false)
        {
            binds.push((*v, x));
        }
        false
    });
    loop {
        let mut dropped = false;
        for (v, x) in &binds {
            if b[*v as usize]
                && !view_bind(cx, vars, &b, x)
                && !(work.contains(v) && work_view_bind(vars, &b, x))
            {
                b[*v as usize] = false;
                dropped = true;
            }
        }
        if !dropped {
            let tested = tested
                .into_iter()
                .filter(|(v, _)| b.get(*v as usize).copied().unwrap_or(false))
                .collect();
            return (b, tested, store.slices);
        }
    }
}

/// `@FR-R-TextBorrow`'s tested clause for the C: a local whose scope also writes the return
/// buffer borrows while each root parameter's store is not the buffer's, tested at its bind,
/// and copies into a text of its own (`loft_own<v>`) otherwise — with each versioned walk
/// (`versioned_walks`) beside them, tested on its parameter.  `LOFT_NO_C_TESTED_BORROW=1`
/// keeps the copy.
fn tested_locals(
    cx: &Cx,
    d: u32,
    store: &crate::opt::store_text_borrow::StoreTextBorrows,
    versioned: std::collections::HashMap<u16, u16>,
) -> std::collections::HashMap<u16, Vec<u16>> {
    let mut tested: std::collections::HashMap<u16, Vec<u16>> =
        if crate::env_once!(std::env::var("LOFT_NO_C_TESTED_BORROW").is_ok_and(|v| v != "0"))
            || crate::opt::hoist::retbuf_var(cx.data, d).is_none()
        {
            std::collections::HashMap::new()
        } else {
            store
                .tested
                .iter()
                .filter(|(v, _)| !store.work.contains(v))
                .map(|(v, r)| (*v, r.clone()))
                .collect()
        };
    tested.extend(versioned.into_iter().map(|(p, r)| (p, vec![r])));
    tested
}

/// The walks the store clauses see: `walks`, and each versioned walk (`versioned_walks`) beside
/// them — it borrows its element too, on a run-time test, so a slice of it is a source
/// (`@FR-R-SliceBorrow`'s walk clause).
fn with_versioned(
    walks: &std::collections::HashMap<u16, crate::opt::text_borrow::TextBorrow>,
    versioned: &std::collections::HashMap<u16, u16>,
) -> std::collections::HashMap<u16, crate::opt::text_borrow::TextBorrow> {
    let mut already = walks.clone();
    already.extend(
        versioned
            .keys()
            .map(|&p| (p, crate::opt::text_borrow::TextBorrow { read: None })),
    );
    already
}

/// `@FR-R-TextBorrow`'s versioned clause for the C: a walk declined only for writing the return
/// buffer or stores the frame minted borrows its element on the tested clause's run-time test —
/// its parameter's store is not the buffer's — and copies into `loft_own<v>` when it is
/// (`opt::text_borrow::versioned_text_walks`).  The test is `@FR-R-Alias`'s versioned copy's,
/// made at each bind, so `LOFT_NO_DISTINCT_VERSION=1` keeps the copy, as
/// `LOFT_NO_C_TESTED_BORROW=1` does for every tested bind.  Answers each walk variable with
/// its parameter; the store clauses also see these walks as walks, so a slice of one borrows
/// (`@FR-R-SliceBorrow`'s walk clause).
fn versioned_walks(
    cx: &Cx,
    d: u32,
    sliced: &std::collections::BTreeSet<u16>,
    tables: &std::collections::BTreeMap<u16, crate::opt::text_borrow::SplitTable>,
) -> std::collections::HashMap<u16, u16> {
    if cx.switches.distinct_version_disabled
        || crate::env_once!(std::env::var("LOFT_NO_C_TESTED_BORROW").is_ok_and(|v| v != "0"))
        || crate::opt::hoist::retbuf_var(cx.data, d).is_none()
    {
        return std::collections::HashMap::new();
    }
    crate::opt::text_borrow::versioned_text_walks(cx.data, d, sliced, tables)
}

/// `LOFT_TRACE_TEXTS=1` — what the text analyses a body is set up with decided for function
/// `d` (`FnWriter::new`): one line on standard error, `[texts]<TAB>function<TAB>` then
/// `borrowed=`, `literal=`, `tested=` (each `v:root+root`), `slices=`, `lazy=` (each
/// `v:separator's code point:dead buffer or -`), `tabs=` (each
/// `v:code point:dead buffer or -:alias+alias`), every list sorted by variable number and
/// comma separated.  A layer of the loft-written generator's comparison (12-c-generator.md
/// § The layers beside the unit).
pub(crate) fn trace_texts(cx: &Cx, d: u32) {
    if !crate::env_once!(std::env::var("LOFT_TRACE_TEXTS").is_ok_and(|v| v != "0")) {
        return;
    }
    let def = cx.data.def(d);
    let def_body = cx.data.body(d);
    let (borrowed, tested, slices) = borrowed_texts(cx, d);
    let literal = literal_views(def_body.code(), &borrowed);
    let list = |it: Vec<u16>| {
        let mut it = it;
        it.sort_unstable();
        it.iter().map(u16::to_string).collect::<Vec<_>>().join(",")
    };
    let b: Vec<u16> = (0..borrowed.len())
        .filter(|v| borrowed[*v])
        .map(|v| v as u16)
        .collect();
    let mut t: Vec<(u16, Vec<u16>)> = tested.into_iter().collect();
    t.sort();
    let t: Vec<String> = t
        .iter()
        .map(|(v, r)| {
            let roots: Vec<String> = r.iter().map(u16::to_string).collect();
            format!("{v}:{}", roots.join("+"))
        })
        .collect();
    let dead = |b: Option<u16>| b.map_or("-".to_string(), |b| b.to_string());
    let lazy = if std::env::var("LOFT_NO_LAZY_SPLIT").is_ok_and(|v| v != "0") {
        std::collections::BTreeMap::new()
    } else {
        crate::opt::lazy_split::lazy_splits(cx.data, d)
    };
    let lazy: Vec<String> = lazy
        .iter()
        .map(|(v, l)| format!("{v}:{}:{}", l.separator as u32, dead(l.dead_buf)))
        .collect();
    let tabs = if cx.switches.split_table_disabled {
        std::collections::BTreeMap::new()
    } else {
        crate::opt::hoist::split_tables(cx.data, d)
    };
    let tabs: Vec<String> = tabs
        .iter()
        .map(|(v, t)| {
            let aliases: Vec<String> = t.aliases.iter().map(u16::to_string).collect();
            format!(
                "{v}:{}:{}:{}",
                t.separator as u32,
                dead(t.dead_buf),
                aliases.join("+")
            )
        })
        .collect();
    eprintln!(
        "[texts]\t{}\tborrowed={}\tliteral={}\ttested={}\tslices={}\tlazy={}\ttabs={}",
        def.name(),
        list(b),
        list(literal.into_iter().collect()),
        t.join(","),
        list(slices.into_iter().collect()),
        lazy.join(","),
        tabs.join(",")
    );
}

/// `@FR-R-TextBorrow`'s format clause (C): a bind of a work-text borrower that is a format
/// block ending in its work text, a frame-local text the view reads in place.
fn work_view_bind(vars: &Function, borrowed: &[bool], x: &Value) -> bool {
    let Value::Block(bl) = x.unspan() else {
        return false;
    };
    let last = bl
        .operators
        .iter()
        .rev()
        .find(|o| !matches!(o.unspan(), Value::Line(_)));
    let Some(Value::Var(w)) = last.map(Value::unspan) else {
        return false;
    };
    (*w as usize) < borrowed.len()
        && !borrowed[*w as usize]
        && !vars.is_argument(*w)
        && matches!(vars.tp(*w).base(), crate::data::Type::Text(_))
}

/// Is `x` a text the view form of a borrowed bind writes with no temporary (`borrowed_texts`)?
/// `@FR-R-RecPtr`'s apart-call clause (C): the statements after a view's binding at `at`, each
/// call to a loft function that cannot reach the view's store replaced by its arguments — a
/// callee reaches only the stores its arguments name, so where every store-naming variable
/// those mention is proven apart from `r`'s (`StoreFacts::distinct`) and `r` is not one of
/// them, nothing the call runs grows or frees `r`'s store, and the arguments stay to be judged
/// themselves.  A scalar field read in an argument passes a number, not its record's store.  A
/// release (`OpFreeRef`, `OpFreeRefIfDistinct`) of a store apart from `r`'s is dropped the same
/// way: it frees nothing `r` names.  A helper appending to another collection
/// (`put(stack, sp, op.a)`) then no longer costs the loop's record views their address.
/// `LOFT_NO_APART_CALL=1` keeps every call.
fn apart_calls(
    data: &crate::data::Data,
    facts: Option<&crate::opt::push_window::StoreFacts>,
    r: u16,
    ops: &[Value],
    at: usize,
) -> Vec<Value> {
    let Some(facts) = facts
        .filter(|_| !crate::env_once!(std::env::var("LOFT_NO_APART_CALL").is_ok_and(|v| v != "0")))
    else {
        return ops.to_vec();
    };
    let vars = facts.vars;
    let names_store = |v: u16| {
        (v as usize) < vars.var_count()
            && (crate::data::is_dbref(vars.tp(v).base())
                || matches!(vars.tp(v).base(), crate::data::Type::RefVar(_)))
    };
    let var_apart = |v: u16| v != r && (!names_store(v) || facts.distinct(r, v));
    let apart = |args: &[Value]| args.iter().all(|a| mentions_apart(a, data, &var_apart));
    ops.iter()
        .enumerate()
        .map(|(i, op)| {
            let mut o = op.clone();
            if i > at {
                o.map_nodes(&mut |n| {
                    if let Value::Call(g, args) = n
                        && (*g as usize) < data.definitions.len()
                        && apart(args)
                    {
                        let def = data.def(*g);
                        if !data.is_native_callee(*g) && !def.name().starts_with("Op") {
                            *n = Value::Insert(std::mem::take(args));
                        } else if matches!(def.name(), "OpFreeRef" | "OpFreeRefIfDistinct") {
                            // A release in a store apart from `r`'s frees nothing `r` names.
                            *n = Value::Null;
                        }
                    }
                });
            }
            o
        })
        .collect()
}

/// Does every store-naming variable `x` mentions pass `ok`?  A scalar field read of any record —
/// `op.a` handed to a helper — passes a number, not its store, so its record is not judged.
pub(super) fn mentions_apart(
    x: &Value,
    data: &crate::data::Data,
    ok: &dyn Fn(u16) -> bool,
) -> bool {
    match x.unspan() {
        Value::Var(v) => ok(*v),
        Value::Call(g, a)
            if (*g as usize) < data.definitions.len()
                && crate::opt::loop_records::SCALAR_GETTERS.contains(&data.def(*g).name())
                && matches!(a.first().map(Value::unspan), Some(Value::Var(_))) =>
        {
            a[1..].iter().all(|y| mentions_apart(y, data, ok))
        }
        other => {
            let mut all = true;
            other.for_each_child(&mut |c| all &= mentions_apart(c, data, ok));
            all
        }
    }
}

/// Per variable of `d`: whether it is a value-record parameter passed by pointer
/// (`Cx::vr_ptr_params`).
fn vr_ptr_flags(cx: &Cx, d: u32) -> Vec<bool> {
    let vars = cx.data.body(d).variables();
    let args = vars.arguments();
    let mut p = vec![false; vars.count() as usize];
    for &i in cx.vr_ptr_params(d).iter() {
        if let Some(&a) = args.get(i) {
            p[a as usize] = true;
        }
    }
    p
}

fn view_bind(cx: &Cx, vars: &Function, borrowed: &[bool], x: &Value) -> bool {
    match x.unspan() {
        Value::Block(bl) => bl
            .operators
            .iter()
            .rev()
            .find(|o| !matches!(o.unspan(), Value::Line(_)))
            .is_some_and(|last| view_bind(cx, vars, borrowed, last)),
        Value::Var(w) => {
            borrowed.get(*w as usize).copied().unwrap_or(false)
                || (vars.is_argument(*w)
                    && matches!(vars.tp(*w).base(), crate::data::Type::Text(_))
                    && !matches!(vars.tp(*w).base(), crate::data::Type::RefVar(_)))
        }
        Value::Text(_) => true,
        // `@FR-R-SliceBorrow`: a substring of a VARIABLE that is itself a view — a text
        // parameter or a borrowed local — is `loft_text_sub` over that view, a view of the same
        // bytes with no temporary between.  A substring of any other expression is left out:
        // the C may copy its source into a statement temporary first, which a view would
        // outlive (three corpus programs did).
        // Its bounds must be plain integer arithmetic too: a bound that calls a function or
        // reads a text (`len(marker)`) can queue a statement temporary of its own.
        Value::Call(d, args) if cx.data.def(*d).name() == "OpGetTextSub" => {
            matches!(args.first().map(Value::unspan), Some(Value::Var(_)))
                && view_bind(cx, vars, borrowed, &args[0])
                && args[1..].iter().all(|b| {
                    !b.any_node(&mut |n| {
                        matches!(n, Value::Call(g, _) if {
                            let name = cx.data.def(*g).name();
                            !name.starts_with("Op") || name.contains("Text")
                        })
                    })
                })
        }
        Value::Call(d, _) => cx.data.def(*d).name() == "OpGetText",
        _ => false,
    }
}

impl<'a> FnWriter<'a> {
    #[expect(clippy::too_many_lines)]
    pub(crate) fn new(cx: &'a Cx<'a>, d: u32, shapes: Vec<CType>, ret: CType) -> FnWriter<'a> {
        let def = cx.data.def(d);
        let def_body = cx.data.body(d);
        let (borrowed, tested, slices) = borrowed_texts(cx, d);
        let slice_borrows = slices
            .iter()
            .filter(|v| borrowed.get(**v as usize).copied().unwrap_or(false))
            .count();
        let mut w = FnWriter {
            cx,
            d,
            vars: def_body.variables(),
            code: def_body.code(),
            shapes,
            params: {
                let vars = def_body.variables();
                let mut p = vec![false; vars.count() as usize];
                for a in vars.arguments() {
                    p[a as usize] = true;
                }
                p
            },
            links: (0..def_body.variables().count())
                .map(|v| {
                    matches!(
                        def_body.variables().tp(v).base(),
                        crate::data::Type::RefVar(_)
                    )
                })
                .collect(),
            vr_ptr: vr_ptr_flags(cx, d),
            dc: deferred::DeferredCopies::default(),
            lr: loop_record::LoopRecordPort::of(cx, d),
            callref_buf: None,
            // A store instance's text parameter (`n_app@st1`, `parser/store_text.rs`) is a
            // store link: the IR reads and writes it as the field it names.
            store_links: Vec::new(),
            rooms: Vec::new(),
            in_store: Vec::new(),
            room_size: String::new(),
            ret,
            body: String::new(),
            temps: Vec::new(),
            verify_temps: std::collections::HashSet::new(),
            scratch: std::collections::HashSet::new(),
            step_pairs: None,
            step_flags: std::collections::HashMap::new(),
            stmt_seq: 0,
            step_at: None,
            pending: Vec::new(),
            pending_work: Vec::new(),
            loops: Vec::new(),
            labels: 0,
            headers: Vec::new(),
            loop_calls: Vec::new(),
            straight_loops: Vec::new(),
            grown_headers: std::collections::HashSet::new(),
            pending_grown: Vec::new(),
            kh_passed: std::collections::HashSet::new(),
            nn_seed: Vec::new(),
            rg_seed: crate::opt::range::Ranges::default(),
            range_override: Vec::new(),
            in_range_copy: false,
            push_heads: Vec::new(),
            slice_carriers: Vec::new(),
            vr: value::VrFn::of(cx, d).map(Box::new),
            bind_arm: Vec::new(),
            prior_released: false,
            join_arg_bare: false,
            tr: None,
            room_minted: std::collections::HashMap::new(),
            filed: None,
            filed_next: None,
            // A generator's resume body is assembled from its frame fields: a handle declared
            // in `decls` would never be written there (`generator.rs`), so it takes none.
            table_places: if matches!(def.returned().base(), crate::data::Type::Iterator(..)) {
                std::collections::HashSet::new()
            } else {
                table_handle::places(cx, def_body.code())
            },
            table_names: std::collections::HashMap::new(),
            widening: None,
            raw: std::collections::HashMap::new(),
            field_view: false,
            dv: None,
            dv_bypass: 0,
            ps: None,
            nk_skip: None,
            ap_buf: None,
            ap_views: std::collections::HashSet::new(),
            apw: None,
            window_parents: std::collections::HashMap::new(),
            window_flags: std::collections::HashSet::new(),
            ap_site: None,
            ap_memo: std::collections::HashMap::new(),
            ap_loop_windows: Vec::new(),
            text_windows: Vec::new(),
            ds: None,
            ds_site: None,
            nk_call: None,
            plain_chains: Vec::new(),
            vf: None,
            versions: Vec::new(),
            versions_hold: Vec::new(),
            peel_seeds: Vec::new(),
            range_lens: Vec::new(),
            in_range: Vec::new(),
            in_range_lens: Vec::new(),
            len_alias: None,
            grid_facts: Vec::new(),
            grid_binds: Vec::new(),
            range_ends: Vec::new(),
            set_once: None,
            length_locals: None,
            guarded: None,
            work_ret: None,
            wr_call: None,
            cold_on: false,
            cold_arms: std::collections::HashMap::new(),
            undeclared: unused_texts(def_body)
                .into_iter()
                .chain(cx.c_unwritten(d))
                .collect(),
            cold_pending: Vec::new(),
            chain_guards: 0,
            rec_ptrs: Vec::new(),
            text_ptrs: std::collections::HashSet::new(),
            work_alias: None,
            scalars: Vec::new(),
            invariants: Vec::new(),
            hoisted_memos: std::collections::HashSet::new(),
            sticky: Vec::new(),
            sticky_temps: Vec::new(),
            placed: crate::opt::hoist::placed_locals(def_body.code(), cx.data),
            hosts: crate::opt::hoist::placed_hosts(def_body.code(), cx.data),
            assumed: Vec::new(),
            range_facts: None,
            cur_line: 0,
            span_site: None,
            marked_line: 0,
            marked_file: String::new(),
            where_told: false,
            adopt: if std::env::var("LOFT_NO_RETBUF_ADOPT").is_ok_and(|v| v != "0") {
                None
            } else {
                crate::opt::ret_adopt::ret_adopt(cx.data, d)
            },
            in_delivery: 0,
            windows: Vec::new(),
            file_holds: Vec::new(),
            literal_views: literal_views(def_body.code(), &borrowed),
            borrowed,
            tested,
            slice_borrows,
            lazy: if std::env::var("LOFT_NO_LAZY_SPLIT").is_ok_and(|v| v != "0") {
                std::collections::BTreeMap::new()
            } else {
                crate::opt::lazy_split::lazy_splits(cx.data, d)
            },
            split_tabs: if cx.switches.split_table_disabled {
                std::collections::BTreeMap::new()
            } else {
                crate::opt::hoist::split_tables(cx.data, d)
            },
            tab_alias: std::collections::BTreeMap::new(),
            char_walks: if std::env::var("LOFT_NO_CHAR_WALK").is_ok_and(|v| v != "0") {
                std::collections::BTreeMap::new()
            } else {
                crate::opt::char_walk::char_walks(cx.data, d)
            },
            apr: crate::lower::apart_records::RecRoles::default(),
            apr_plan: None,
            apv: crate::lower::apart_vector::VecRoles::default(),
            av: crate::lower::apart_value::Roles::default(),
            av_twin: false,
            av_plan: None,
            av_rb: None,
            decls: Vec::new(),
            frees_old_tuple: false,
            // A parameter arrives bound: its first `Set` is a rebind.
            bound: {
                let vars = def_body.variables();
                let mut b = vec![false; vars.count() as usize];
                for a in vars.arguments() {
                    b[a as usize] = true;
                }
                b
            },
            gen_elem: None,
            yields: 0,
            arm_fns: Vec::new(),
            param_decls: std::collections::HashMap::new(),
        };
        w.link_places(&[]);
        cx.facts.borrow_mut().enter_fn(cx.data, d);
        crate::opt::range::enter_home(cx.data, d);
        w
    }
}

/// The text locals of `def` nothing uses: never placed in a scope by the scope pass and never
/// named in the body (a text is named only by `Var` and `Set`; the other carriers of a
/// variable number are a tuple's, a function value's and an iterator's).  A shipped build
/// leaves such a local behind for each assertion it strips (`@FR-E-Assert`, @C202): the work text
/// its condition or message was formatted into.  Declared, held and freed, it is a cost with
/// nothing to show for it, so it is not declared at all.
fn unused_texts(def_body: &crate::data::Body) -> std::collections::HashSet<u16> {
    let vars = def_body.variables();
    let mut named = std::collections::HashSet::new();
    def_body.code().walk(&mut |n| {
        if let Value::Var(x) | Value::Set(x, _) = n {
            named.insert(*x);
        }
    });
    (0..vars.count())
        .filter(|&v| {
            !vars.is_argument(v)
                && vars.scope(v) == u16::MAX
                && matches!(vars.tp(v).base(), crate::data::Type::Text(_))
                && !named.contains(&v)
        })
        .collect()
}

/// How many of a call's arguments a call through a function value of parameter types
/// `params` hands its target: the visible parameters, then a `&boolean` flag for each one the
/// type writes `#break` (`@FR-I-Break`).  The arguments after them — the hidden `&text` work
/// buffers the IR mints for the widest function of the signature — are not written.
fn call_ref_kept(params: &[crate::data::Type]) -> usize {
    params.len() + params.iter().filter(|p| p.declares_break()).count()
}

/// `@FR-R-WorkBuffer`'s function-value clause, on `--native`: the work texts of `def` that
/// exist only for the hidden tail of its calls through a function value: every mention is in an argument after [`call_ref_kept`], a clear to `""`, or an
/// `OpFreeText`.  The C call hands only the kept arguments, so such a text is never read and
/// is not declared, held, cleared or parked — the `undeclared` path [`unused_texts`] takes.
/// Its count follows the widest function of the signature in the whole program
/// (`Data::fnref_text_buffers`), so leaving it out also keeps a file's C the same whether it is
/// built alone or with the whole program (@PLN249 Q14).  A tail that holds a call through a
/// function value of its own declines the function.  `LOFT_NO_FNREF_TEXT_DROP=1` writes them.
pub(crate) fn fnref_only_texts(
    def_body: &crate::data::Body,
    data: &crate::data::Data,
) -> std::collections::HashSet<u16> {
    use std::collections::HashMap;
    if crate::env_once!(std::env::var("LOFT_NO_FNREF_TEXT_DROP").is_ok_and(|v| v != "0")) {
        return std::collections::HashSet::new();
    }
    let vars = def_body.variables();
    // Every mention, the inert ones (a clear, a free) and the ones in a dropped tail.
    let count = |n: &Value, all: &mut HashMap<u16, usize>, inert: &mut HashMap<u16, usize>| {
        n.walk(&mut |m| {
            match m {
                Value::Var(x) => *all.entry(*x).or_default() += 1,
                Value::Set(x, val) => {
                    *all.entry(*x).or_default() += 1;
                    if matches!(val.unspan(), Value::Text(t) if t.is_empty()) {
                        *inert.entry(*x).or_default() += 1;
                    }
                }
                _ => {}
            }
            if let Some(w) = cold::text_free(m, data) {
                *inert.entry(w).or_default() += 1;
            }
        });
    };
    let mut all = HashMap::new();
    let mut inert = HashMap::new();
    count(def_body.code(), &mut all, &mut inert);
    let mut tails: Vec<&Value> = Vec::new();
    def_body.code().walk(&mut |n| {
        if let Value::CallRef(fv, args) = n
            && let crate::data::Type::Function(params, ..) = vars.tp(*fv).base()
        {
            tails.extend(args.iter().skip(call_ref_kept(params)));
        }
    });
    let mut in_tail = HashMap::new();
    let mut inert_in_tail = HashMap::new();
    let mut nested = false;
    for t in &tails {
        count(t, &mut in_tail, &mut inert_in_tail);
        t.walk(&mut |n| nested |= matches!(n, Value::CallRef(..)));
    }
    if nested {
        return std::collections::HashSet::new();
    }
    in_tail
        .iter()
        .filter(|&(&v, &tail)| {
            let outside_inert =
                inert.get(&v).copied().unwrap_or(0) - inert_in_tail.get(&v).copied().unwrap_or(0);
            !vars.is_argument(v)
                && vars.name(v).starts_with("__work")
                && matches!(vars.tp(v).base(), crate::data::Type::Text(_))
                && all.get(&v).copied().unwrap_or(0) == tail + outside_inert
        })
        .map(|(&v, _)| v)
        .collect()
}

impl Drop for FnWriter<'_> {
    fn drop(&mut self) {
        self.cx.facts.borrow_mut().leave_fn();
        crate::opt::range::leave_home(self.cx.data);
    }
}

impl FnWriter<'_> {
    /// The parameters' declarations as the signature spells them (`param_decls`).
    pub(crate) fn param_decls(mut self, decls: std::collections::HashMap<u16, String>) -> Self {
        self.param_decls = decls;
        self
    }

    /// loft#1254 — a stub with an empty body answers its type's default (`Data::to_default`),
    /// a handle-carried result the null reference, as the bytecode writer's stub path does;
    /// `None` for any other body, or a type with no default.
    fn empty_stub_default(&self) -> Option<Value> {
        use crate::data::Type;
        if !matches!(self.code, Value::Block(b) if b.operators.is_empty()) {
            return None;
        }
        let data = self.cx.data;
        let ret = data.def(self.d).returned();
        if data.has_default(ret).is_err() {
            return None;
        }
        Some(
            if matches!(
                ret.base(),
                Type::Reference(..)
                    | Type::Vector(..)
                    | Type::Sorted(..)
                    | Type::Index(..)
                    | Type::Hash(..)
                    | Type::Radix(..)
                    | Type::Trie(..)
                    | Type::Enum(_, true, _)
            ) {
                Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new())
            } else {
                crate::data::to_default(ret, data)
            },
        )
    }

    /// This is the place twin for `mask` (`spell_twin`): each `&` parameter whose bit is set is
    /// a store link — a `loft_ref` to the place — as a `&` local bound to a field is.
    pub(crate) fn places(mut self, mask: u64) -> Self {
        if mask != 0 {
            let args = self.vars.arguments();
            let handed = (0..64).filter(|i| mask >> i & 1 != 0);
            self.link_places(
                &handed
                    .filter_map(|i| args.get(i).copied())
                    .collect::<Vec<_>>(),
            );
        }
        self
    }

    /// Which `&` variables are places in a store, where the parameters `handed` are: a store
    /// instance's text parameter (`n_app@st1`, `parser/store_text.rs`), which the IR reads and
    /// writes as the field it names, and each link that names places only, a variable in its
    /// room among them.
    fn link_places(&mut self, handed: &[u16]) {
        let (cx, d) = (self.cx, self.d);
        let mut seed: Vec<u16> = (0..self.vars.count())
            .filter(|&v| handed.contains(&v) || self.vars.is_store_text_link(v))
            .collect();
        let mut at = String::from("0");
        if !handed.is_empty() && self.gen_elem.is_none() {
            for (v, room) in
                super::place_form::Links::of(cx.data, d).rooms(cx, self.vars, &self.shapes, handed)
            {
                seed.push(v);
                let size = match self.shapes[v as usize] {
                    _ if matches!(room, super::place_form::Room::Member(_)) => "8".to_string(),
                    c @ CType::Tuple(_) => format!("(sizeof({}) + 7) / 8 * 8", held(cx, c)),
                    _ => "8".to_string(),
                };
                self.rooms.push((v, room, at.clone()));
                at = format!("{at} + {size}");
            }
        }
        self.in_store = store_links(cx, cx.data.body(d), &seed);
        self.store_links.clone_from(&self.in_store);
        for (v, room, _) in &self.rooms {
            self.store_links[*v as usize] = matches!(room, super::place_form::Room::Field);
        }
        if !self.rooms.is_empty() {
            self.room_size = at;
        }
    }

    /// Where the variable `v` lies in the record of the rooms, if it has one.
    fn room(&self, v: u16) -> Option<&str> {
        self.rooms
            .iter()
            .find(|(r, room, _)| *r == v && !matches!(room, super::place_form::Room::Member(_)))
            .map(|(_, _, at)| at.as_str())
    }

    /// The members of the tuple `v` that lie in the record of the rooms, each with its place.
    fn roomed_members<'b>(&'b self, v: u16) -> Vec<(&'b super::place_form::Member, String)> {
        let of = |(r, room, at): &'b (u16, super::place_form::Room, String)| match room {
            super::place_form::Room::Member(m) if *r == v => {
                Some((m, format!("loft_field(cx, loft_room, {at})")))
            }
            _ => None,
        };
        self.rooms.iter().filter_map(of).collect()
    }

    /// The tuple `v` takes its members from the record of the rooms, before it is read whole.
    fn take_members(&mut self, v: u16, ind: usize) {
        let name = self.var(v);
        let take = |(m, at): &(&super::place_form::Member, String)| {
            format!("{name}.f{} = {};", m.i, m.read(at))
        };
        let lines: Vec<String> = self.roomed_members(v).iter().map(take).collect();
        for l in lines {
            self.line(ind, &l);
        }
    }

    /// Those members take what was written to the tuple `v`: to its member `only`, or to all.
    fn give_members(&mut self, v: u16, only: Option<u16>, ind: usize) {
        let name = self.var(v);
        let give = |(m, at): &(&super::place_form::Member, String)| {
            let value = format!("{name}.f{}", m.i);
            only.is_none_or(|i| i == m.i).then(|| m.write(at, &value))
        };
        let lines: Vec<String> = self.roomed_members(v).iter().filter_map(give).collect();
        for l in lines {
            self.line(ind, &l);
        }
    }

    /// The store place of the variable, or the tuple member, that `OpCreateStack` names.
    fn room_place(&self, x: &Value) -> Option<String> {
        if let Value::TupleGet(v, i) = x.unspan()
            && let Some((_, at)) = self.roomed_members(*v).into_iter().find(|(m, _)| m.i == *i)
        {
            return Some(at);
        }
        let (v, member) = match x.unspan() {
            Value::Var(v) => (*v, String::new()),
            Value::TupleGet(v, i) => (
                *v,
                format!(
                    " + offsetof({}, f{i})",
                    held(self.cx, self.shapes[*v as usize])
                ),
            ),
            _ => return None,
        };
        let at = self.room(v)?;
        Some(format!("loft_field(cx, loft_room, {at}{member})"))
    }

    /// The declaration of the local `v`, unless it lies in a room.
    fn declare_local(&self, v: usize, out: &mut String) {
        let (c, n) = (self.shapes[v], v as u16);
        if self.room(n).is_some() {
            return;
        }
        let _ = if self.store_links[v] {
            let name = var_name(self.cx, self.d, n);
            writeln!(out, "    loft_ref {name} = {{ 0xFFFF, 0, 0, 0 }};")
        } else if self.links[v] {
            let name = var_name(self.cx, self.d, n);
            writeln!(out, "    {} *{name} = 0;", held(self.cx, c))
        } else if self.borrowed[v] && c == CType::Text {
            writeln!(out, "    loft_str {} = {{ 0, 0 }};", self.var(n))
        } else {
            writeln!(
                out,
                "    {} {} = {};",
                held(self.cx, c),
                self.var(n),
                self.cx.initial(c)
            )
        };
    }

    /// The declarations of the variables in their rooms.
    fn declare_rooms(&self, out: &mut String) {
        for (v, room, at) in &self.rooms {
            if matches!(room, super::place_form::Room::Member(_)) {
                continue;
            }
            let (c, name) = (self.shapes[*v as usize], self.var_addr(*v));
            if matches!(room, super::place_form::Room::Field) {
                let _ = writeln!(
                    out,
                    "    loft_ref {name} = loft_field(cx, loft_room, {at});"
                );
                continue;
            }
            let c_type = held(self.cx, c);
            let _ = writeln!(
                out,
                "    {c_type} {name}__in = {};\n    {c_type} *{name} = loft_place(cx, loft_field(cx, loft_room, {at}), 0);\n    *{name} = {name}__in;",
                self.cx.initial(c)
            );
        }
    }

    /// This is an `__inv` twin (`@FR-R-Inputs`): `frame` is the headers its caller hands it,
    /// valid for the call, since an admitted callee grows no store.
    /// An `__ap` twin (`Assumption::AppendBuf`, `@FR-R-AppendTwin`): the return buffer is the caller's
    /// vector, so none of its clears run and it is minted only where the caller handed none;
    /// the result never adopts the buffer (`@FR-R-RetAdopt` binds the result to it and clears
    /// it — the caller's elements).
    pub(crate) fn append_twin(mut self, on: bool) -> Self {
        if on && let Some(b) = crate::opt::append_twin::buffer(self.cx.data, self.d) {
            self.ap_buf = Some(b);
            self.ap_views = crate::opt::append_twin::views(self.vars, b);
            self.adopt = None;
            // `@FR-R-AppendTwin`'s window clause: the buffer, every view of it and every
            // view the body binds of one are written through the caller's window.
            if let Some(size) = self.cx.ap_window(self.d) {
                let data = self.cx.data;
                let mut paths: std::collections::BTreeSet<u16> =
                    self.ap_views.clone().into_iter().collect();
                paths.insert(b);
                self.code.walk(&mut |n| {
                    if let Value::Set(x, rhs) = n
                        && let Value::Call(op, a) = rhs.unspan()
                        && matches!(data.def(*op).name(), "OpGetField" | "OpRefAlias")
                        && a.first().is_some_and(
                            |f| matches!(f.unspan(), Value::Var(y) if paths.contains(y)),
                        )
                    {
                        paths.insert(*x);
                    }
                });
                for x in paths {
                    self.ap_views.insert(x);
                    let pv = self.var(x);
                    self.windows
                        .push(((x, Vec::new()), "(*loft_apw)".to_string(), pv, size));
                }
                self.apw = Some(size);
            }
        }
        self
    }

    /// A body some rewrite writes in a form the per-loop rewrites must leave alone: a transient
    /// twin or site (`@FR-R-Transient`).  An append twin writing through its caller's window is
    /// NOT one: its buffer's paths are window frames, which every rewrite that would reserve or
    /// open a window on a path already asks after (`open_window`, `deep_window`,
    /// `reserve_push_run`), and admission keeps the twin from reading its buffer, so no header
    /// is ever held for one.
    fn lean(&self) -> bool {
        self.tr.is_some() || self.ps_lean()
    }

    /// A `__d` twin (`Assumption::Destination`, `@FR-R-Destination`): the return buffer is the caller's
    /// fresh element, a write to one of its scalar fields is the local the twin answers, and
    /// `return buf` answers those locals as a tuple.  The result never adopts the buffer.
    pub(crate) fn destination(mut self, on: bool) -> Self {
        if on {
            self.ds = self.cx.dest_shape(self.d);
            self.adopt = None;
        }
        self
    }

    /// A fast twin (`Assumption::Fast`, `@FR-R-Version`): each decided `if` its arm, each proven
    /// element access at its index, each tested operation plain.
    pub(crate) fn version_fast(mut self, on: bool) -> Result<Self, String> {
        if on {
            let leaf = self
                .cx
                .version_fast_plan(self.d)
                .ok_or("a fast twin of a function that is no leaf")?;
            self.plain_chains.push((leaf.plain.clone(), None));
            self.vf = Some(leaf);
        }
        Ok(self)
    }

    /// A `__nk` twin (`Assumption::NoKeep`): the body without its keep statement.
    pub(crate) fn nokeep(mut self, on: bool) -> Result<Self, String> {
        if on {
            self.nk_skip = Some(
                crate::lower::hand_over::keep_statement(self.cx.data, self.d)
                    .ok_or("a __nk twin of a function with no keep statement")?,
            );
        }
        Ok(self)
    }

    /// A `__kh` twin (`Assumption::Kept`): its caller's header `(*khp)`, in the input frame, is a
    /// grown header — derived again through the pointer after every growth statement.
    pub(crate) fn kept_growth(mut self, on: bool) -> Self {
        if on {
            self.grown_headers.insert("(*khp)".to_string());
        }
        self
    }

    /// A `__nn` twin (`Assumption::NonSentinel`): its proof seeds the proven parameters.
    pub(crate) fn nn_seed(mut self, seed: Vec<u16>) -> Self {
        self.nn_seed = seed;
        self
    }

    /// A `__rg` twin (`Assumption::Interval`): its range facts start from its parameters' seeds —
    /// and, for an `__inv` twin (`inv`), its scalar inputs' too, which its call site proved.
    pub(crate) fn ranged(mut self, on: bool, inv: bool) -> Self {
        if on {
            let data = self.cx.data;
            self.rg_seed = match self.cx.callee_inputs(self.d) {
                Some(inputs) if inv => {
                    crate::opt::ranged_call::twin_seeds(data, self.d, &inputs.scalars)
                }
                _ => crate::opt::ranged_call::param_seeds(data, self.d),
            };
        }
        self
    }

    pub(crate) fn inputs(
        mut self,
        frame: Vec<(crate::opt::writes::PathKey, String, bool)>,
    ) -> Self {
        if !frame.is_empty() {
            self.headers.push(frame);
        }
        self
    }

    /// The record scalars an `__inv` twin takes as parameters (`@FR-R-Inputs`' scalar clause),
    /// served as a loop's held scalars are: a read `p.f` of one names its parameter.
    pub(crate) fn scalar_inputs(
        mut self,
        frame: Vec<(crate::opt::hoist::ScalarKey, String, CType)>,
    ) -> Self {
        if !frame.is_empty() {
            self.scalars.push(frame);
        }
        self
    }

    /// This function is a generator of `elem`s: written by `write_gen`.
    pub(crate) fn yielding(mut self, elem: CType) -> Self {
        self.gen_elem = Some(elem);
        self
    }

    /// `@FR-R-Inline` counts STATEMENTS: the body's lines without its frame sites and the lines
    /// that only close a block or open its `else` (`LOFT_INLINE_COUNT_BRACES=1` counts those).
    fn statement_count(&self) -> usize {
        let braces =
            crate::env_once!(std::env::var("LOFT_INLINE_COUNT_BRACES").is_ok_and(|v| v != "0"));
        self.body
            .lines()
            .filter(|l| {
                let t = l.trim();
                !t.is_empty()
                    && !l.contains("loft_frame_site(cx, ")
                    && !t.starts_with("#line ")
                    && (braces || !matches!(t, "}" | "{" | "};" | "} else {"))
            })
            .count()
    }

    /// The rewrite census (`LOFT_REWRITE_CENSUS`), per function as the native writer counts: the
    /// analyses this body reads were settled when it was set up.
    fn count_rewrites(&self) {
        use crate::rewrite_census::fired;
        fired("R-TextBorrow", self.borrowed.iter().filter(|b| **b).count());
        fired("R-SliceBorrow", self.slice_borrows);
        fired("R-LazySplit", self.lazy.len());
        fired("R-CharWalk", self.char_walks.len());
        fired("R-RetAdopt", usize::from(self.adopt.is_some()));
    }

    /// The body: the locals, the temporaries and the statements.
    /// The function's C body, and how many statements it holds — its own lines, without the
    /// declarations, the blank lines and the frame-site bookkeeping (`small_function`).
    pub(crate) fn write(mut self) -> Result<(String, usize), String> {
        self.count_rewrites();
        let code = self.code;
        self.cold_plan();
        self.dc = self.deferred_plan();
        let mut flags: Vec<u16> = self.dc.vars.keys().copied().collect();
        flags.sort_unstable();
        for x in flags {
            self.decls.push(format!("uint8_t loft_dcv{x} = 0;"));
        }
        // The return buffer an admitted function's signature dropped is a local nothing binds.
        if let Some(p) = self.vr.as_ref().and_then(|f| f.phantom) {
            self.params[p as usize] = false;
        }
        for (v, tab) in &self.split_tabs {
            self.decls
                .push(format!("loft_stab st{v} = {{ {{ 0, 0, 0 }}, 0, 0, 0 }};"));
            for a in &tab.aliases {
                self.tab_alias.insert(*a, *v);
            }
        }
        self.ds_decls();
        let mut owns: Vec<u16> = self.tested.keys().copied().collect();
        owns.sort_unstable();
        for v in owns {
            self.decls
                .push(format!("loft_text loft_own{v} = {{ 0, 0, 0 }};"));
        }
        self.apr_decls();
        self.apv_decls();
        self.av_decls();
        self.bind_param_ptrs(code);
        if self.ret == CType::Void {
            self.stmt(code, 1)?;
            self.epilogue(1);
        } else if let Some(dflt) = self.empty_stub_default() {
            self.ret_value(Some(&dflt), 1)?;
        } else {
            self.ret_value(Some(code), 1)?;
        }
        let mut out = String::new();
        // An apart record and a push group's element are no records (`apart.rs`).
        for v in self
            .cx
            .c_order(self.d, self.shapes.len())
            .into_iter()
            .filter(|v| {
                !self.params[*v]
                    && !self.apr_holds(*v as u16)
                    && !self.undeclared.contains(&(*v as u16))
            })
        {
            self.declare_local(v, &mut out);
        }
        self.declare_rooms(&mut out);
        self.declare_temps(&mut out);
        // An empty entry is a slot reserved by a choice that then declined (`tr_choice_of_two`).
        for d in self.decls.iter().filter(|d| !d.is_empty()) {
            let _ = writeln!(out, "    {d}");
        }
        let arms = (!self.arm_fns.is_empty()).then(|| self.arm_functions(&out));
        let closures = self.ps.is_some().then(|| self.ps_closure_functions(&out));
        let slots: Vec<String> = self.held_texts().iter().map(|t| format!("&{t}")).collect();
        if !slots.is_empty() {
            let _ = writeln!(out, "    LOFT_HOLD({}, {});", slots.len(), slots.join(", "));
        }
        self.expand_safepoints();
        self.body = self.expand_epilogues();
        let statements = self.statement_count();
        out.push_str(&self.body);
        if self.marked_line != 0 {
            let _ = writeln!(out, "{}", super::LINE_RESET);
        }
        self.cold_finish(&out)?;
        // The arms' functions, and a walk's closures, land only with the body that calls them:
        // a body the writer declines is written again, and its arms with it.
        for (decls, bodies) in arms.into_iter().chain(closures) {
            self.cx.gen_decls.borrow_mut().push_str(&decls);
            self.cx.gen_bodies.borrow_mut().push_str(&bodies);
        }
        let mut out = self.park_work_texts(self.rank_tokens(out));
        if !self.room_size.is_empty() {
            out.insert_str(0, &format!("{ROOM}{}*/\n", self.room_size));
        }
        Ok((out, statements))
    }

    /// `@FR-R-WorkPark`: a frame's work texts — the `__work…` texts the parser builds a text into, owned by
    /// this frame — keep their room between its calls: each is taken from a slot of its own
    /// (per function, a static the main thread owns: a `par` worker takes and parks nothing) at
    /// entry, empty, and parked there at each release instead of freed.  Taking empties the slot, so a recursive frame takes nothing and frees its own;
    /// a taken text is an empty text, as a fresh one is.  `LOFT_NO_WORK_PARK=1` frees them.
    /// The variable number in each name the writer builds from one
    /// (`loft_own<v>`, `loft_pa<v>_<k>`, …) becomes the variable's C rank (`Cx::c_rank`), as
    /// its own name's does (@PLN253 B7).
    fn rank_tokens(&self, out: String) -> String {
        const KINDS: &[&str] = &[
            "loft_apv", "loft_apr", "loft_apo", "loft_avp", "loft_av", "loft_own", "loft_dcv",
            "loft_dvs", "loft_pa", "loft_pl",
        ];
        if !crate::keys::renumber_vars_enabled() {
            return out;
        }
        let b = out.as_bytes();
        let mut res = String::with_capacity(out.len());
        let mut i = 0;
        while i < b.len() {
            // A literal or a comment is copied whole: a program's text is never a name.
            let skip = match b[i] {
                q @ (b'"' | b'\'') => {
                    let mut e = i + 1;
                    while e < b.len() && b[e] != q {
                        e += if b[e] == b'\\' { 2 } else { 1 };
                    }
                    Some((e + 1).min(b.len()))
                }
                b'/' if out[i..].starts_with("/*") => {
                    Some(out[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2))
                }
                b'/' if out[i..].starts_with("//") => {
                    Some(out[i..].find('\n').map_or(b.len(), |e| i + e))
                }
                _ => None,
            };
            if let Some(e) = skip {
                res.push_str(&out[i..e]);
                i = e;
                continue;
            }
            let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
            if b[i] == b'l'
                && (i == 0 || !ident(b[i - 1]))
                && let Some(k) = KINDS.iter().find(|k| out[i..].starts_with(**k))
            {
                let start = i + k.len();
                let mut end = start;
                while end < b.len() && b[end].is_ascii_digit() {
                    end += 1;
                }
                if end > start
                    && (end == b.len() || !b[end].is_ascii_alphabetic())
                    && let Ok(v) = out[start..end].parse::<u16>()
                {
                    res.push_str(k);
                    res.push_str(&self.cx.c_rank(self.d, v).unwrap_or(v).to_string());
                    i = end;
                    continue;
                }
            }
            let ch = out[i..].chars().next().unwrap_or(' ');
            res.push(ch);
            i += ch.len_utf8();
        }
        res
    }

    fn park_work_texts(&self, mut out: String) -> String {
        if crate::env_once!(std::env::var("LOFT_NO_WORK_PARK").is_ok_and(|v| v != "0"))
            || self.gen_elem.is_some()
        {
            return out;
        }
        let mut n = 0usize;
        for v in 0..self.shapes.len() {
            if self.params[v]
                || self.shapes[v] != CType::Text
                || self.store_links[v]
                || !self.vars.name(v as u16).starts_with("__work")
            {
                continue;
            }
            let name = var_name(self.cx, self.d, v as u16);
            let decl = format!("    loft_text {name} = {{ 0, 0, 0 }};\n");
            if out.matches(&decl).count() != 1 {
                continue;
            }
            // Named from the function's own C name, never its definition number, which moves when
            // a definition is added before it (@PLN229 B0); unique at file scope, where the C
            // splitter may move the slot.
            let rank = self.cx.c_rank(self.d, v as u16).unwrap_or(v as u16);
            let slot = format!("loft_wp_{}_{rank}", super::c_name(self.cx.data, self.d));
            out = out.replacen(
                &decl,
                &format!(
                    "    static loft_text {slot} = {{ 0, 0, 0 }};\n    loft_text {name} = loft_wpark_take(cx, &{slot});\n"
                ),
                1,
            );
            out = out.replace(
                &format!("loft_text_free(cx, &{name});"),
                &format!("loft_wpark_put(cx, &{slot}, &{name});"),
            );
            n += 1;
            // THE BIND CLAUSE: a frame local that takes this work text's buffer
            // (`@FR-R-BufferReturn`'s bind, `loft_text_move(cx, &<local>, &<work>)`) holds that
            // room for the frame, so its release parks it here in place of the free.  The local
            // dies at that release and a parked text is only ever taken back empty: no value
            // moves.  Without it each call starts the work text empty and regrows it from
            // nothing (quadratic_out 5.64 → 3.54 M ns).  A parameter or a store link keeps its
            // free; parking into a full slot frees, as for the work text itself.
            let marker = format!(", &{name});");
            let binds: Vec<String> = out
                .match_indices(&marker)
                .filter_map(|(at, _)| {
                    let head = &out[..at];
                    let open = head.rfind("loft_text_move(cx, &")?;
                    let local = &head[open + "loft_text_move(cx, &".len()..];
                    (!local.is_empty()
                        && local.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
                    .then(|| local.to_string())
                })
                .collect();
            for local in binds {
                let own = (0..self.shapes.len()).any(|u| {
                    !self.params[u]
                        && !self.store_links[u]
                        && self.shapes[u] == CType::Text
                        && var_name(self.cx, self.d, u as u16) == local
                });
                if !own || local == name {
                    continue;
                }
                out = out.replace(
                    &format!("loft_text_free(cx, &{local});"),
                    &format!("loft_wpark_put(cx, &{slot}, &{local});"),
                );
                crate::rewrite_census::fired("R-WorkPark/bind", 1);
            }
        }
        // @decline-owed: a work text that is a parameter or a store link; one whose declaration
        //   is not written exactly once in the function; a generator's body; at run time, a
        //   recursive frame finds its slot empty and takes nothing
        crate::rewrite_census::fired("R-WorkPark", n);
        out
    }

    /// `@PLN206 P7` — each loop head's marker as the hand-over it stands for: when the debugger
    /// asks for a pause and this routine is the one the interpreter called
    /// (`loft_pause_asked`), every declared local is offered by name (`loft_ho_put`), and when
    /// the interpreter takes the routine over (`loft_ho_commit`) the routine returns at once,
    /// none of its own releases run: the interpreter's frame holds what it held.  Written once
    /// the locals are declared, so a local the body left undeclared is not named.
    fn expand_safepoints(&mut self) {
        if !self.body.contains("/*LOFT_SAFEPOINT:") {
            return;
        }
        // The puts, per safepoint: a sticky sum's checked value depends on the flags in force there.
        let declared: Vec<u16> = (0..self.shapes.len() as u16)
            .filter(|&vv| {
                let v = vv as usize;
                !(self.apr_holds(vv)
                    || self.undeclared.contains(&vv)
                    || self.store_links[v]
                    || self.links[v]
                    || self.vr_ptr[v]
                    || matches!(self.vars.tp(vv).base(), crate::data::Type::RefVar(_)))
            })
            .collect();
        let puts_for = |w: &Self, flags: &std::collections::HashMap<u16, String>| -> String {
            let mut puts = String::new();
            for &vv in &declared {
                let v = vv as usize;
                let name = c_string(w.vars.name(vv));
                let var = match flags.get(&vv) {
                    Some(f) => format!("({f} ? LOFT_NULL : {})", w.var(vv)),
                    None => w.var(vv),
                };
                let none = "loft_ho_nostr(cx), loft_ref_null(cx)";
                let put = match w.shapes[v] {
                    CType::Int | CType::Int32 | CType::Char => {
                        format!("loft_ho_put(cx, {name}, 0, (loft_word) {var}, {none});")
                    }
                    CType::Float => format!(
                        "{{ double b0 = {var}; int64_t b; memcpy(&b, &b0, 8); loft_ho_put(cx, {name}, 1, b, {none}); }}"
                    ),
                    CType::Single => format!(
                        "{{ float b0 = {var}; uint32_t b; memcpy(&b, &b0, 4); loft_ho_put(cx, {name}, 5, (loft_word) b, {none}); }}"
                    ),
                    CType::Bool | CType::Enum => {
                        format!("loft_ho_put(cx, {name}, 4, (loft_word) {var}, {none});")
                    }
                    CType::Text if w.params[v] || w.borrowed[v] => {
                        format!("loft_ho_put(cx, {name}, 2, 0, {var}, loft_ref_null(cx));")
                    }
                    CType::Text => {
                        format!(
                            "loft_ho_put(cx, {name}, 2, 0, loft_view(cx, &{var}), loft_ref_null(cx));"
                        )
                    }
                    CType::Ref => {
                        format!("loft_ho_put(cx, {name}, 3, 0, loft_ho_nostr(cx), {var});")
                    }
                    _ => continue,
                };
                puts.push_str(&put);
                puts.push(' ');
            }
            puts
        };
        let key = c_string(&crate::lib_ids::fn_key(self.cx.data, self.d));
        let ret = if self.ret == CType::Void {
            "return;".to_string()
        } else {
            format!(
                "{{ {} loft_hr = {}; return loft_hr; }}",
                held(self.cx, self.ret),
                self.cx.initial(self.ret)
            )
        };
        let mut out = String::with_capacity(self.body.len());
        let mut left = self.body.as_str();
        while let Some(at) = left.find("/*LOFT_SAFEPOINT:") {
            out.push_str(&left[..at]);
            let tail = &left[at + "/*LOFT_SAFEPOINT:".len()..];
            let end = tail.find("*/").unwrap_or(0);
            let (scope, flag_list) = tail[..end].split_once(':').unwrap_or((&tail[..end], ""));
            let flags: std::collections::HashMap<u16, String> = flag_list
                .split(',')
                .filter_map(|p| {
                    let (v, f) = p.split_once('=')?;
                    Some((v.parse().ok()?, f.to_string()))
                })
                .collect();
            let puts = puts_for(self, &flags);
            let _ = write!(
                out,
                "/*LOFT_SP*/ if (LOFT_UNLIKELY(loft_pause_asked(cx))) {{ {puts}if (loft_ho_commit(cx, {key}, {scope}u)) {ret} }} /*LOFT_PS*/"
            );
            left = &tail[end + 2..];
        }
        out.push_str(left);
        self.body = out;
    }

    /// `v`'s C spelling.  A link holds its source's ADDRESS, so every use dereferences it and
    /// reads the source as it is at that use (`@FR-B-Ref-Read`); a read-only record parameter
    /// passed by pointer (`Cx::vr_ptr_params`) is spelled the same way.
    fn var(&self, v: u16) -> String {
        let name = var_name(self.cx, self.d, v);
        if self.room(v).is_some() {
            return format!("(*{name}_rm)");
        }
        // @PLN219 — a `&S` parameter whose `S` is held out of line points at a slot cell, which
        // may name a field: read through the test.  Written only by `link_rebind`.
        if self.links[v as usize] && self.cx.data.slot_link_def(self.vars.tp(v)).is_some() {
            format!("loft_slot_read(cx, *{name})")
        } else if self.links[v as usize] || self.vr_ptr[v as usize] {
            format!("(*{name})")
        } else {
            name
        }
    }

    /// `v`'s address: the variable's own, or the one a link holds — a slot cell's pointer
    /// itself, never the read [`Self::var`] spells for it (@PLN219).
    fn var_addr(&self, v: u16) -> String {
        if self.room(v).is_some() {
            format!("{}_rm", var_name(self.cx, self.d, v))
        } else if self.links[v as usize] || self.vr_ptr[v as usize] {
            var_name(self.cx, self.d, v)
        } else {
            format!("&{}", self.var(v))
        }
    }

    /// A text variable this function holds as a `loft_text`: a local, or the caller's
    /// through a link; a plain text parameter is a borrowed `loft_str`.
    fn text_held(&self, v: u16) -> bool {
        self.shapes[v as usize] == CType::Text
            && (!self.params[v as usize] || self.links[v as usize])
            && !self.borrowed[v as usize]
    }

    fn line(&mut self, ind: usize, s: &str) {
        // `Cx::source_lines`: every C line of a statement is its loft line's — a `#line` before
        // each, since one marker would number the lines after it onward.
        if self.marked_line != 0 {
            let _ = writeln!(self.body, "#line {} {}", self.marked_line, self.marked_file);
        }
        let _ = writeln!(self.body, "{}{s}", "    ".repeat(ind));
    }

    fn temp(&mut self, c: CType) -> String {
        let t = format!("t{}", self.temps.len() + 1);
        self.temps.push((t.clone(), c));
        t
    }

    /// Every temporary's declaration, as `write` puts it at the function's top.
    fn declare_temps(&self, out: &mut String) {
        // A temporary holds one expression's value between the statement that computes it and
        // the one that reads it, so it is written whole before it is read on every path: one of
        // a plain type takes no initial value, which the compiler could not drop in a large
        // function (cbor's `read_value`: 116 of them, 15 % of its calls).  A temporary that owns
        // or may contain something keeps it — a text (the exit and the statement flush free it),
        // a function value (its closure record), a tuple (a text field is SET in place, which
        // reads and frees the old one).  Checked by clang's flow analysis and MemorySanitizer
        // over the corpus.
        for (t, c) in &self.temps {
            let plain = matches!(
                c,
                CType::Int
                    | CType::Int32
                    | CType::Bool
                    | CType::Ref
                    | CType::Enum
                    | CType::Float
                    | CType::Single
                    | CType::Char
            );
            let verify = self.verify_temps.contains(t);
            if verify {
                out.push_str("#ifdef LOFT_VERIFY\n");
            }
            if plain {
                let _ = writeln!(out, "    {} {t};", held(self.cx, *c));
            } else {
                let _ = writeln!(
                    out,
                    "    {} {t} = {};",
                    held(self.cx, *c),
                    self.cx.initial(*c)
                );
            }
            if verify {
                out.push_str("#endif\n");
            }
        }
    }

    /// Free the owned text temporaries the statement just finished made.
    fn flush(&mut self, ind: usize) {
        self.pending_work.clear();
        for t in std::mem::take(&mut self.pending) {
            self.line(ind, &format!("loft_text_free(cx, &{t});"));
        }
    }

    /// `@FR-R-FileHold` — give back the cursor of every hold of a loop at `loops` index `from`
    /// or deeper, innermost first: what Rust's guard does by its drop.  Loft has no exception,
    /// so these are every exit there is: the loop's own end (`loop_stmt`), a `break` or a
    /// `continue` to an outer loop, a `return`.
    fn release_holds(&mut self, from: usize, ind: usize) {
        let gone: Vec<String> = self
            .file_holds
            .iter()
            .rev()
            .filter(|(_, _, at)| *at >= from)
            .map(|(_, c, _)| c.clone())
            .collect();
        for c in gone {
            self.line(ind, &format!("loft_fcur_release(cx, &{c}, {c}p);"));
        }
    }

    /// Free every text the function holds: its locals and its temporaries.
    ///
    /// The texts are known only once the whole body is emitted — a `return` inside a loop
    /// precedes temporaries that a later statement of the same loop declares, and those hold
    /// the previous round's buffer when it is taken (loft#2313).  So the frees are written as a
    /// marker here and expanded with the function's full list when it is assembled
    /// (`expand_epilogues`); every one of them is declared empty, so freeing one this path
    /// never filled is a no-op.
    fn epilogue(&mut self, ind: usize) {
        // A `return` from inside a held loop: the cursors go back before the frame does.
        self.release_holds(0, ind);
        let tabs: Vec<u16> = self.split_tabs.keys().copied().collect();
        for v in tabs {
            self.line(ind, &format!("loft_stab_free(cx, &st{v});"));
        }
        if self.tr_frame_marked() {
            self.line(ind, "loft_ta_back(cx, loft_tmf);");
        }
        self.line(ind, EPILOGUE_MARK);
    }

    /// The body with each epilogue marker replaced by the frees of every text the function
    /// holds, at the marker's indentation; a `#line` before the marker is repeated before each
    /// free, as `line` writes one before every line it emits.
    fn expand_epilogues(&self) -> String {
        self.expand_epilogues_in(&self.body)
    }

    /// [`Self::expand_epilogues`] over `body`: the function's own, or a parallel arm's.
    fn expand_epilogues_in(&self, body: &str) -> String {
        if !body.contains(EPILOGUE_MARK) {
            return body.to_string();
        }
        let texts = self.held_texts();
        let mut out = String::with_capacity(body.len());
        let mut last_line_directive: Option<&str> = None;
        for l in body.lines() {
            if l.trim_start() == EPILOGUE_MARK {
                let indent = &l[..l.len() - l.trim_start().len()];
                for (i, t) in texts.iter().enumerate() {
                    if i > 0
                        && let Some(d) = last_line_directive
                    {
                        let _ = writeln!(out, "{d}");
                    }
                    let _ = writeln!(out, "{indent}loft_text_free(cx, &{t});");
                }
                continue;
            }
            last_line_directive = if l.starts_with("#line ") {
                Some(l)
            } else {
                None
            };
            out.push_str(l);
            out.push('\n');
        }
        out
    }

    /// The texts the function holds, each freed by its epilogue — and released by a halt in a
    /// unit that runs tests (`LOFT_HOLD`, loft#2198): its text locals, the texts its tuple
    /// locals own, its text temporaries and the texts its tuple temporaries hold.
    fn held_texts(&self) -> Vec<String> {
        // In the order C declares them, so no variable number shows through.
        let order = self.cx.c_order(self.d, self.shapes.len());
        let mut texts: Vec<String> = order
            .iter()
            .copied()
            .filter(|&v| {
                !self.params[v]
                    && !self.links[v]
                    && !self.borrowed[v]
                    && self.shapes[v] == CType::Text
                    && !self.undeclared.contains(&(v as u16))
            })
            .map(|v| self.var(v as u16))
            .collect();
        // The texts a tuple local owns.
        for &v in order.iter().filter(|&&v| !self.params[v] && !self.links[v]) {
            if let CType::Tuple(id) = self.shapes[v] {
                self.tuple_text_leaves(&self.var(v as u16), id, &mut texts);
            }
        }
        texts.extend(
            self.temps
                .iter()
                .filter(|(_, c)| *c == CType::Text)
                .map(|(t, _)| t.clone()),
        );
        // A tested borrow's own text, which its copying path fills.
        texts.extend(
            order
                .iter()
                .filter(|&&v| self.tested.contains_key(&(v as u16)))
                .map(|v| format!("loft_own{v}")),
        );
        // And the texts a tuple temporary holds.
        let tuple_temps: Vec<(String, u32)> = self
            .temps
            .iter()
            .filter_map(|(t, c)| match c {
                CType::Tuple(id) => Some((t.clone(), *id)),
                _ => None,
            })
            .collect();
        for (t, id) in tuple_temps {
            self.tuple_text_leaves(&t, id, &mut texts);
        }
        // And the field buffers of the apart records it owns (`@FR-R-Apart` instance 4).
        texts.extend(self.apr_texts());
        texts.extend(self.apv_texts());
        texts
    }

    /// Before loop `b`: each vector the loop verdict holds (`hoist::hoistable`, native's own —
    /// the vectors the body indexes and the ones its admitted callees index, `@FR-R-Inputs`)
    /// in a `loft_vh`, the frame the loop's element accesses read.  A loop that grows a store
    /// (a push, a mint, a text set) keeps the record and the length, which no growth moves; it
    /// keeps the base only of a vector whose store is proven apart from every store it grows
    /// (`@FR-R-Base`'s growth clause, `StoreFacts`), and derives the others' base again at
    /// each access (`loft_vh_fresh`).  `LOFT_NO_VECTOR_HOIST=1` holds none; the tier switches
    /// are native's (`lower::switches`).
    /// Answers the minted paths the verdict gives a record push header (`mint_pushes`) and the
    /// scalar pushed paths it gives a push header (`pushes`, `@FR-R-Push`), for
    /// [`Self::hold_pushes`] once the loop's window is chosen.
    fn hold_vectors(&mut self, b: &Block, ind: usize) -> Result<Pushed, String> {
        let mut frame = Vec::new();
        let mut mints = Vec::new();
        let mut pushes = Vec::new();
        let mut held_scalars = Vec::new();
        let mut sole_push = false;
        if let Some(verdict) = self.verdict(b) {
            mints.clone_from(&verdict.mint_pushes);
            pushes.clone_from(&verdict.pushes);
            sole_push = verdict.sole_push;
            for (key, getter) in &verdict.scalars {
                // A direct read the loop spells `getter(Var(v), fld)` is what this serves; a
                // path scalar of a callee's input shares its key and its bytes.
                if self.held_scalar(key).is_some() {
                    continue;
                }
                let c = self.shape_of(getter)?;
                if !matches!(
                    c,
                    CType::Int
                        | CType::Float
                        | CType::Single
                        | CType::Bool
                        | CType::Enum
                        | CType::Char
                ) {
                    continue;
                }
                let e = self.nested(|w| w.expr(getter, ind))?;
                let name = format!("s{}", self.decls.len() + 1);
                self.decls.push(format!(
                    "{} {name} = {};",
                    held(self.cx, c),
                    self.cx.initial(c)
                ));
                self.line(ind, &format!("{name} = {};", as_shape(self.cx, e, c)?));
                held_scalars.push((*key, name, c));
            }
            let bases = self.kept_bases(&verdict);
            for ((path, expr), base) in verdict.vectors.into_iter().zip(bases) {
                // A split table's local, or a walk's alias of one, is never built.
                if self.split_tabs.contains_key(&path.0) || self.tab_alias.contains_key(&path.0) {
                    continue;
                }
                // A path an enclosing frame holds as well — with a base, or without one where
                // this loop would keep none either — is served by that frame (`@FR-R-State`:
                // one holder per path).
                let outer = self
                    .headers
                    .iter()
                    .rev()
                    .flat_map(|f| f.iter())
                    .find(|(p, _, _)| *p == path)
                    .map(|(_, _, b)| *b);
                if outer.is_some_and(|b| b || !base) {
                    continue;
                }
                let e = self.nested(|w| w.expr(&expr, ind))?;
                let h = format!("h{}", self.decls.len() + 1);
                self.decls
                    .push(format!("loft_vh {h} = {{ 0xFFFF, 0, 0, 0, 0 }};"));
                self.line(ind, &format!("{h} = loft_vh_of(cx, {});", as_ref(e)?));
                if self.pending_grown.contains(&path) {
                    self.grown_headers.insert(h.clone());
                }
                frame.push((path, h, base));
            }
        }
        {
            use crate::rewrite_census::fired;
            fired("R-Header", frame.len());
            fired("R-Base", frame.iter().filter(|(_, _, b)| *b).count());
            // The grown headers this loop copy HOLDS; `R-Header/grown` counts the analysis'
            // admissions (`opt::apart`), once per loop.
            fired(
                "R-Header/grown-held",
                frame
                    .iter()
                    .filter(|(_, h, _)| self.grown_headers.contains(h))
                    .count(),
            );
            fired("R-Scalar", held_scalars.len());
        }
        self.headers.push(frame);
        self.scalars.push(held_scalars);
        Ok((mints, pushes, sole_push))
    }

    /// `@FR-R-Invariant` (rustc's `begin_vector_hoist`): each invariant integer
    /// chain loop `b` itself spells (a nested loop's are its own) takes a memo pair — the value,
    /// and whether its first use has evaluated it — whose flag is cleared HERE, at the loop's
    /// prelude, so it is clear on every entry and the compiler peels the first-use test out of
    /// the loop.  The first use evaluates the chain where it stands — the same value, the same
    /// overflow answer — and every later use answers the memo.  A chain an enclosing frame
    /// already memoises is its.  `LOFT_NO_INVARIANT_HOIST=1` memoises none.  Measured on the C
    /// before porting (a checked `a * b` and `a ^ b` in a 1 000-element loop): gcc's own code
    /// motion already hoisted them (the same 401M instructions with the memo), clang's did not
    /// (621M -> 541M, -13 %).
    fn hold_invariants(&mut self, b: &Block, ind: usize) -> Result<(), String> {
        let mut frame = std::collections::HashMap::new();
        if !self.cx.switches.invariant_hoist_disabled && self.gen_elem.is_none() && !self.lean() {
            for ch in crate::opt::hoist::invariant_chains(b, self.cx.data, self.vars) {
                if ch
                    .nodes
                    .iter()
                    .any(|a| self.invariants.iter().any(|f| f.contains_key(a)))
                {
                    continue;
                }
                let name = format!("ia{}", self.decls.len() + 1);
                // One entry, two lines: the memo and its flag each stand alone, so a memo no
                // use reaches is seen as unused by itself (`tidy.rs`).
                self.decls.push(format!(
                    "int64_t {name} = LOFT_NULL;\n    int {name}_set = 0;"
                ));
                self.line(ind, &format!("{name}_set = 0;"));
                // The hoist clause: a chain of the silent operators is evaluated here, where
                // every variable it reads already holds the value the loop sees (none is
                // written in the loop) — the same value its first use would compute, and no
                // report either way, even where the loop runs no trip.
                if !crate::env_once!(std::env::var("LOFT_NO_MEMO_HOIST").is_ok_and(|v| v != "0"))
                    && silent_chain(&ch.chain, self.cx.data)
                {
                    let e = self.expr(&ch.chain, ind)?;
                    self.line(ind, &format!("{name} = {};", as_int(e)?));
                    self.line(ind, &format!("{name}_set = 1;"));
                    self.hoisted_memos.insert(name.clone());
                    // @decline-owed: for the hoist, a chain holding a `Nullable` operator,
                    //   which stays a first-use memo; for the memo, a chain the loop rebinds an
                    //   operand of (its counters included) or lets one escape (a by-reference
                    //   or fn-ref argument, a tuple destination, an iterator variable); a body
                    //   that yields or runs `parallel`; a chain of literals alone; on C, a
                    //   generator body and a transient twin
                    crate::rewrite_census::fired("R-Invariant/hoist", 1);
                }
                let memo = std::rc::Rc::new((name, ch.chain));
                for a in ch.nodes {
                    frame.insert(a, memo.clone());
                }
            }
        }
        crate::rewrite_census::fired("R-Invariant", {
            let mut names: Vec<&String> = frame.values().map(|m| &m.0).collect();
            names.sort();
            names.dedup();
            names.len()
        });
        self.invariants.push(frame);
        Ok(())
    }

    /// The memo an enclosing loop keeps for the chain node `v`, if any: the node's address
    /// (and its `Span` wrapper's) is what `hoist::invariant_chains` registered.
    fn invariant_of(&self, v: &Value) -> Option<std::rc::Rc<(String, Value)>> {
        let a = std::ptr::from_ref(v) as usize;
        let b = std::ptr::from_ref(v.unspan()) as usize;
        self.invariants
            .iter()
            .rev()
            .find_map(|f| f.get(&a).or_else(|| f.get(&b)).cloned())
    }

    /// A memoised chain's use: the first use evaluates the chain where it stands — its own
    /// temporaries inside the block, so a later use runs none of them — and records it; every
    /// use answers the memo.  The chain is the memo's own clone, whose nodes no frame holds, so
    /// this cannot re-enter itself.  Under `LOFT_VERIFY` every use evaluates the chain again
    /// and the proof asserts the memo agrees — rustc's `LOFT_HOIST_VERIFY` falsifier.
    fn invariant_use(&mut self, memo: &(String, Value), ind: usize) -> Result<E, String> {
        let (name, chain) = memo;
        if !self.hoisted_memos.contains(name) {
            self.line(ind, &format!("if (!{name}_set) {{"));
            let e = self.expr(chain, ind + 1)?;
            self.line(ind + 1, &format!("{name} = {};", as_int(e)?));
            self.line(ind + 1, &format!("{name}_set = 1;"));
            self.line(ind, "}");
        }
        self.line(ind, "#ifdef LOFT_VERIFY");
        let before = self.temps.len();
        let fresh = self.expr(chain, ind)?;
        // A plain temporary only this check reads is declared under its `#ifdef` too; one that
        // owns something keeps its declaration, which the exit's release names.
        for (t, c) in &self.temps[before..] {
            if matches!(
                c,
                CType::Int
                    | CType::Int32
                    | CType::Bool
                    | CType::Float
                    | CType::Single
                    | CType::Char
            ) {
                self.verify_temps.insert(t.clone());
            }
        }
        self.line(
            ind,
            &format!(
                "LOFT_PROVED({} == {name}, \"R-Invariant:{name}\");",
                as_int(fresh)?
            ),
        );
        self.line(ind, "#endif");
        Ok(E::new(name.clone(), K::Int))
    }

    /// The local an enclosing loop holds record scalar `key` in, with its shape.
    fn held_scalar(&self, key: &crate::opt::hoist::ScalarKey) -> Option<(String, CType)> {
        self.scalars
            .iter()
            .rev()
            .flat_map(|f| f.iter())
            .find(|(k, _, _)| k == key)
            .map(|(_, n, c)| (n.clone(), *c))
    }

    /// `@FR-R-PushRec`, as native's record push header (`@FR-R-Mint`'s group, the path's one
    /// holder under `@FR-R-State`, re-derived after a growth under `@FR-R-Refresh`): before
    /// loop `b`, a `loft_ph` for each
    /// minted path of `mints` that no window and no enclosing loop serves; the path's mints and
    /// finishes go through it (`Self::pushed_mint`).  `LOFT_NO_RECORD_PUSH=1` admits none, in
    /// the verdict, as on native.
    fn hold_pushes(
        &mut self,
        b: &Block,
        (mints, pushes, sole_push): Pushed,
        ind: usize,
    ) -> Result<(), String> {
        let mut frame = Vec::new();
        // `@FR-R-Push`'s sole-growth clause: the loop's one growth is this path's pushes, so
        // its header writes through the record address it holds.  `LOFT_NO_PUSH_BASE=1`
        // resolves the store per push again.
        let based = sole_push
            && pushes.len() == 1
            && !std::env::var("LOFT_NO_PUSH_BASE").is_ok_and(|v| v != "0");
        // `@FR-R-Push`: a scalar pushed path the verdict admits (never also one of its held
        // vectors) keeps a push header the push itself keeps current; its size is its pushes'.
        for (path, expr) in pushes {
            if self.windows.iter().any(|(p, _, _, _)| *p == path) || self.push_head(&path).is_some()
            {
                continue;
            }
            let Some(size) = self.push_size(b, &path) else {
                continue;
            };
            let e = self.nested(|w| w.expr(&expr, ind))?;
            let h = format!("ph{}", self.decls.len() + 1);
            self.decls.push(format!(
                "loft_ph {h} = {{ {{ 0xFFFF, 0, 0, 0 }}, 0, 0, 0, 0 }};"
            ));
            self.line(
                ind,
                &format!("{h} = loft_ph_of(cx, {}, {size});", as_ref(e)?),
            );
            // @decline-owed: a loop with a store write that is no in-place set, fusable scalar
            //   push to a pure path or admitted mint, or with a fn-ref call, a `yield` or a
            //   parallel block (`blocks_header_hoist`); a pushed root the body rebinds; beside
            //   another mover or holder, a pushed root that is no owned local, return buffer or
            //   work-buffer argument (`(R-Alias)`); a loop admitted through its text sets; a
            //   path a push window holds
            crate::rewrite_census::fired("R-Push", 1);
            if based {
                crate::rewrite_census::fired("R-Push/sole", 1);
            }
            frame.push((path, h, size, based));
        }
        for (path, expr) in mints {
            if self.windows.iter().any(|(p, _, _, _)| *p == path) || self.push_head(&path).is_some()
            {
                continue;
            }
            let Some(size) = self.mint_size(b, &path) else {
                continue;
            };
            let e = self.nested(|w| w.expr(&expr, ind))?;
            let h = format!("ph{}", self.decls.len() + 1);
            self.decls.push(format!(
                "loft_ph {h} = {{ {{ 0xFFFF, 0, 0, 0 }}, 0, 0, 0, 0 }};"
            ));
            self.line(
                ind,
                &format!("{h} = loft_ph_of(cx, {}, {size});", as_ref(e)?),
            );
            crate::rewrite_census::fired("R-PushRec", 1);
            frame.push((path, h, size, false));
        }
        self.push_heads.push(frame);
        Ok(())
    }

    /// The element size of the scalars loop `b` pushes onto `path`, read off its pushes — `None`
    /// where two pushes disagree, which no admitted path does.
    fn push_size(&self, b: &Block, path: &crate::opt::writes::PathKey) -> Option<u32> {
        let data = self.cx.data;
        let mut size: Option<u32> = None;
        let mut agree = true;
        for op in &b.operators {
            op.any_node(&mut |n| {
                if let Value::Call(d, args) = n
                    && (*d as usize) < data.definitions.len()
                    && let Some(fp) =
                        crate::opt::writes::fused_push(data, data.def(*d).name(), args)
                    && fp.path == *path
                {
                    agree &= size.is_none_or(|s| s == fp.size);
                    size = Some(fp.size);
                }
                false
            });
        }
        size.filter(|_| agree)
    }

    /// The element size of the records loop `b` mints into `path`, read off its first mint.
    fn mint_size(&self, b: &Block, path: &crate::opt::writes::PathKey) -> Option<u32> {
        let data = self.cx.data;
        let mut size = None;
        for op in &b.operators {
            op.any_node(&mut |n| {
                if size.is_none()
                    && let Value::Call(d, args) = n
                    && (*d as usize) < data.definitions.len()
                    && data.def(*d).name() == "OpNewRecord"
                    && let Some(t) = crate::opt::writes::mint_target(
                        data,
                        self.cx.stores,
                        "OpNewRecord",
                        args,
                        self.vars,
                    )
                    && t.path == *path
                {
                    size = Some(u32::from(
                        self.cx.stores.size(self.cx.stores.content(t.vector_tp)),
                    ));
                }
                false
            });
        }
        size
    }

    /// The record push header an enclosing loop binds for `path`, with its element size.
    fn push_head(&self, path: &crate::opt::writes::PathKey) -> Option<(String, u32)> {
        self.push_head_based(path).map(|(h, size, _)| (h, size))
    }

    /// [`Self::push_head`], with whether its pushes write through its record address.
    fn push_head_based(&self, path: &crate::opt::writes::PathKey) -> Option<(String, u32, bool)> {
        self.push_heads
            .iter()
            .rev()
            .flat_map(|f| f.iter())
            .find(|(p, _, _, _)| p == path)
            .map(|(_, h, size, based)| (h.clone(), *size, *based))
    }

    /// A fused push's element as the bits a push header stores, and the header's put for its
    /// width: `None` for a kind no header put carries.
    fn push_bits(
        &mut self,
        fp: &crate::opt::writes::FusedPush,
        ind: usize,
    ) -> Result<Option<(&'static str, String)>, String> {
        let val = self.expr(fp.val, ind)?;
        Ok(Some(match fp.op {
            "OpPushInt" => ("loft_ph_put8", format!("(uint64_t) {}", as_int(val)?)),
            "OpPushFloat" => (
                "loft_ph_put8",
                format!("loft_f64_bits(cx, {})", as_float(val)?),
            ),
            "OpPushSingle" => (
                "loft_ph_put4",
                format!("loft_f32_bits(cx, {})", as_single(val)?),
            ),
            "OpPushInt4" => ("loft_ph_put4", i4_bits(val)?),
            "OpPushCharacter" => ("loft_ph_put4", format!("(uint32_t) {}", as_char(val)?)),
            "OpPushBoolean" => ("loft_ph_put1", format!("(uint8_t) {}", as_bool(val)?)),
            "OpPushEnum" => ("loft_ph_put1", format!("(uint8_t) {}", as_enum(val)?)),
            "OpPushByte" => {
                let min = Self::literal(
                    fp.bias.ok_or("a byte push without its minimum")?,
                    "byte minimum",
                )?;
                (
                    "loft_ph_put1",
                    format!("loft_byte_raw(cx, {min}, {})", as_int(val)?),
                )
            }
            _ => return Ok(None),
        }))
    }

    /// The C type of the bits a push header's put stores.
    fn put_bits_type(put: &str) -> &'static str {
        match put {
            "loft_ph_put8" => "uint64_t",
            "loft_ph_put4" => "uint32_t",
            _ => "uint8_t",
        }
    }

    /// A mint, a finish or a length of a path a record push header serves.
    fn pushed_mint(&mut self, name: &str, args: &[Value], ind: usize) -> Result<Option<E>, String> {
        let data = self.cx.data;
        if name == "OpLengthVector" {
            return Ok(args
                .first()
                .and_then(|v| crate::opt::writes::vector_path(data, v))
                .and_then(|p| self.push_head(&p))
                .map(|(h, _)| E::new(format!("((int64_t) {h}.len)"), K::Int)));
        }
        // `@FR-Col-Capacity`: a known count is reserved exactly, as the bytecode does it, through
        // the header held for the path (`loft_ph_prealloc`), so its mints fill the record the
        // reservation claimed instead of growing one of their own.
        if name == "OpPreAllocVector"
            && let [v, count, size] = args
            && let Some((h, _)) =
                crate::opt::writes::vector_path(data, v).and_then(|p| self.push_head(&p))
        {
            let count = Self::literal(count, "count")?;
            let size = Self::literal(size, "element size")?;
            return Ok(Some(E::new(
                format!("loft_ph_prealloc(cx, &{h}, {count}, {size})"),
                K::Void,
            )));
        }
        if let Some(fp) = crate::opt::writes::fused_push(data, name, args)
            && let Some((h, size, based)) = self.push_head_based(&fp.path)
            && size == fp.size
        {
            let Some((put, bits)) = self.push_bits(&fp, ind)? else {
                return Ok(None);
            };
            let proof_at = format!("{}:{h}", data.def(self.d).original_name());
            let (same, put) = if based {
                (
                    "loft_phb_same",
                    put.replacen("loft_ph_put", "loft_ph_putb", 1),
                )
            } else {
                ("loft_ph_same", put.to_string())
            };
            return Ok(Some(E::new(
                format!(
                    "(LOFT_PROVED({same}(cx, {h}, {size}), {}), {put}(cx, &{h}, {bits}))",
                    c_string(&proof_at)
                ),
                K::Void,
            )));
        }
        if !matches!(name, "OpNewRecord" | "OpNewRecordNP" | "OpFinishRecord") {
            return Ok(None);
        }
        let Some(t) = crate::opt::writes::mint_target(data, self.cx.stores, name, args, self.vars)
        else {
            return Ok(None);
        };
        let Some((h, size)) = self.push_head(&t.path) else {
            return Ok(None);
        };
        if name == "OpFinishRecord" {
            return Ok(Some(E::new(format!("loft_ph_finish(cx, &{h})"), K::Void)));
        }
        let elem = self.cx.stores.content(t.vector_tp);
        let ptp = u16::try_from(Self::literal(&args[1], "type")?)
            .map_err(|_| "a type number out of range")?;
        let proof_at = format!("{}:{h}", data.def(self.d).original_name());
        let e = self.temp(CType::Ref);
        self.line(
            ind,
            &format!(
                "{e} = (LOFT_PROVED(loft_ph_same(cx, {h}, {size}), {}), loft_ph_new(cx, &{h}, {size}));",
                c_string(&proof_at)
            ),
        );
        if !(name == "OpNewRecordNP" || self.mint_complete(ptp)) {
            let (image, n) = self.cx.default_image(elem);
            self.line(ind, &format!("loft_fill(cx, {e}, {image}, {n});"));
        }
        Ok(Some(E::new(e, K::Ref)))
    }

    /// The store facts the verdict proves stores apart with (`hoist::StoreFacts`), under
    /// the versioned copy's `assumed` pairs; `None` under `LOFT_NO_DISTINCT_GROWTH=1`.
    fn store_facts(&self) -> Option<crate::opt::hoist::StoreFacts<'_>> {
        (!self.cx.switches.distinct_growth_disabled).then(|| crate::opt::hoist::StoreFacts {
            vars: self.vars,
            placed: &self.placed,
            hosts: &self.hosts,
            adopted: self.adopt.as_ref().map(|a| (a.v, a.vdb)),
            owned: None,
            assumed: &self.assumed,
        })
    }

    /// Loop `b`'s header verdict (`hoist::hoistable`), or `None` where none is asked: in a
    /// generator, whose locals live in its frame between resumes, or under
    /// `LOFT_NO_VECTOR_HOIST=1`.  The C keeps a header only where the verdict says so, so it
    /// keeps what native's gate enforces: `@FR-R-InPlace` (only in-place sets run in a held
    /// loop) and `@FR-R-Callee` (a callee is admitted as its own writes are).
    fn verdict(&mut self, b: &Block) -> Option<crate::opt::hoist::LoopHoist> {
        // A twin and a region body (`@FR-R-Apart` instance 2) are emitted with the hoists off.
        if self.gen_elem.is_some()
            || self.lean()
            || std::env::var("LOFT_NO_VECTOR_HOIST").is_ok_and(|v| v != "0")
            || self.av_any()
        {
            return None;
        }
        let sw = self.cx.switches;
        let tiers = crate::opt::writes::HoistTiers {
            in_place: !sw.write_hoist_disabled,
            scalars: !sw.scalar_hoist_disabled,
            push: !sw.push_hoist_disabled,
            mint: !sw.mint_hoist_disabled,
            record_push: !sw.record_push_disabled,
            heap_push: !sw.heap_record_push_disabled,
            rebound_movers: !sw.rebound_mover_disabled,
            text_set: false,
            address_only: false,
        };
        let facts = self.store_facts();
        let v =
            self.cx
                .facts
                .borrow_mut()
                .fn_hoist(!sw.callee_inputs_disabled, self.cx.stores, |fx| {
                    crate::opt::hoist::hoistable(
                        b,
                        self.cx.data,
                        self.cx.stores,
                        self.d,
                        fx,
                        tiers,
                        None,
                        facts.as_ref(),
                    )
                });
        // `@FR-R-Header`'s rebind clause: a bare vector the loop rebinds by navigating, held
        // apart and derived again after each rebind (`refresh_rebound_header`).
        let mut v = v;
        let rebound = self.cx.facts.borrow_mut().fn_stores(|fx| {
            crate::opt::hoist::rebound_apart_headers(
                b,
                self.cx.data,
                self.d,
                facts.as_ref(),
                fx,
                None,
            )
        });
        // Held alone — as the apart clause holds its own — the stores they live in grow
        // nowhere in the loop, so each carries its base; beside a verdict that holds other
        // paths the base is that verdict's to judge (`kept_bases`).
        let alone = v.vectors.is_empty()
            && v.pushes.is_empty()
            && v.mint_pushes.is_empty()
            && v.scalars.is_empty();
        for (path, expr) in rebound {
            if !v.vectors.iter().any(|(p, _)| *p == path) {
                v.vectors.push((path, expr));
            }
        }
        if alone && !v.vectors.is_empty() {
            v.growth_free = true;
        }
        // `@FR-R-Header`'s growth half: in a loop that holds nothing but apart headers, a bare
        // vector this activation owns alone that the loop grows through statements of its own
        // level, held with its base and derived again after each (`refresh_grown_header`).
        let mut pending = Vec::new();
        if v.pushes.is_empty()
            && v.mint_pushes.is_empty()
            && v.scalars.is_empty()
            && (v.vectors.is_empty() || v.growth_free)
        {
            let grown = self.cx.facts.borrow_mut().fn_stores(|fx| {
                crate::opt::hoist::grown_apart_headers(
                    b,
                    self.cx.data,
                    self.d,
                    facts.as_ref(),
                    fx,
                    None,
                )
            });
            for (path, expr) in grown {
                if !v.vectors.iter().any(|(p, _)| *p == path) {
                    pending.push(path.clone());
                    v.vectors.push((path, expr));
                    v.growth_free = true;
                }
            }
        }
        // `@FR-R-Apart`: a path rooted at a value held apart names no record, so it takes no
        // header, base, push header or held scalar; the loop's other paths keep theirs.
        // `@FR-R-DeferredCopy`: a deferred local, and a view derived from one, moves to its copy
        // at a copy point, so no header is held for a path rooted at either.
        if !self.dc.vars.is_empty() {
            v.vectors.retain(|(p, _)| !self.dc_root(p.0));
            v.pushes.retain(|(p, _)| !self.dc_root(p.0));
            v.mint_pushes.retain(|(p, _)| !self.dc_root(p.0));
        }
        if self.apr_any() {
            v.vectors.retain(|(p, _)| !self.apr_holds(p.0));
            v.pushes.retain(|(p, _)| !self.apr_holds(p.0));
            v.mint_pushes.retain(|(p, _)| !self.apr_holds(p.0));
            v.scalars.retain(|(k, _)| !self.apr_holds(k.0));
        }
        self.pending_grown = pending;
        Some(v)
    }

    /// Per held vector of `v`, whether its base stays valid for the loop's extent: every one
    /// in a loop that grows no store, else each whose store is proven apart from every store
    /// the loop grows (`StoreFacts::distinct`), as native's `begin_vector_hoist` decides.
    fn kept_bases(&self, v: &crate::opt::hoist::LoopHoist) -> Vec<bool> {
        if v.growth_free {
            return vec![true; v.vectors.len()];
        }
        let facts = self.store_facts();
        v.vectors
            .iter()
            .map(|(p, _)| {
                !v.movers.is_empty()
                    && facts
                        .as_ref()
                        .is_some_and(|f| v.movers.iter().all(|m| f.distinct(p.0, *m)))
            })
            .collect()
    }

    /// `@FR-R-Alias`'s versioned clause, as native's `distinct_version`: when loop `lp` grows
    /// this function's return buffer and would hold more headers if each parameter's store were
    /// apart from the buffer's, answer the pairs to test at run time and the pairs the tested
    /// copy may assume apart.  `None` for a loop that gains nothing, cannot be copied (a
    /// `yield`, a `par`, a function-value call), or under `LOFT_NO_DISTINCT_VERSION=1`.
    #[expect(clippy::type_complexity, reason = "two pair lists, named in the doc")]
    fn distinct_version(&mut self, lp: &Block) -> Option<(Vec<(u16, u16)>, Vec<(u16, u16)>)> {
        let sw = self.cx.switches;
        if self.lean()
            || sw.distinct_version_disabled
            || sw.distinct_growth_disabled
            || !self.assumed.is_empty()
            || lp.operators.iter().any(|op| {
                op.any_node(&mut |n| {
                    matches!(
                        n,
                        Value::Yield(_) | Value::Parallel(_) | Value::CallRef(_, _)
                    )
                })
            })
        {
            return None;
        }
        let data = self.cx.data;
        let rb = crate::opt::attrs::retbuf_var(data, self.d)?;
        let adopted = self
            .adopt
            .as_ref()
            .filter(|a| a.buf == rb)
            .map(|a| (a.v, a.vdb));
        let bufs: Vec<u16> = std::iter::once(rb)
            .chain(adopted.into_iter().flat_map(|(v, vdb)| [v, vdb]))
            .collect();
        let tested = adopted.map_or(rb, |(v, _)| v);
        let vars = self.vars;
        let params: Vec<u16> = (0..vars.count())
            .filter(|&v| vars.is_argument(v) && v != rb && crate::data::is_dbref(vars.tp(v).base()))
            .collect();
        if params.is_empty() {
            return None;
        }
        let plain = self.verdict(lp)?;
        let grows = crate::opt::hoist::mover_roots(&lp.operators, data, self.cx.stores, vars)
            .iter()
            .any(|&m| chain_reaches(vars, m, &bufs));
        if plain
            .pushes
            .iter()
            .chain(plain.mint_pushes.iter())
            .all(|(p, _)| !bufs.contains(&p.0))
            && !plain.movers.iter().any(|m| bufs.contains(m))
            && !grows
        {
            return None;
        }
        let assumed: Vec<(u16, u16)> = params
            .iter()
            .flat_map(|&p| bufs.iter().map(move |&b| (p, b)))
            .collect();
        self.assumed.clone_from(&assumed);
        let versioned = self.verdict(lp);
        self.assumed.clear();
        let versioned = versioned?;
        // A path counts only when no enclosing frame holds it already.
        let mut gained: Vec<u16> = Vec::new();
        for (p, _) in &versioned.vectors {
            if !plain.vectors.iter().any(|(q, _)| q == p)
                && self.held_path(p).is_none()
                && let Some(r) = param_root(vars, p.0, &params)
                && !gained.contains(&r)
            {
                gained.push(r);
            }
        }
        if gained.is_empty() {
            return None;
        }
        let mut tests: Vec<(u16, u16)> = Vec::new();
        let mut pairs: Vec<(u16, u16)> = Vec::new();
        for r in gained {
            if !tests.contains(&(r, tested)) {
                tests.push((r, tested));
            }
            for &b in &bufs {
                if !pairs.contains(&(r, b)) {
                    pairs.push((r, b));
                }
            }
        }
        Some((tests, pairs))
    }

    /// `@FR-R-PushFill`'s window clause, as the Rust writer's `push_reserve`: before a COUNTED
    /// push loop (`hoist::push_loop`) whose pushes nothing else in the body can observe
    /// (`hoist::push_window_ok`: the root exclusive, the other statements naming no store it
    /// may view and writing none), reserve the loop's pushes once and open a `loft_win` on the
    /// vector; every push of the path then goes through it, its per-push pre-allocation is
    /// the reservation's, and the length is written once at the loop's exit.  A reservation
    /// is capacity, observably nothing.  `LOFT_NO_PUSH_FILL=1` / `LOFT_NO_PUSH_WINDOW=1` open
    /// none, as on native.  Answers whether a window was opened.
    fn open_window(&mut self, lp: &Block, ind: usize) -> Result<bool, String> {
        let env_on = |k: &str| std::env::var(k).is_ok_and(|v| v != "0");
        if self.gen_elem.is_some()
            || self.lean()
            || env_on("LOFT_NO_PUSH_FILL")
            || env_on("LOFT_NO_PUSH_WINDOW")
            || self.av_any()
        {
            return Ok(false);
        }
        let Some(p) = self.window_loop(lp) else {
            return self.deep_window(lp, ind);
        };
        // A push window on a value held apart (`@FR-R-Apart`) has no record to open.
        if self.apr_holds(p.path.0) {
            return Ok(false);
        }
        // `@FR-R-AppendTwin`'s window clause: a twin's buffer is already under its caller's
        // window, so the loop takes a local copy of THAT window — held in registers across the
        // loop's calls, where the caller's is behind a pointer — and gives it back at the loop's
        // one exit.  Any other path already windowed keeps its window.
        if let Some((parent, pv)) = self
            .windows
            .iter()
            .find(|(q, _, _, _)| *q == p.path)
            .map(|(_, w, pv, _)| (w.clone(), pv.clone()))
        {
            if parent != "(*loft_apw)" {
                return Ok(false);
            }
            let w = format!("pw{}", self.decls.len() + 1);
            self.decls
                .push(format!("loft_win {w} = {{ 0, 0, 0, 0, 0xFFFF }};"));
            self.line(ind, &format!("{w} = {parent};"));
            self.window_parents.insert(w.clone(), parent);
            self.window_record_flag(&w, ind);
            self.windows.push((p.path, w, pv, p.size));
            return Ok(true);
        }
        let n = self.decls.len() + 1;
        let (w, pv) = (format!("pw{n}"), format!("pv{n}"));
        self.decls
            .push(format!("loft_win {w} = {{ 0, 0, 0, 0, 0xFFFF }};"));
        self.decls
            .push(format!("loft_ref {pv} = {{ 0xFFFF, 0, 0, 0 }};"));
        let vector = self.expr(&p.vector, ind)?;
        self.line(ind, &format!("{pv} = {};", as_ref(vector)?));
        // The trip count: the range's end less its start (the `next` counter, or the index
        // the loop steps from plus one), plus one for an inclusive range — checked, so a
        // count that does not fit reserves nothing.
        let hi = self.expr(p.hi, ind)?;
        let hi = as_int(hi)?;
        let lo = match p.next_var {
            Some(nx) => self.var(nx),
            None => format!("loft_add(cx, {}, INT64_C(1))", self.var(p.index_var)),
        };
        let incl = u8::from(p.inclusive);
        self.flush(ind);
        self.line(
            ind,
            &format!(
                "loft_vec_reserve_more(cx, {pv}, loft_mul(cx, loft_add(cx, loft_sub(cx, {hi}, {lo}), INT64_C({incl})), INT64_C({})), {});",
                p.pushes, p.size
            ),
        );
        self.line(ind, &format!("{w} = loft_win_of(cx, {pv}, {});", p.size));
        self.window_record_flag(&w, ind);
        self.windows.push((p.path, w, pv, p.size));
        Ok(true)
    }

    /// `@FR-R-PushFill`'s HASH CLAUSE (@C150): a counted loop inserting
    /// records into one hash local (`hoist::hash_fill_loop`) reserves its table for
    /// `len(h) + inserts × trip count` before it runs, so the fill never rehashes on the way.
    /// A reservation is capacity only: length, entries and order are the plain fill's.  An
    /// absent hash, a count that does not fit and an empty range reserve nothing.
    /// `LOFT_NO_PUSH_FILL=1` / `LOFT_NO_HASH_RESERVE=1` reserve nothing.
    fn hash_reserve(&mut self, lp: &Block, ind: usize) -> Result<(), String> {
        let env_on = |k: &str| std::env::var(k).is_ok_and(|v| v != "0");
        if self.gen_elem.is_some()
            || self.lean()
            || env_on("LOFT_NO_PUSH_FILL")
            || env_on("LOFT_NO_HASH_RESERVE")
        {
            return Ok(());
        }
        let Ok((hf, hi)) = crate::opt::hoist::hash_fill_loop(lp, self.cx.data, self.cx.stores)
        else {
            return Ok(());
        };
        let hi = as_int(self.expr(hi, ind)?)?;
        let lo = match hf.next {
            Some(nx) => self.var(nx),
            None => format!("loft_add(cx, {}, INT64_C(1))", self.var(hf.index)),
        };
        let incl = u8::from(hf.inclusive);
        let h = self.var(hf.hash);
        // The table row the reservation reads (its keys and element stride).
        self.cx.name_types();
        self.cx.describe_type(hf.tp);
        self.flush(ind);
        self.line(
            ind,
            &format!(
                "{{ int64_t pn = loft_add(cx, loft_sub(cx, {hi}, {lo}), INT64_C({incl})); if (pn > 0 && pn != LOFT_NULL && {h}.store_nr != 0xFFFF && {h}.rec != 0) loft_hash_reserve(cx, loft_types, {}, {h}, loft_add(cx, loft_hash_len(cx, {h}), loft_mul(cx, pn, INT64_C({})))); }}",
                self.cx.type_number(hf.tp),
                hf.per_pass
            ),
        );
        crate::rewrite_census::fired("R-PushFill/hash", 1);
        Ok(())
    }

    /// `@FR-R-PushFill`'s DEEP window clause, as native's `deep_window`: a loop whose scalar
    /// pushes, at any depth, reach ONE path no enclosing window holds, where
    /// `hoist::deep_window_ok` admits it — the root exclusive, nothing else in the body naming
    /// it or writing a store, no exit but the loop's own end — pushes through a window opened
    /// with no reservation: a push that does not fit takes the window's growth arm.
    /// `@FR-Col-Capacity` through a loop window: a pre-allocation acts only while the vector
    /// has no record, and a loop window admits pushes alone, so a vector with a record when
    /// the loop begins keeps one through it (growth moves the record, never drops it).  The
    /// prelude asks once, `pr_<window>`, and each pre-allocation in the body runs only under
    /// it: invariant, so the compiler takes the test out of the loop and the window stays in
    /// registers (bench 14 `push` +62 % with the call in every pass, the address of the window
    /// taken).  A flag set runs every pre-allocation as before, which itself tests the record.
    fn window_record_flag(&mut self, w: &str, ind: usize) {
        self.decls.push(format!("int pr_{w} = 0;"));
        self.line(ind, &format!("pr_{w} = {w}.rec == 0;"));
        self.window_flags.insert(w.to_string());
    }

    fn deep_window(&mut self, lp: &Block, ind: usize) -> Result<bool, String> {
        let env_on = |k: &str| std::env::var(k).is_ok_and(|v| v != "0");
        if env_on("LOFT_NO_DEEP_WINDOW") || self.lean() {
            return Ok(false);
        }
        let data = self.cx.data;
        let mut paths: Vec<(crate::opt::writes::PathKey, Value, u32)> = Vec::new();
        for op in &lp.operators {
            op.any_node(&mut |n| {
                if let Value::Call(d, args) = n
                    && (*d as usize) < data.definitions.len()
                    && let Some(fp) =
                        crate::opt::writes::fused_push(data, data.def(*d).name(), args)
                    && !paths.iter().any(|(p, _, _)| *p == fp.path)
                    && !self.apr_holds(fp.path.0)
                {
                    paths.push((fp.path, fp.vector.clone(), fp.size));
                }
                false
            });
        }
        let [(path, vector, size)] = paths.as_slice() else {
            return Ok(false);
        };
        if self.windows.iter().any(|(p, _, _, _)| p == path) {
            return Ok(false);
        }
        let facts = self.store_facts();
        let ok = self.cx.facts.borrow_mut().fn_stores(|fx| {
            crate::opt::hoist::deep_window_ok(
                lp,
                path,
                data,
                self.d,
                Some(self.cx.stores),
                fx,
                facts.as_ref(),
            )
        });
        if ok.is_err() {
            return Ok(false);
        }
        let (path, vector, size) = (path.clone(), vector.clone(), *size);
        let n = self.decls.len() + 1;
        let (w, pv) = (format!("pw{n}"), format!("pv{n}"));
        self.decls
            .push(format!("loft_win {w} = {{ 0, 0, 0, 0, 0xFFFF }};"));
        self.decls
            .push(format!("loft_ref {pv} = {{ 0xFFFF, 0, 0, 0 }};"));
        let v = self.expr(&vector, ind)?;
        self.line(ind, &format!("{pv} = {};", as_ref(v)?));
        self.flush(ind);
        self.line(ind, &format!("{w} = loft_win_of(cx, {pv}, {size});"));
        self.window_record_flag(&w, ind);
        crate::rewrite_census::fired("R-PushFill", 1);
        self.windows.push((path, w, pv, size));
        Ok(true)
    }

    /// The counted loop `lp` a window is admitted for: scalar pushes (`hoist::push_loop`,
    /// `push_window_ok`), or record mint groups (`hoist::mint_loop`, `mint_window_ok`, under
    /// `LOFT_NO_RECORD_PUSH` / `LOFT_NO_HEAP_RECORD_PUSH` as on native).  A path an enclosing
    /// loop holds a window on is served by that window: a reservation would move its record.
    fn window_loop<'b>(&mut self, lp: &'b Block) -> Option<WindowLoop<'b>> {
        use crate::opt::push_window as hoist;
        let env_on = |k: &str| std::env::var(k).is_ok_and(|v| v != "0");
        let data = self.cx.data;
        let open = |w: &Self, path: &crate::opt::writes::PathKey| {
            w.windows.iter().any(|(p, _, _, _)| p == path)
        };
        if let Some(p) = hoist::push_loop(lp, data) {
            if p.fill.is_some() || open(self, &p.path) {
                return None;
            }
            self.cx
                .facts
                .borrow_mut()
                .fn_stores(|fx| {
                    hoist::push_window_ok(lp, &p, data, self.d, Some(self.cx.stores), fx)
                })
                .ok()?;
            return Some(WindowLoop {
                path: p.path,
                vector: std::borrow::Cow::Borrowed(p.vector),
                hi: p.hi,
                index_var: p.index_var,
                next_var: p.next_var,
                inclusive: p.inclusive,
                pushes: p.pushes,
                size: p.size,
            });
        }
        if env_on("LOFT_NO_RECORD_PUSH") {
            return None;
        }
        let (m, hi) = hoist::mint_loop(
            lp,
            data,
            self.cx.stores,
            self.vars,
            !env_on("LOFT_NO_HEAP_RECORD_PUSH"),
        )
        .ok()?;
        if open(self, &m.path) {
            return None;
        }
        self.cx
            .facts
            .borrow_mut()
            .fn_stores(|fx| hoist::mint_window_ok(lp, &m, data, self.d, Some(self.cx.stores), fx))
            .ok()?;
        Some(WindowLoop {
            path: m.path,
            vector: std::borrow::Cow::Owned(m.vector),
            hi,
            index_var: m.index_var,
            next_var: m.next_var,
            inclusive: m.inclusive,
            pushes: m.mints_per_pass,
            size: m.size,
        })
    }

    /// `@FR-R-CompleteWrite` — does every mint of element type `tp` in this function write it
    /// completely?  Then the default image a fresh element is filled with writes nothing that
    /// survives, and the copy is left out.  Decided in the IR and stored on the function
    /// (`Definition::no_prefill`, `opt::complete_write`); a record copy into a field of such an
    /// element is flagged a fresh copy there, whose null arm writes the field's defaults.
    fn mint_complete(&self, tp: u16) -> bool {
        self.cx.data.def(self.d).no_prefill.mints.contains(&tp)
    }

    /// The null arm of a copy into a fresh destination (`@C137`): for a
    /// null `src`, the type's default image into `dst`, as `Stores::copy_null_into` writes it
    /// on the other backends.  `None` where the C runtime's own null arm (a zero fill) is that.
    fn fresh_null_arm(&mut self, args: &[Value], dst: &str) -> Option<String> {
        let sub = self.fresh_default_tp(args)?;
        let (image, n) = self.cx.default_image(sub);
        Some(format!("loft_fill(cx, {dst}, {image}, {n});"))
    }

    /// The type whose default image a null source writes into this copy's destination, or
    /// `None` where the runtime's own null arm is right: a copy flagged `COPY_FRESH_DEST` into a
    /// STRUCT whose default is not all zero bytes — `Stores::copy_null_into` writes the default
    /// walk there (a nullable field's null), where the C runtime's null arm only
    /// zeroes.  The IR flags each copy into a field of an element it mints without the prefill
    /// (`opt::complete_write`), so that element's fields take this arm too.
    fn fresh_default_tp(&mut self, args: &[Value]) -> Option<u16> {
        let Value::Int(raw) = args.get(2)?.unspan() else {
            return None;
        };
        let raw = u16::try_from(*raw).ok()?;
        if raw & crate::keys::COPY_FRESH_DEST == 0 {
            return None;
        }
        let tp = raw & crate::keys::COPY_TP_MASK;
        (matches!(
            self.cx.stores.types[tp as usize].parts,
            crate::database::Parts::Struct(_)
        ) && !self.cx.default_is_zero(tp))
        .then_some(tp)
    }

    /// A push, or its pre-allocation, onto a path an enclosing loop holds a window on: the
    /// element's bytes as the ordinary push writes them, through the window.  `None` for any
    /// other operator.
    fn windowed(&mut self, name: &str, args: &[Value], ind: usize) -> Result<Option<E>, String> {
        let data = self.cx.data;
        let by_path = |w: &Self, path: &crate::opt::writes::PathKey| {
            w.windows
                .iter()
                .find(|(p, _, _, _)| p == path)
                .map(|(_, w, pv, size)| (w.clone(), pv.clone(), *size))
        };
        let window_of = |w: &Self, v: &Value| {
            let path = crate::opt::writes::vector_path(data, v)?;
            by_path(w, &path)
        };
        // `@FR-Col-Capacity`: the reservation is exact through the window too, as the bytecode
        // and the push header (`loft_ph_prealloc`) make it — it claims only while the vector has
        // no record, so a window over one tests and goes on.
        if name == "OpPreAllocVector" {
            let Some((w, pv, _)) = args.first().and_then(|v| window_of(self, v)) else {
                return Ok(None);
            };
            let [_, count, size] = args else {
                return Err("OpPreAllocVector without its count and size".into());
            };
            let count = Self::literal(count, "count")?;
            let size = Self::literal(size, "element size")?;
            let call = format!("loft_win_prealloc(cx, &{w}, {pv}, {count}, {size})");
            let call = if self.window_flags.contains(&w) {
                format!("(LOFT_UNLIKELY(pr_{w}) ? {call} : (void) 0)")
            } else {
                call
            };
            return Ok(Some(E::new(call, K::Void)));
        }
        if matches!(name, "OpNewRecord" | "OpNewRecordNP" | "OpFinishRecord")
            && let Some(t) =
                crate::opt::writes::mint_target(data, self.cx.stores, name, args, self.vars)
            && let Some((w, pv, size)) = by_path(self, &t.path)
        {
            if name == "OpFinishRecord" {
                return Ok(Some(E::new(
                    format!("loft_win_finish(cx, &{w}, {pv}, {size})"),
                    K::Void,
                )));
            }
            let elem = self.cx.stores.content(t.vector_tp);
            let ptp = u16::try_from(Self::literal(&args[1], "type")?)
                .map_err(|_| "a type number out of range")?;
            let site = format!("{}:{w}", data.def(self.d).original_name());
            let e = self.temp(CType::Ref);
            self.line(
                ind,
                &format!(
                    "{e} = (LOFT_PROVED(loft_win_same(cx, {w}, {pv}, {size}), {}), loft_win_slot(cx, &{w}, {pv}, {size}));",
                    c_string(&site)
                ),
            );
            if !(name == "OpNewRecordNP" || self.mint_complete(ptp)) {
                let (image, n) = self.cx.default_image(elem);
                self.line(ind, &format!("loft_fill(cx, {e}, {image}, {n});"));
            }
            return Ok(Some(E::new(e, K::Ref)));
        }
        let Some(fp) = crate::opt::writes::fused_push(data, name, args) else {
            return Ok(None);
        };
        let Some((w, pv, _)) = window_of(self, fp.vector) else {
            return Ok(None);
        };
        let val = self.expr(fp.val, ind)?;
        let (put, bits) = match name {
            "OpPushInt" => ("loft_win_put8", format!("(uint64_t) {}", as_int(val)?)),
            "OpPushFloat" => (
                "loft_win_put8",
                format!("loft_f64_bits(cx, {})", as_float(val)?),
            ),
            "OpPushSingle" => (
                "loft_win_put4",
                format!("loft_f32_bits(cx, {})", as_single(val)?),
            ),
            "OpPushInt4" => ("loft_win_put4", i4_bits(val)?),
            "OpPushCharacter" => ("loft_win_put4", as_char(val)?),
            "OpPushBoolean" => ("loft_win_put1", as_bool(val)?),
            "OpPushEnum" => ("loft_win_put1", as_enum(val)?),
            "OpPushByte" => {
                let min = Self::literal(
                    fp.bias.ok_or("a byte push without its minimum")?,
                    "byte minimum",
                )?;
                (
                    "loft_win_put1",
                    format!("loft_byte_raw(cx, {min}, {})", as_int(val)?),
                )
            }
            _ => return Ok(None),
        };
        let site = format!("{}:{w}", data.def(self.d).original_name());
        Ok(Some(E::new(
            format!(
                "(LOFT_PROVED(loft_win_same(cx, {w}, {pv}, {}), {}), {put}(cx, &{w}, {pv}, {bits}))",
                fp.size,
                c_string(&site)
            ),
            K::Void,
        )))
    }

    /// `(R-Header)`'s proof site for a held access: the vector still is what `held` holds.
    /// Checked only under `LOFT_VERIFY`; `((void) 0)` when the vector is not a plain place.
    fn held_proof(&self, v: &Value, held: &str) -> String {
        match self.place_of(v) {
            Some(place) => {
                let site = format!("{}:{held}", self.cx.data.def(self.d).original_name());
                format!(
                    "LOFT_PROVED(loft_vh_same(cx, {held}, {place}), {})",
                    c_string(&site)
                )
            }
            None => "((void) 0)".into(),
        }
    }

    /// A vector path as a C expression with no statement before it: a variable, or fields of one.
    fn place_of(&self, v: &Value) -> Option<String> {
        match v.unspan() {
            Value::Var(var) if self.shapes[*var as usize] == CType::Ref => Some(self.var(*var)),
            Value::Call(d, a) if a.len() == 3 && self.cx.data.def(*d).name() == "OpGetField" => {
                let Value::Int(fld) = a[1].unspan() else {
                    return None;
                };
                Some(format!("loft_field(cx, {}, {fld})", self.place_of(&a[0])?))
            }
            _ => None,
        }
    }

    /// The `loft_vh` an enclosing loop holds for vector expression `v`, if any, as the
    /// expression an access reads: the header itself, or under growth the header with its
    /// base derived again (`loft_vh_fresh`).
    fn held_vector(&self, v: &Value) -> Option<String> {
        let path = crate::opt::writes::vector_path(self.cx.data, v)?;
        self.held_path(&path)
    }

    fn held_path(&self, path: &crate::opt::writes::PathKey) -> Option<String> {
        self.headers
            .iter()
            .rev()
            .flat_map(|f| f.iter())
            .find(|(p, _, _)| p == path)
            .map(|(_, h, base)| {
                if *base {
                    h.clone()
                } else {
                    format!("loft_vh_fresh(cx, {h})")
                }
            })
    }

    /// The header an element READ of `v` goes through: a held vector header, or — `@FR-R-Push`'s
    /// read clause — the push header an enclosing loop holds for the path, seen as one
    /// (`loft_ph_vh`: the record and length it keeps current, the base derived from the record).
    /// Only reads take the push header: a write, a length or a clause that asks whether a path
    /// is held keeps `held_vector`.  `LOFT_NO_PUSH_HEADER_READ=1` reads the plain way.
    fn read_header(&self, v: &Value) -> Option<String> {
        if let Some(h) = self.held_vector(v) {
            return Some(h);
        }
        if std::env::var("LOFT_NO_PUSH_HEADER_READ").is_ok_and(|x| x != "0") {
            return None;
        }
        let path = crate::opt::writes::vector_path(self.cx.data, v)?;
        let (h, _) = self.push_head(&path)?;
        Some(format!("loft_ph_vh(cx, &{h})"))
    }

    /// The reader of a field at a known address (`loft_pa_*`) for a store getter: a narrow
    /// read's encoding is decoded by the reader its store getter uses, the null address
    /// answering null.
    fn pa_reader(name: &str) -> Option<(&'static str, K)> {
        Some(match name {
            "OpGetInt" => ("loft_pa_i64", K::Int),
            "OpGetFloat" => ("loft_pa_f64", K::Float),
            "OpGetSingle" => ("loft_pa_f32", K::Single),
            "OpGetEnum" => ("loft_pa_enum", K::Enum),
            // @PLN217 — a 32-bit build reads a 4-byte field as the `int32_t` it is.
            "OpGetInt4" if super::width32_c() => ("loft_pa_int4_32", K::Int32),
            "OpGetInt4" => ("loft_pa_int4", K::Int),
            "OpGetInt4Raw" => ("loft_pa_int4_raw", K::Int),
            "OpGetInt4Full" => ("loft_pa_int4_full", K::Int),
            "OpGetByte" => ("loft_pa_byte", K::Int),
            "OpGetByteNullable" => ("loft_pa_byte_nullable", K::Int),
            "OpGetShort" => ("loft_pa_short", K::Int),
            "OpGetShortRaw" | "OpGetShortFull" => ("loft_pa_short_raw", K::Int),
            "OpGetBoolean" => ("loft_pa_bool", K::Bool),
            _ => return None,
        })
    }

    /// An element access of a held vector: `OpGetVector(v, size, i)` itself, or a scalar read
    /// or in-place write of a field of one — through the held base.  `None` for any other.
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per held access: the read, the guarded read, the field read and write"
    )]
    fn held_access(&mut self, name: &str, args: &[Value], ind: usize) -> Result<Option<E>, String> {
        // The element read, and — `@FR-E-Report` — the site an unguarded one (`OpGetVector`,
        // not its `Nullable` twin) reports a missing element at, as `_at` and its arguments.
        // The element read's parts are the IR nodes themselves, never copies: a rewrite keyed on
        // a node's address (`@FR-R-GuardedChain`'s admitted operators in the index) must meet
        // the node it admitted.
        fn held_elem<'v>(
            data: &crate::data::Data,
            v: &'v Value,
        ) -> Option<(&'v Value, &'v Value, &'v Value, bool)> {
            match v.unspan() {
                Value::Call(d, a) if a.len() == 3 => {
                    let n = data.def(*d).name();
                    (n == "OpGetVector" || n == "OpGetVectorNullable")
                        .then(|| (&a[0], &a[1], &a[2], n == "OpGetVector"))
                }
                _ => None,
            }
        }
        let data = self.cx.data;
        let elem = |v| held_elem(data, v);
        let here = self.site();
        let at = |report: bool| {
            if report {
                ("_at", format!(", {here}"))
            } else {
                ("", String::new())
            }
        };
        match (name, args) {
            ("OpGetVector" | "OpGetVectorNullable", [v, size, idx]) => {
                let Some(h) = self.read_header(v) else {
                    return Ok(None);
                };
                let size = Self::literal(size, "element size")?;
                if let Some(i) = self.counter_index(idx, &h) {
                    let proof = self.held_proof(v, &h);
                    // @decline-owed: in a loop that grows a store (a push, a mint through a
                    //   push header or not, a text set), a held path whose store is not proven
                    //   apart from every store grown (`StoreFacts::distinct`) keeps its header
                    //   without the base; a path a push header or a generator's persistent
                    //   field holds; a fused read whose index is no counter proven inside the
                    //   held vector
                    crate::rewrite_census::fired("R-Base/counter", 1);
                    return Ok(Some(E::new(
                        format!("({proof}, loft_vh_at_ref(cx, {h}, {size}, {i}))"),
                        K::Ref,
                    )));
                }
                let i = self.expr(idx, ind)?;
                let guard = self.guard_index(idx);
                if guard == Some(true) {
                    let i = as_wint(i)?;
                    let proof = self.held_proof(v, &h);
                    return Ok(Some(E::new(
                        format!("({proof}, loft_vh_at_ref(cx, {h}, {size}, {i}))"),
                        K::Ref,
                    )));
                }
                let (i, nn) = if guard.is_some() {
                    (as_wint(i)?, "_lt")
                } else {
                    self.index_arg(idx, i)?
                };
                let proof = self.held_proof(v, &h);
                let (at, tail) = at(name == "OpGetVector");
                Ok(Some(E::new(
                    format!("({proof}, loft_vh_get{at}{nn}(cx, {h}, {size}, {i}{tail}))"),
                    K::Ref,
                )))
            }
            ("OpLengthVector", [v]) => Ok(self
                .held_vector(v)
                .map(|h| E::new(format!("((loft_int) {h}.len)"), wint()))),
            ("OpGetInt" | "OpGetFloat", [inner, fld]) => {
                let Some((vec, size, idx, report)) = elem(inner) else {
                    return Ok(None);
                };
                let Some(held) = self.read_header(vec) else {
                    return Ok(None);
                };
                let size = Self::literal(size, "element size")?;
                let fld = Self::literal(fld, "field")?;
                let versioned = self.version_raw(args);
                // A proven index is its own C expression: the operand is not written at all.
                if !versioned && let Some(i) = self.counter_index(idx, &held) {
                    let (f, k) = if name == "OpGetInt" {
                        ("loft_vh_at_int", K::Int)
                    } else {
                        ("loft_vh_at_float", K::Float)
                    };
                    let proof = self.held_proof(vec, &held);
                    crate::rewrite_census::fired("R-Base/counter", 1);
                    return Ok(Some(E::new(
                        format!("({proof}, {f}(cx, {held}, {size}, {i}, {fld}))"),
                        k,
                    )));
                }
                let index = self.expr(idx, ind)?;
                if versioned {
                    let index = as_wint(index)?;
                    let code = version::version_access(name, &held, size, fld, &index, None);
                    let k = if name == "OpGetInt" { K::Int } else { K::Float };
                    return Ok(Some(E::new(code, k)));
                }
                let guard = self.guard_index(idx);
                if guard == Some(true) {
                    let f = if name == "OpGetInt" {
                        "loft_vh_at_int"
                    } else {
                        "loft_vh_at_float"
                    };
                    let k = if name == "OpGetInt" { K::Int } else { K::Float };
                    let i = as_wint(index)?;
                    let proof = self.held_proof(vec, &held);
                    return Ok(Some(E::new(
                        format!("({proof}, {f}(cx, {held}, {size}, {i}, {fld}))"),
                        k,
                    )));
                }
                if let Some(fits) = self.grid_index(idx, &held) {
                    let (raw, checked, k) = if name == "OpGetInt" {
                        ("loft_vh_at_int", "loft_vh_get_int", K::Int)
                    } else {
                        ("loft_vh_at_float", "loft_vh_get_float", K::Float)
                    };
                    let proof = self.held_proof(vec, &held);
                    let i = as_wint(index)?;
                    let (at, tail) = at(report);
                    return Ok(Some(E::new(
                        format!(
                            "({proof}, {fits} ? {raw}(cx, {held}, {size}, {i}, {fld}) : {checked}{at}(cx, {held}, {size}, {i}, {fld}{tail}))"
                        ),
                        k,
                    )));
                }
                let (f, k) = if name == "OpGetInt" {
                    ("loft_vh_get_int", K::Int)
                } else {
                    ("loft_vh_get_float", K::Float)
                };
                let proof = self.held_proof(vec, &held);
                let (at, tail) = at(report);
                let (index, nn) = if guard.is_some() {
                    (as_wint(index)?, "_lt")
                } else {
                    self.index_arg(idx, index)?
                };
                // The plain read through a loop's push header takes the header itself
                // (`loft_ph_get_*`), not a view built per read.
                if at.is_empty()
                    && nn.is_empty()
                    && let Some(ph) = held
                        .strip_prefix("loft_ph_vh(cx, &")
                        .and_then(|r| r.strip_suffix(')'))
                {
                    let f = f.replacen("loft_vh_", "loft_ph_", 1);
                    crate::rewrite_census::fired("R-Push/read", 1);
                    return Ok(Some(E::new(
                        format!("({proof}, {f}(cx, &{ph}, {size}, {index}, {fld}))"),
                        k,
                    )));
                }
                Ok(Some(E::new(
                    format!("({proof}, {f}{at}{nn}(cx, {held}, {size}, {index}, {fld}{tail}))"),
                    k,
                )))
            }
            // A narrow field of a held element (`u8`, `i32`, a `single`, an enum, a `boolean`): its address
            // through the held base — null outside the vector — decoded as a record pointer's
            // field is (`pa_reader`), with no store lookup per read.
            (
                "OpGetSingle" | "OpGetEnum" | "OpGetInt4" | "OpGetInt4Raw" | "OpGetInt4Full"
                | "OpGetBoolean",
                [inner, fld],
            )
            | (
                "OpGetByte" | "OpGetByteNullable" | "OpGetShort" | "OpGetShortRaw"
                | "OpGetShortFull",
                [inner, fld, _],
            ) => {
                let Some((vec, size, idx, report)) = elem(inner) else {
                    return Ok(None);
                };
                let Some(held) = self.read_header(vec) else {
                    return Ok(None);
                };
                let Some((f, k)) = Self::pa_reader(name) else {
                    return Ok(None);
                };
                let size = Self::literal(size, "element size")?;
                let fld = Self::literal(fld, "field")?;
                let proof = self.held_proof(vec, &held);
                let addr = if let Some(i) = self.counter_index(idx, &held) {
                    crate::rewrite_census::fired("R-Base/counter", 1);
                    format!("loft_vh_at_addr(cx, {held}, {size}, {i})")
                } else if self.version_raw(args) {
                    // `@FR-R-Version`'s fast twin: the leaf's precondition proved the index.
                    let index = as_wint(self.expr(idx, ind)?)?;
                    format!("loft_vh_at_addr(cx, {held}, {size}, {index})")
                } else {
                    let index = self.expr(idx, ind)?;
                    let guard = self.guard_index(idx);
                    let (index, nn) = match guard {
                        Some(_) => (as_wint(index)?, "_lt"),
                        None => self.index_arg(idx, index)?,
                    };
                    let (at, tail) = at(report);
                    if guard == Some(true) {
                        format!("loft_vh_at_addr(cx, {held}, {size}, {index})")
                    } else {
                        format!("loft_vh_addr{at}{nn}(cx, {held}, {size}, {index}{tail})")
                    }
                };
                let call = if let [_, _, min] = args {
                    let min = c_long(Self::literal(min, "minimum")?);
                    format!("{f}(cx, {addr}, {fld}, {min})")
                } else {
                    format!("{f}(cx, {addr}, {fld})")
                };
                crate::rewrite_census::fired("R-Header/narrow", 1);
                Ok(Some(E::new(format!("({proof}, {call})"), k)))
            }
            // `@FR-R-Version`'s fast twin writes a boolean element at its proven index; any
            // other boolean write keeps the store's own path.
            ("OpSetBoolean", [inner, fld, val]) if self.version_raw(args) => {
                let Some((vec, size, idx, _)) = elem(inner) else {
                    return Ok(None);
                };
                let Some(held) = self.held_vector(vec) else {
                    return Ok(None);
                };
                let size = Self::literal(size, "element size")?;
                let fld = Self::literal(fld, "field")?;
                let (index, value) = self.two(name, &[idx, val], ind)?;
                let (index, value) = (as_wint(index)?, as_bool(value)?);
                let code = version::version_access(name, &held, size, fld, &index, Some(&value));
                let proof = self.held_proof(vec, &held);
                Ok(Some(E::new(format!("({proof}, {code})"), K::Void)))
            }
            // A 4-byte unsigned element (`u32`) is the same write through the held header, four
            // bytes wide.
            ("OpSetInt" | "OpSetFloat" | "OpSetSingle" | "OpSetInt4Raw", [inner, fld, val]) => {
                let Some((vec, size, idx, report)) = elem(inner) else {
                    return Ok(None);
                };
                let Some(held) = self.held_vector(vec) else {
                    return Ok(None);
                };
                let size = Self::literal(size, "element size")?;
                let fld = Self::literal(fld, "field")?;
                let (index, value) = self.two(name, &[idx, val], ind)?;
                if self.version_raw(args) {
                    let index = as_wint(index)?;
                    let value = match name {
                        "OpSetFloat" => as_float(value)?,
                        "OpSetSingle" => as_single(value)?,
                        _ => as_int(value)?,
                    };
                    let code =
                        version::version_access(name, &held, size, fld, &index, Some(&value));
                    return Ok(Some(E::new(code, K::Void)));
                }
                let (f, put, value) = match name {
                    "OpSetInt" => ("loft_vh_set_int", "loft_vh_put_int", as_int(value)?),
                    "OpSetInt4Raw" => ("loft_vh_set_u32", "loft_vh_put_u32", as_int(value)?),
                    "OpSetSingle" => (
                        "loft_vh_set_single",
                        "loft_vh_put_single",
                        as_single(value)?,
                    ),
                    _ => ("loft_vh_set_float", "loft_vh_put_float", as_float(value)?),
                };
                // `@FR-R-Base`'s counter clause for a WRITE (@C178): the counter of a range over
                // the held vector's own length is inside it, as for a read, so the element is
                // written by the proven put with no index test.
                if let Some(i) = self.counter_index(idx, &held) {
                    let proof = self.held_proof(vec, &held);
                    crate::rewrite_census::fired("R-Base/counter", 1);
                    return Ok(Some(E::new(
                        format!("({proof}, {put}(cx, {held}, {size}, {i}, {fld}, {value}))"),
                        K::Void,
                    )));
                }
                let guard = self.guard_index(idx);
                if guard == Some(true) {
                    let index = as_wint(index)?;
                    let proof = self.held_proof(vec, &held);
                    return Ok(Some(E::new(
                        format!("({proof}, {put}(cx, {held}, {size}, {index}, {fld}, {value}))"),
                        K::Void,
                    )));
                }
                let proof = self.held_proof(vec, &held);
                let (at, tail) = at(report);
                let (index, nn) = if guard.is_some() {
                    (as_wint(index)?, "_lt")
                } else {
                    self.index_arg(idx, index)?
                };
                Ok(Some(E::new(
                    format!(
                        "({proof}, {f}{at}{nn}(cx, {held}, {size}, {index}, {fld}, {value}{tail}))"
                    ),
                    K::Void,
                )))
            }
            _ => Ok(None),
        }
    }

    /// The loop label `depth` loops out from the innermost.
    fn label(&self, depth: u16) -> Result<u32, String> {
        let n = self.loops.len();
        if (depth as usize) < n {
            Ok(self.loops[n - 1 - depth as usize])
        } else {
            Err(format!("a break or continue {depth} loops out of {n}"))
        }
    }

    /// Return `v`'s value (or nothing): copy it out, free the function's texts, return.
    fn ret_value(&mut self, v: Option<&Value>, ind: usize) -> Result<(), String> {
        let v = v.filter(|v| !matches!(v.unspan(), Value::Null));
        if let CType::Tr(_) | CType::TrVec = self.ret {
            return match v {
                Some(v) => self.tr_return(v, ind),
                None => Err("a transient result answered by nothing".into()),
            };
        }
        match (self.ret, v) {
            // A `__wr` twin answers its caller's buffer: nothing to hand back.
            (CType::Void, Some(v))
                if self.work_ret.is_some()
                    && matches!(v.unspan(), Value::Var(p) if Some(*p) == self.work_ret) =>
            {
                self.epilogue(ind);
                self.line(ind, "return;");
            }
            // `@FR-R-BufferReturn`: a null answer is the null text in the caller's buffer.
            (CType::Void, Some(v)) if self.work_ret.is_some() && is_null_text(self.cx.data, v) => {
                let w = self.text_dest(&Value::Var(self.work_ret.unwrap_or_default()))?;
                self.line(
                    ind,
                    &format!("loft_text_set(cx, &{w}, loft_null_text(cx));"),
                );
                self.epilogue(ind);
                self.line(ind, "return;");
            }
            (CType::Void, Some(v)) => {
                self.stmt(v, ind)?;
                self.epilogue(ind);
                self.line(ind, "return;");
            }
            (CType::Void, None) => {
                self.epilogue(ind);
                self.line(ind, "return;");
            }
            (c, v) => {
                let r = self.temp(c);
                match v {
                    Some(v) => self.assign(v, &r, c, ind)?,
                    None => self.null_into(&r, c, ind),
                }
                self.ret_held(&r, ind);
            }
        }
        Ok(())
    }

    /// Return the value temporary `r` already holds, of the function's result shape.
    fn ret_held(&mut self, r: &str, ind: usize) {
        // The result leaves the function: its text buffers — its own, or the ones a tuple
        // holds — move out before the epilogue frees every text the function holds.
        let mut moved = Vec::new();
        match self.ret {
            CType::Text => moved.push(r.to_string()),
            CType::Tuple(id) => self.tuple_text_leaves(r, id, &mut moved),
            _ => {}
        }
        if moved.is_empty() {
            self.epilogue(ind);
            self.line(ind, &format!("return {r};"));
        } else {
            self.line(ind, &format!("{} {r}_out = {r};", held(self.cx, self.ret)));
            for m in moved {
                self.line(ind, &format!("{m}.p = 0;"));
            }
            self.epilogue(ind);
            self.line(ind, &format!("return {r}_out;"));
        }
    }

    /// A value the scopes pass left for the bytecode's evaluation stack: `[value, frees…,
    /// return null]`, where `OpReturn` answers the value still on the stack top.  The
    /// positions of the value and of the return, when `ops` ends that way; the native
    /// writer's `detect_ref_tail_capture` is the same reading.
    fn tail_capture(&self, ops: &[Value]) -> Option<(usize, usize)> {
        if self.ret == CType::Void {
            return None;
        }
        let ret = ops
            .iter()
            .rposition(|o| !matches!(o.unspan(), Value::Line(_)))?;
        let Value::Return(x) = ops[ret].unspan() else {
            return None;
        };
        if !matches!(x.unspan(), Value::Null) && !self.is_free(x) {
            return None;
        }
        let at = ops[..ret]
            .iter()
            .rposition(|o| !matches!(o.unspan(), Value::Line(_)) && !self.is_free(o))?;
        (self.shape_of(&ops[at]).ok() == Some(self.ret)).then_some((at, ret))
    }

    /// A scope-exit free, or the store lock the cleanup window may hold.
    fn is_free(&self, v: &Value) -> bool {
        crate::op_sets::is_release_statement(self.cx.data, v)
    }

    /// Does `v` yield no value — an operator declared with none (`OpClearVector`, the release
    /// a vector local's scope end ends with), or a guarded run of such statements and binds
    /// (`if OpRefIsNull(b) { b = null } else null`, a return buffer's reset)?  A value
    /// block's value is never one, so the releases after it may be any of these.  A user
    /// call is answered by its declared result too; anything else is taken as a value, which
    /// is the shape every block had before.
    fn yields_nothing(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Call(d, _) => {
                (*d as usize) < self.cx.data.definitions.len()
                    && matches!(
                        self.cx.data.def(*d).returned.base(),
                        crate::data::Type::Void
                    )
                    // A generator's step and look are declared with no result, since what they
                    // answer is the item's type: both are values.
                    && !matches!(
                        self.cx.data.def(*d).name(),
                        "OpCoroutineNext" | "OpCursorPeek"
                    )
            }
            // Either branch may be the empty one: a release guard keeps the store in the first
            // (`if OpDistinctStore(b, t.0) null else b = null`).
            Value::If(_, t, e) => {
                let idle = |x: &Value| matches!(x.unspan(), Value::Null);
                let acts =
                    |x: &Value| self.yields_nothing(x) || matches!(x.unspan(), Value::Set(..));
                (idle(e) && acts(t)) || (idle(t) && acts(e))
            }
            Value::Insert(items) => items.iter().all(|i| {
                matches!(i.unspan(), Value::Set(..) | Value::Line(_)) || self.yields_nothing(i)
            }),
            // Who releases what a returned closure captured, settled after the value is taken.
            Value::Block(_) => is_takeover(v),
            _ => false,
        }
    }

    /// `ops` for their effect, returning the value a `tail_capture` names.
    fn ops_stmt(&mut self, ops: &[Value], ind: usize) -> Result<(), String> {
        let Some((at, ret)) = self.tail_capture(ops) else {
            return self.stmts(ops, ind);
        };
        self.stmts(&ops[..at], ind)?;
        let r = self.temp(self.ret);
        self.assign(&ops[at], &r, self.ret, ind)?;
        self.flush(ind);
        ops[at + 1..ret]
            .iter()
            .try_for_each(|o| self.stmt(o, ind))?;
        if let Value::Return(x) = ops[ret].unspan() {
            self.stmt(x, ind)?;
        }
        self.ret_held(&r, ind);
        Ok(())
    }

    /// A block's statements in order; a run of them a rewrite emits whole (`destination_site`)
    /// is taken together.
    fn stmts(&mut self, ops: &[Value], ind: usize) -> Result<(), String> {
        let held = self.rec_ptrs.len();
        let frames = self.headers.len();
        let binds = self.grid_binds.len();
        let r = self.stmts_in(ops, ind);
        self.grid_binds.truncate(binds);
        self.rec_ptrs.truncate(held);
        // The view headers this block bound (`@FR-R-View`) close with it.
        self.headers.truncate(frames.min(self.headers.len()));
        r
    }

    fn stmts_in(&mut self, ops: &[Value], ind: usize) -> Result<(), String> {
        self.stmts_upto(ops, ops.len(), ind)
    }

    /// `ops[..end]`, the statements of a list whose remainder `ops[end..]` is written by the
    /// caller (a value block's value and the frees after it).  A rewrite that takes a run of
    /// statements sees only `ops[..end]`, so it never takes the value; what a statement binds
    /// for the rest of the block — a held record address, a view header — looks over all of
    /// `ops`, since it stays bound while the value is written.
    fn stmts_upto(&mut self, all: &[Value], end: usize, ind: usize) -> Result<(), String> {
        let ops = &all[..end];
        // `@FR-R-DecodeView`'s structure clause: a positional body is its statements one by
        // one — no run of them is rewritten as a whole, so each meets the clause's hooks.
        if self.ps.is_some() {
            return ops.iter().try_for_each(|o| self.stmt(o, ind));
        }
        let mut i = 0;
        // The end of the push run a reservation was made for (`reserve_push_run`), and whether
        // a header frame is open for it.
        let mut run_end = 0;
        let mut run_head = false;
        while i < ops.len() {
            if run_head && i >= run_end {
                self.push_heads.pop();
                run_head = false;
            }
            if i >= run_end
                && let Some(end) = self.held_push_run(ops, i, ind)?
            {
                ops[i..end]
                    .iter()
                    .for_each(|o| self.refresh_grown_header(o, ind));
                i = end;
                continue;
            }
            if i >= run_end
                && let Some((end, head)) = self.reserve_push_run(ops, i, ind)?
            {
                run_end = end;
                run_head = head;
            }
            if self.clear_before_mint(ops, i) {
                i += 1;
                continue;
            }
            // `@FR-R-Apart` instance 2: a construction run builds its value as a whole.
            if let Some(next) = self.av_construction(ops, i, ind)? {
                ops[i..next]
                    .iter()
                    .for_each(|o| self.refresh_grown_header(o, ind));
                i = next;
                continue;
            }
            if let Some(last) = self.rotate_site(ops, i, ind)? {
                ops[i..=last]
                    .iter()
                    .for_each(|o| self.refresh_grown_header(o, ind));
                i = last + 1;
                continue;
            }
            if let Some(last) = self.destination_site(ops, i, ind)? {
                i = last + 1;
                continue;
            }
            if let Value::Set(var, x) = ops[i].unspan() {
                self.grid_bind(*var, x);
            }
            self.peel_seeds = peel::seeds(ops, i);
            let locals = if matches!(ops[i].unspan(), Value::Loop(_)) {
                self.length_locals()
            } else {
                std::rc::Rc::default()
            };
            self.range_lens =
                peel::range_lens(self.cx.data, ops, i, self.len_alias.as_ref(), &locals);
            self.range_ends = peel::range_ends(ops, i);
            // `n = len(v)` right before a `for` block: the block's range end `n` is `len(v)`.
            // Set afresh at every `for` block, so it never outlives the statement it reads.
            if matches!(ops[i].unspan(), Value::Block(b) if b.name == "For block") {
                self.len_alias = ops[..i]
                    .iter()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                    .and_then(|prev| peel::len_bind(self.cx.data, prev));
            }
            self.stmt(&ops[i], ind)?;
            self.bind_record_ptr(all, i, ind);
            self.bind_view_header(all, i, ind);
            i += 1;
        }
        if run_head {
            self.push_heads.pop();
        }
        Ok(())
    }

    /// The scalar push starting at statement `at`, as `fused_push` reads it, with the index after
    /// it: a bare push, or the `OpPreAllocVector(v, 1, w)` a push onto a local is lowered with —
    /// in an `Insert` pair or as the statement before the push.
    fn push_at<'v>(
        &self,
        ops: &'v [Value],
        at: usize,
    ) -> Option<(crate::opt::writes::FusedPush<'v>, usize)> {
        let data = self.cx.data;
        let call = |v: &'v Value| match v.unspan() {
            Value::Call(d, a) if (*d as usize) < data.definitions.len() => {
                Some((data.def(*d).name(), a.as_slice()))
            }
            _ => None,
        };
        let pre = |v: &'v Value| call(v).is_some_and(|(n, _)| n == "OpPreAllocVector");
        let (push, next) = match ops.get(at)?.unspan() {
            Value::Insert(ins) => match &ins[..] {
                [p, push] if pre(p) => (push, at + 1),
                _ => return None,
            },
            other if pre(other) => (ops.get(at + 1)?, at + 2),
            other => (other, at + 1),
        };
        let (name, args) = call(push)?;
        crate::opt::writes::fused_push(data, name, args).map(|fp| (fp, next))
    }

    /// Whether `vector` is EMPTY where statement list `ops` ends (`empty_slot::known_empty`,
    /// the front's one answer).
    fn known_empty(&self, ops: &[Value], vector: &Value) -> bool {
        crate::empty_slot::known_empty(self.cx.data, ops, vector)
    }

    /// `@FR-H-KeepRoom`'s prologue clause: statement `i` clears a vector buffer `x`
    /// (`OpClearVector(x)`) and the next statement, line markers aside, mints `x` again as a
    /// vector wrapper — a mint that empties the vector and releases what its elements owned, so
    /// the clear is that work done twice.  `LOFT_NO_PROLOGUE_CLEAR_DROP=1` writes it.
    fn clear_before_mint(&self, ops: &[Value], i: usize) -> bool {
        // The shared clause, then what the C alone knows of `x`: a value held apart, or a loop
        // record the port keeps.
        crate::opt::writes::clear_before_mint(self.cx.data, self.cx.stores, ops, i)
            .is_some_and(|x| !self.ap_views.contains(&x) && !self.lr_kept(x))
    }

    /// `@FR-R-PushFill`'s run clause on the C: a straight-line RUN of `k >= 2` scalar pushes onto
    /// one path P — consecutive statements with only line markers between, each a push of the
    /// same element size — reserves room for `k` more elements before the first, so the run grows
    /// P once instead of at each step.  A reservation is capacity: the elements, the length and
    /// every value are the pushes' own, and `loft_vec_reserve_run` leaves an absent vector and a
    /// locked store alone, so a refused push still refuses where it did.  A path a window, a push
    /// header, a value held apart or a deferred copy serves is left to it.  Answers the index after
    /// the run, and whether a header frame was opened for it (the HEADER clause: every pushed
    /// value plain, `hoist::run_value_plain`, so the run writes through one push header the caller
    /// closes at the run's end).  `LOFT_NO_PUSH_RUN_RESERVE=1` reserves nothing;
    /// `LOFT_NO_PUSH_RUN_HEADER=1` reserves and pushes one call at a time.
    fn reserve_push_run(
        &mut self,
        ops: &[Value],
        at: usize,
        ind: usize,
    ) -> Result<Option<(usize, bool)>, String> {
        if self.gen_elem.is_some()
            || self.lean()
            || self.av_any()
            || std::env::var("LOFT_NO_PUSH_RUN_RESERVE").is_ok_and(|v| v != "0")
        {
            return Ok(None);
        }
        let Some((first, mut next)) = self.push_at(ops, at) else {
            return Ok(None);
        };
        let mut k: i64 = 1;
        let mut end = next;
        let mut vals = vec![first.val];
        loop {
            while matches!(ops.get(next).map(Value::unspan), Some(Value::Line(_))) {
                next += 1;
            }
            let Some((p, after)) = self.push_at(ops, next) else {
                break;
            };
            if p.path != first.path
                || p.size != first.size
                || p.vector.unspan() != first.vector.unspan()
            {
                break;
            }
            k += 1;
            vals.push(p.val);
            next = after;
            end = next;
        }
        if k < 2
            || !self.known_empty(&ops[..at], first.vector)
            || self.apr_holds(first.path.0)
            || self.dc_root(first.path.0)
            || self.push_head(&first.path).is_some()
            || self.windows.iter().any(|(p, _, _, _)| *p == first.path)
        {
            return Ok(None);
        }
        let v = as_ref(self.expr(first.vector, ind)?)?;
        let reserve = format!(
            "loft_vec_reserve_run(cx, {v}, INT64_C({k}), {});",
            first.size
        );
        // The header clause: values computed from scalars and operators cannot move the store,
        // and the run's one growth is the reservation above — so its pushes write through one
        // header and its held record address (`loft_ph_putb*`), the growth step left as the
        // runtime's append for a vector the reservation could not grow.
        // `LOFT_NO_VECTOR_HOIST` holds no header anywhere, this one included.
        let header = !std::env::var("LOFT_NO_PUSH_RUN_HEADER").is_ok_and(|v| v != "0")
            && !std::env::var("LOFT_NO_VECTOR_HOIST").is_ok_and(|v| v != "0")
            && vals.iter().all(|val| {
                crate::opt::hoist::run_value_plain(self.cx.data, self.vars, first.path.0, val)
            });
        crate::rewrite_census::fired("R-PushFill/run", 1);
        if header {
            // The header first: a vector that already has room for the run — one cleared and
            // refilled, a record buffer reused — takes no reservation call, only the header's
            // own room test; one without room reserves and derives the header again.
            let h = format!("ph{}", self.decls.len() + 1);
            self.decls.push(format!(
                "loft_ph {h} = {{ {{ 0xFFFF, 0, 0, 0 }}, 0, 0, 0, 0 }};"
            ));
            let size = first.size;
            self.line(ind, &format!("{h} = loft_ph_of(cx, {v}, {size});"));
            self.line(
                ind,
                &format!(
                    "if (LOFT_UNLIKELY({h}.cap < {k} || {h}.len > {h}.cap - {k})) {h} = loft_ph_reserved(cx, {h}, INT64_C({k}), {size});"
                ),
            );
            self.push_heads
                .push(vec![(first.path.clone(), h, first.size, true)]);
            crate::rewrite_census::fired("R-PushFill/run-header", 1);
        } else {
            self.line(ind, &reserve);
        }
        Ok(Some((end, header)))
    }

    /// `@FR-R-PushFill`'s held-run clause on the C: a run of `k >= 2` scalar pushes onto one
    /// path (consecutive statements, each a push of the same element size; a line marker ends
    /// it) where an enclosing loop already holds that path's push header, and every value is
    /// plain (`hoist::run_value_plain`).  The run is one `loft_ph_put<w>_run` call: ONE room
    /// test for all `k`, the `k` elements stored at one record address and one length bump,
    /// where each push tested the room, resolved the store and wrote the length on its own.
    /// The values are computed first: a plain value reads neither the vector nor anything that
    /// can reach it, so the order is unobservable.  A run the header has no room for pushes one
    /// call at a time, each taking its own growth step — a refused push refuses where it did.
    /// Answers the index after the run.
    /// `LOFT_NO_HELD_PUSH_RUN=1` pushes one call at a time.
    fn held_push_run(
        &mut self,
        ops: &[Value],
        at: usize,
        ind: usize,
    ) -> Result<Option<usize>, String> {
        if self.gen_elem.is_some()
            || self.lean()
            || self.av_any()
            || std::env::var("LOFT_NO_HELD_PUSH_RUN").is_ok_and(|v| v != "0")
        {
            return Ok(None);
        }
        let Some((first, mut end)) = self.push_at(ops, at) else {
            return Ok(None);
        };
        let Some((h, size, based)) = self.push_head_based(&first.path) else {
            return Ok(None);
        };
        // A path an inner loop's push window serves takes its pushes there (`operator` asks
        // `windowed` before the header), and one a value held apart or a deferred copy serves
        // is left to it, as the reservation clause leaves it.
        if size != first.size
            || self.windows.iter().any(|(p, _, _, _)| *p == first.path)
            || self.apr_holds(first.path.0)
            || self.dc_root(first.path.0)
        {
            return Ok(None);
        }
        let mut run = vec![first];
        while let Some((p, after)) = self.push_at(ops, end) {
            if p.path != run[0].path
                || p.size != size
                || p.vector.unspan() != run[0].vector.unspan()
            {
                break;
            }
            run.push(p);
            end = after;
        }
        let data = self.cx.data;
        if run.len() < 2
            || !run
                .iter()
                .all(|p| crate::opt::hoist::run_value_plain(data, self.vars, p.path.0, p.val))
        {
            return Ok(None);
        }
        // The values are computed into temporaries first, in the run's order: an array
        // initialiser's elements are not sequenced, and a checked operator's fault is.
        let mut temps = Vec::with_capacity(run.len());
        let mut put = "";
        for p in &run {
            let Some((each, bits)) = self.push_bits(p, ind)? else {
                return Ok(None);
            };
            put = each;
            let t = format!("pb{}", self.decls.len() + 1);
            self.decls
                .push(format!("{} {t} = 0;", Self::put_bits_type(put)));
            self.line(ind, &format!("{t} = {bits};"));
            temps.push(t);
        }
        let (same, run_put) = if based {
            (
                "loft_phb_same",
                put.replacen("loft_ph_put", "loft_ph_putb", 1),
            )
        } else {
            ("loft_ph_same", put.to_string())
        };
        let proof_at = format!("{}:{h}", data.def(self.d).original_name());
        self.line(
            ind,
            &format!(
                "LOFT_PROVED({same}(cx, {h}, {size}), {});",
                c_string(&proof_at)
            ),
        );
        self.line(
            ind,
            &format!(
                "{run_put}_run(cx, &{h}, {}, (const {}[]) {{ {} }});",
                temps.len(),
                Self::put_bits_type(put),
                temps.join(", ")
            ),
        );
        crate::rewrite_census::fired("R-PushFill/held-run", 1);
        Ok(Some(end))
    }

    /// `@FR-R-View` (rustc's `bind_view_header`): statement `at` bound a vector
    /// VIEW `d = &P` whose header the rest of the block may share (`hoist::view_def_header`: the
    /// remainder writes only in place, never rebinds `d`, and indexes it) — `d` takes a header
    /// frame for the rest of the block, so `d[i]` and `len(d)` read through it.  Where `P` is held
    /// already (a twin's input, a loop's prelude) the header is a COPY of that holder, base and all
    /// (`@FR-R-State`); else it is derived once here, its base valid because the remainder grows no
    /// store.  The frame closes with the block (`stmts`).  `LOFT_NO_VIEW_HOIST=1` binds none.
    fn bind_view_header(&mut self, ops: &[Value], at: usize, ind: usize) {
        if self.cx.switches.view_hoist_disabled
            || self.gen_elem.is_some()
            || self.lean()
            || std::env::var("LOFT_NO_VECTOR_HOIST").is_ok_and(|v| v != "0")
        {
            return;
        }
        let d = self.cx.facts.borrow_mut().fn_stores(|fx| {
            crate::opt::hoist::view_def_header(
                ops,
                at,
                self.cx.data,
                self.d,
                fx,
                !self.cx.switches.write_hoist_disabled,
            )
        });
        let Some(d) = d else { return };
        let path: crate::opt::writes::PathKey = (d, Vec::new());
        if self.held_path(&path).is_some()
            || self.split_tabs.contains_key(&d)
            || self.tab_alias.contains_key(&d)
        {
            return;
        }
        let Value::Set(_, rhs) = ops[at].unspan() else {
            return;
        };
        let held = crate::opt::writes::vector_path(self.cx.data, rhs).and_then(|p| {
            self.headers
                .iter()
                .rev()
                .flat_map(|f| f.iter())
                .find(|(q, _, _)| *q == p)
                .map(|(_, h, base)| (h.clone(), *base))
        });
        let h = format!("h{}", self.decls.len() + 1);
        self.decls
            .push(format!("loft_vh {h} = {{ 0xFFFF, 0, 0, 0, 0 }};"));
        let base = if let Some((src, base)) = held {
            self.line(ind, &format!("{h} = {src};"));
            base
        } else {
            let var = self.var(d);
            self.line(ind, &format!("{h} = loft_vh_of(cx, {var});"));
            true
        };
        self.headers.push(vec![(path, h, base)]);
        crate::rewrite_census::fired("R-View", 1);
    }

    /// `@FR-R-RecPtr`'s PARAMETER CLAUSE: a plain-record parameter is a view the caller fixed
    /// before the first statement, so the body is its remainder (`hoist::param_view_ptr`,
    /// native's verdict); one read or written at least twice takes its address at entry, as
    /// native does.  A value record, a `&` link and a generator's parameter are never bound.
    fn bind_param_ptrs(&mut self, code: &Value) {
        if self.gen_elem.is_some()
            || self.lean()
            || crate::env_once!(std::env::var("LOFT_NO_RECORD_PTR").is_ok_and(|v| v != "0"))
        {
            return;
        }
        let Value::Block(b) = code.unspan() else {
            return;
        };
        let stmts = &b.operators;
        let data = self.cx.data;
        let trace = crate::env_once!(std::env::var("LOFT_TRACE_RECPTR").is_ok_and(|v| v != "0"));
        for p in self.vars.arguments() {
            if self.shapes.get(p as usize) != Some(&CType::Ref)
                || self.apr_holds(p)
                || self.links[p as usize]
                || self.vr_local(p).is_some()
                || crate::opt::hoist::scalar_field_uses(stmts, p, data, &[]) < 2
            {
                continue;
            }
            let verdict = {
                let facts = self.store_facts();
                self.cx.facts.borrow_mut().fn_stores(|fx| {
                    crate::opt::hoist::param_view_ptr(
                        stmts,
                        p,
                        data,
                        self.cx.stores,
                        self.d,
                        fx,
                        true,
                        &std::collections::HashSet::new(),
                        facts.as_ref(),
                        None,
                    )
                })
            };
            if let Err(why) = verdict {
                if trace && why != "not a plain record" {
                    eprintln!(
                        "recptr: {} declines parameter {}: {why}",
                        data.def(self.d).name(),
                        self.vars.name(p)
                    );
                }
                continue;
            }
            let slot = self.decls.len();
            let (pa, pl) = (format!("loft_pa{p}_{slot}"), format!("loft_pl{p}_{slot}"));
            self.decls.push(format!("uint8_t *{pa} = 0;"));
            self.decls.push(format!("int {pl} = 0;"));
            let rec = self.var(p);
            self.line(1, &format!("{pa} = loft_rec_ptr(cx, {rec});"));
            let writes = stmts.iter().any(|op| {
                op.any_node(&mut |n| {
                    matches!(n, Value::Call(d, a) if (*d as usize) < data.definitions.len()
                        && matches!(data.def(*d).name(), "OpSetInt" | "OpSetFloat" | "OpSetSingle" | "OpSetEnum")
                        && a.len() == 3
                        && crate::opt::body_writes::view_field(data, &a[0], &a[1]).is_some_and(|(root, _)| root == p))
                        || copy_into_sub(data, n, p)
                })
            });
            if writes {
                self.line(1, &format!("{pl} = loft_rec_locked(cx, {rec});"));
            }
            if trace {
                eprintln!(
                    "recptr: {} parameter {} bound",
                    data.def(self.d).name(),
                    self.vars.name(p)
                );
            }
            crate::rewrite_census::fired("R-RecPtr/param", 1);
            self.rec_ptrs.push((p, pa, pl));
        }
    }

    /// `@FR-R-RecPtr` — after statement `at` binds a plain record VIEW whose address the rest of
    /// the block may share (`hoist::record_view_ptr`, native's verdict: the remainder grows no
    /// store, frees no record before a use and never rebinds the view), take the address once;
    /// the view's scalar field reads and in-place writes then go through it (`rec_ptr_access`).
    /// A value-record local is a struct, not a place, and is never bound.
    /// `LOFT_NO_RECORD_PTR=1` keeps every access a store resolution.
    fn bind_record_ptr(&mut self, ops: &[Value], at: usize, ind: usize) {
        if self.gen_elem.is_some()
            || self.lean()
            || self.nk_skip.is_some()
            || crate::env_once!(std::env::var("LOFT_NO_RECORD_PTR").is_ok_and(|v| v != "0"))
        {
            return;
        }
        // The bind is `hoist::view_bind`'s; a null `Set` a put-ref completes binds nothing.
        let data = self.cx.data;
        let Some((r, _)) = ops
            .get(at)
            .and_then(|s| crate::opt::hoist::view_bind(s, data))
            .filter(|_| !crate::opt::hoist::put_ref_follows(ops, at, data))
        else {
            return;
        };
        if self.vr_local(r).is_some()
            || self.apr_holds(r)
            || self.rec_ptrs.iter().any(|(v, _, _)| *v == r)
            || self.shapes.get(r as usize) != Some(&CType::Ref)
        {
            return;
        }
        // The address serves the view's field reads and writes alone (`rec_ptr_access`), so
        // only the statements up to the last of them are judged: what follows — an append's
        // finish, which may grow the store the element lives in — takes the reference.
        let field_use = |op: &Value| {
            op.any_node(&mut |n| {
                matches!(n, Value::Call(d, a) if (*d as usize) < data.definitions.len()
                    && a.len() >= 2
                    && { let nm = data.def(*d).name(); nm.starts_with("OpGet") || nm.starts_with("OpSet") }
                    && crate::opt::body_writes::view_field(data, &a[0], &a[1]).is_some_and(|(root, _)| root == r))
                    || copy_into_sub(data, n, r)
            })
        };
        let Some(last) = ops.iter().rposition(field_use).filter(|&l| l > at) else {
            return;
        };
        // The text clause: an element of a held vector serves its text field reads through
        // the address — a record element's texts are records of its vector's store.  The
        // verdict's walk counts scalar uses only, so this one enters as `extra_use`.
        let held_elem = self.held_element_bind(&ops[at]).is_some();
        let reads_text = crate::opt::hoist::reads_text_field(&ops[at + 1..=last], r, data);
        let text = !crate::env_once!(std::env::var("LOFT_NO_TEXT_FIELD").is_ok_and(|v| v != "0"))
            && held_elem
            && reads_text;
        let verdict = {
            let facts = self.store_facts();
            let remainder = apart_calls(data, facts.as_ref(), r, &ops[..=last], at);
            self.cx.facts.borrow_mut().fn_stores(|fx| {
                crate::opt::hoist::record_view_ptr(
                    &remainder,
                    at,
                    self.cx.data,
                    self.cx.stores,
                    self.d,
                    fx,
                    true,
                    &std::collections::HashSet::new(),
                    facts.as_ref(),
                    None,
                    text,
                )
            })
        };
        let trace = crate::env_once!(std::env::var("LOFT_TRACE_RECPTR").is_ok_and(|v| v != "0"));
        if let Err(why) = verdict {
            if trace {
                eprintln!(
                    "recptr: {} {} declined: {why} (held element {held_elem}, text read {reads_text})",
                    self.cx.data.def(self.d).name(),
                    self.vars.name(r)
                );
            }
            return;
        }
        if trace {
            eprintln!(
                "recptr: {} {} bound",
                self.cx.data.def(self.d).name(),
                self.vars.name(r)
            );
        }
        let slot = self.decls.len();
        let (pa, pl) = (format!("loft_pa{r}_{slot}"), format!("loft_pl{r}_{slot}"));
        self.decls.push(format!("uint8_t *{pa} = 0;"));
        self.decls.push(format!("int {pl} = 0;"));
        let rec = self.var(r);
        self.record_ptr_line(&ops[at], r, &pa, &rec, ind);
        // The lock flag only matters to a write through the address.
        let data = self.cx.data;
        let writes = ops[at + 1..].iter().any(|op| {
            op.any_node(&mut |n| {
                matches!(n, Value::Call(d, a) if (*d as usize) < data.definitions.len()
                    && matches!(data.def(*d).name(), "OpSetInt" | "OpSetFloat" | "OpSetSingle" | "OpSetEnum")
                    && a.len() == 3
                    && crate::opt::body_writes::view_field(data, &a[0], &a[1]).is_some_and(|(root, _)| root == r))
                    || copy_into_sub(data, n, r)
            })
        });
        if writes {
            self.line(ind, &format!("{pl} = loft_rec_locked(cx, {rec});"));
        }
        crate::rewrite_census::fired("R-RecPtr", 1);
        if text {
            self.text_ptrs.insert(pa.clone());
        }
        self.rec_ptrs.push((r, pa, pl));
    }

    /// `@FR-R-Base` — does the vector the header `held` describes keep its length throughout loop
    /// `b`?  Every access the loop writes without an index test asks this: the counter clause's
    /// reads and writes and the split.  A header derived on each access (`loft_vh_fresh`), and one
    /// taken again after a statement of this loop (`apart::growth_args`: a callee may remove as
    /// well as grow), says no length the loop can rely on.
    fn length_fixed(&self, b: &Block, held: &str) -> bool {
        if held.starts_with("loft_vh_fresh") {
            return false;
        }
        if !self.grown_headers.contains(held) {
            return true;
        }
        let Some(root) = self
            .headers
            .iter()
            .flat_map(|f| f.iter())
            .find(|(_, h, _)| h == held)
            .map(|(p, _, _)| p.0)
        else {
            return false;
        };
        !b.operators.iter().any(|op| {
            op.any_node(&mut |n| {
                matches!(n, Value::Set(x, _) if *x == root)
                    || crate::opt::apart::growth_args(n, self.cx.data)
                        .is_some_and(|xs| xs.contains(&root))
            })
        })
    }

    /// `@FR-R-Base`'s counter clause: in `for i in 0..len(v)`, `v` held for the loop with its
    /// length fixed there (`length_fixed`) and the range's end read from that length, the counters are
    /// inside `v` — at least 0 (the range starts at 0) and below the end — when the body assigns
    /// none of them.  Recorded for the loop's duration; `counter_index` reads it.
    /// `LOFT_NO_COUNTER_IN_RANGE=1` records nothing.
    fn counters_in_range(&mut self, b: &Block) {
        if crate::env_once!(std::env::var("LOFT_NO_COUNTER_IN_RANGE").is_ok_and(|v| v != "0")) {
            return;
        }
        let Ok(rc) = crate::loop_shape::range_counters(b, self.cx.data) else {
            return;
        };
        if rc.inclusive {
            return;
        }
        let Value::Var(end) = rc.hi.unspan() else {
            return;
        };
        // Every vector the end is the length of: a length local can be the length of a
        // vector's lockstep twins too (`length_locals::lockstep_twins`).
        let held: Vec<(String, bool, Option<u16>)> = self
            .range_lens
            .iter()
            .filter(|r| r.end == *end)
            .filter_map(|r| self.held_vector(&r.vec).map(|h| (h, r.local, r.via)))
            .filter(|(h, _, _)| self.length_fixed(b, h))
            .collect();
        if held.is_empty() {
            return;
        }
        let counter = rc.next.unwrap_or(rc.index);
        let start = if rc.next.is_some() { 0 } else { -1 };
        if !self
            .peel_seeds
            .iter()
            .any(|(v, k)| *v == counter && *k == start)
        {
            return;
        }
        // The body may move none of the counters, nor the local a range end was copied from
        // (`end = n` after `n = len(v)`): a local the end did not come from may change freely.
        let mut assigned = std::collections::HashSet::new();
        for op in &b.operators[1..] {
            op.walk(&mut |n| {
                if let Value::Set(x, _) = n {
                    assigned.insert(*x);
                }
            });
        }
        if [Some(rc.index), Some(rc.loop_var), rc.next]
            .iter()
            .flatten()
            .any(|c| assigned.contains(c))
        {
            return;
        }
        for (h, local, via) in held {
            if via.is_some_and(|n| assigned.contains(&n)) {
                continue;
            }
            if local {
                crate::rewrite_census::fired("R-Base/length-local", 1);
            }
            self.in_range_lens.push((*end, h.clone()));
            if let Some(n) = via {
                self.in_range_lens.push((n, h.clone()));
            }
            self.in_range.push((rc.index, h.clone()));
            self.in_range.push((rc.loop_var, h));
        }
    }

    /// The locals of this function that hold the length of a vector of its own from their one
    /// assignment on (`length_locals::own_length_locals`, shared with `@FR-R-InRange`), read
    /// here by `@FR-R-Base`'s counter clause for a range end copied from such a local.
    fn length_locals(&mut self) -> std::rc::Rc<Vec<(u16, u16)>> {
        if let Some(l) = &self.length_locals {
            return l.clone();
        }
        let l = std::rc::Rc::new(crate::parser::length_locals::own_length_locals(
            self.cx.data,
            self.d,
            self.vars,
        ));
        self.length_locals = Some(l.clone());
        l
    }

    /// `@FR-R-Base`'s guard clause: does a passed test keep the access at index `idx` below the
    /// vector's length (`opt::below_len`, which also checks that nothing since resized the
    /// vector or moved the index)?  `Some(true)` when `(R-Range)` also proves it non-negative —
    /// the access names an element and takes no test (`loft_vh_at_*`); `Some(false)` when its sign
    /// is unproved — the from-the-end wrap and a sign test remain (the `_lt` accessors); `None`
    /// otherwise.  `LOFT_NO_GUARD_BOUND=1` answers `None`.
    fn guard_index(&mut self, idx: &Value) -> Option<bool> {
        let set = if let Some(s) = &self.guarded {
            s.clone()
        } else {
            let s = std::rc::Rc::new(crate::opt::below_len::guarded_indices(self.cx.data, self.d));
            self.guarded = Some(s.clone());
            s
        };
        if !set.contains(&(std::ptr::from_ref(idx) as usize)) {
            return None;
        }
        crate::rewrite_census::fired("R-Base/guard", 1);
        if crate::env_once!(std::env::var("LOFT_NO_RANGE_ARITH").is_ok_and(|v| v != "0")) {
            return Some(false);
        }
        let facts = self.nn_facts();
        let over = self.range_override.last().cloned();
        let ranges = over.as_deref().unwrap_or(&facts.1);
        Some(matches!(
            crate::opt::range::range(self.cx.data, &facts.0, ranges, idx, 0),
            Some((lo, _)) if lo >= 0
        ))
    }

    /// The variables the function sets in more than one place (`grid_bind` trusts the others).
    fn set_once(&mut self) -> std::rc::Rc<std::collections::HashSet<u16>> {
        if let Some(s) = &self.set_once {
            return s.clone();
        }
        let mut count: std::collections::HashMap<u16, u32> = std::collections::HashMap::new();
        self.cx.data.body(self.d).code().walk(&mut |n| {
            if let Value::Set(v, _) = n {
                *count.entry(*v).or_default() += 1;
            }
        });
        let once: std::collections::HashSet<u16> = count
            .into_iter()
            // Set more than once: what a binding over it cannot trust.  A parameter (never
            // set) and a local set in one place can be trusted.
            .filter(|(_, c)| *c > 1)
            .map(|(v, _)| v)
            .collect();
        let once = std::rc::Rc::new(once);
        self.set_once = Some(once.clone());
        once
    }

    /// `@FR-R-Base`'s grid clause: an integer local set in one place from variables each set
    /// in one place is its expression wherever the block that binds it encloses the read.
    fn grid_bind(&mut self, var: u16, x: &Value) {
        let many = self.set_once();
        if many.contains(&var) {
            return;
        }
        let mut operands_once = true;
        x.walk(&mut |n| {
            if let Value::Var(v) = n {
                operands_once &= !many.contains(v);
            }
        });
        if operands_once {
            self.grid_binds.push((var, x.clone()));
        }
    }

    /// Does `body` assign any variable `v` names (a variable, or the variables of a bound)?
    fn assigns_any(body: &Value, vars: &[u16]) -> bool {
        body.any_node(&mut |n| matches!(n, Value::Set(x, _) if vars.contains(x)))
    }

    fn bound_vars(bound: &Value) -> Vec<u16> {
        match bound.unspan() {
            Value::Var(v) => vec![*v],
            _ => Vec::new(),
        }
    }

    /// The grid clause's range facts: in `for i in 0..n` (counter seeded at 0, `n` a variable or
    /// a literal the body assigns no more than the counters), `0 <= i < n` and `0 <= i#index < n`.
    fn grid_counter_facts(&mut self, b: &Block) {
        let Ok(rc) = crate::loop_shape::range_counters(b, self.cx.data) else {
            return;
        };
        if rc.inclusive {
            return;
        }
        let counter = rc.next.unwrap_or(rc.index);
        let start = if rc.next.is_some() { 0 } else { -1 };
        if !self
            .peel_seeds
            .iter()
            .any(|(v, k)| *v == counter && *k == start)
        {
            return;
        }
        let Value::Var(end) = rc.hi.unspan() else {
            return;
        };
        let mut bounds = vec![Value::Var(*end)];
        if let Some((_, src)) = self.range_ends.iter().find(|(e, _)| e == end)
            && matches!(src.unspan(), Value::Var(_) | Value::Int(_))
        {
            bounds.push(src.unspan().clone());
        }
        let mut watched: Vec<u16> = [Some(rc.index), Some(rc.loop_var), rc.next]
            .into_iter()
            .flatten()
            .collect();
        for bnd in &bounds {
            watched.extend(Self::bound_vars(bnd));
        }
        if b.operators[1..]
            .iter()
            .any(|op| Self::assigns_any(op, &watched))
        {
            return;
        }
        for bnd in bounds {
            self.grid_facts.push((rc.loop_var, bnd.clone()));
            self.grid_facts.push((rc.index, bnd));
        }
    }

    /// The grid clause's test facts: a then-branch under `0 <= x && x < w` (any order, inside a
    /// chain of `and`s) knows `0 <= x < w`, when the branch assigns neither `x` nor `w`.
    fn grid_test_facts(&mut self, cond: &Value, then: &Value) {
        let data = self.cx.data;
        let mut conjuncts: Vec<&Value> = Vec::new();
        let mut stack = vec![cond];
        while let Some(c) = stack.pop() {
            match c.unspan() {
                Value::If(a, b, f) if matches!(f.unspan(), Value::Boolean(false)) => {
                    stack.push(a);
                    stack.push(b);
                }
                other => conjuncts.push(other),
            }
        }
        let name = |d: u32| {
            if (d as usize) < data.definitions.len() {
                data.def(d).name()
            } else {
                ""
            }
        };
        let mut lower: Vec<u16> = Vec::new();
        let mut upper: Vec<(u16, Value)> = Vec::new();
        for c in conjuncts {
            let Value::Call(d, a) = c else {
                continue;
            };
            if a.len() != 2 {
                continue;
            }
            match (name(*d), a[0].unspan(), a[1].unspan()) {
                ("OpLeInt", Value::Int(0), Value::Var(x))
                | ("OpGeInt", Value::Var(x), Value::Int(0)) => lower.push(*x),
                ("OpLtInt", Value::Var(x), w @ (Value::Var(_) | Value::Int(_)))
                | ("OpGtInt", w @ (Value::Var(_) | Value::Int(_)), Value::Var(x)) => {
                    upper.push((*x, w.clone()))
                }
                _ => {}
            }
        }
        for (x, w) in upper {
            let mut watched = vec![x];
            watched.extend(Self::bound_vars(&w));
            if lower.contains(&x) && !Self::assigns_any(then, &watched) {
                self.grid_facts.push((x, w));
            }
        }
    }

    /// `@FR-R-Base`'s grid clause: an index `a * w + b` with `0 <= a < h` and `0 <= b < w` known
    /// where it is read lies in `[0, h * w)`, so the vector held as `held` holds it when its length
    /// is at least `h * w` — the test the answer is (`loft_grid_fits`), read once per loop by
    /// the C compiler.  `LOFT_NO_GRID_INDEX=1` answers `None`.
    fn grid_index(&self, idx: &Value, held: &str) -> Option<String> {
        if crate::env_once!(std::env::var("LOFT_NO_GRID_INDEX").is_ok_and(|v| v != "0")) {
            return None;
        }
        let data = self.cx.data;
        let name = |d: u32| {
            if (d as usize) < data.definitions.len() {
                data.def(d).name()
            } else {
                ""
            }
        };
        let mut e = idx.unspan();
        if let Value::Var(v) = e
            && let Some((_, x)) = self.grid_binds.iter().rev().find(|(b, _)| b == v)
        {
            e = x.unspan();
        }
        let Value::Call(add, terms) = e else {
            return None;
        };
        if !matches!(name(*add), "OpAddInt" | "OpAddIntNullable") || terms.len() != 2 {
            return None;
        }
        let fact = |x: &Value| -> Option<&Value> {
            let Value::Var(v) = x.unspan() else {
                return None;
            };
            self.grid_facts
                .iter()
                .rev()
                .find(|(f, _)| f == v)
                .map(|(_, b)| b)
        };
        let fact_below = |x: &Value, w: &Value| -> bool {
            let Value::Var(v) = x.unspan() else {
                return false;
            };
            self.grid_facts
                .iter()
                .any(|(f, b)| f == v && b.unspan() == w.unspan())
        };
        let c_of = |v: &Value| -> Option<String> {
            match v.unspan() {
                Value::Var(x) => Some(self.var(*x)),
                Value::Int(k) => Some(format!("INT64_C({k})")),
                _ => None,
            }
        };
        for (prod, b) in [(&terms[0], &terms[1]), (&terms[1], &terms[0])] {
            let Value::Call(mul, f) = prod.unspan() else {
                continue;
            };
            if !matches!(name(*mul), "OpMulInt" | "OpMulIntNullable") || f.len() != 2 {
                continue;
            }
            for (a, w) in [(&f[0], &f[1]), (&f[1], &f[0])] {
                if let Some(h) = fact(a)
                    && fact_below(b, w)
                {
                    crate::rewrite_census::fired("R-Base/grid", 1);
                    return Some(format!(
                        "loft_grid_fits(cx, {held}, {}, {})",
                        c_of(h)?,
                        c_of(w)?
                    ));
                }
            }
        }
        None
    }

    /// `@FR-H-ClearRelease` with nothing to release: a vector whose elements own no heap — a
    /// local `vector<τ>` of a scalar `τ`, or a record's field whose vector type
    /// (`OpGetField`'s third operand) holds elements that own none.  Its clear is the length
    /// set to 0 — what `loft_vec_clear_release` comes to after walking the type descriptors to
    /// learn the same at run time (for a record that is its store's root, a search of its
    /// fields per clear) — so the C writes `loft_vec_clear`.  `LOFT_NO_PLAIN_CLEAR=1` writes
    /// the walk.
    fn clear_releases_nothing(&self, v: &Value) -> bool {
        if std::env::var("LOFT_NO_PLAIN_CLEAR").is_ok_and(|x| x != "0") {
            return false;
        }
        match v.unspan() {
            Value::Var(x) => matches!(
                self.vars.tp(*x).base(),
                crate::data::Type::Vector(elem, _) if crate::data::is_scalar(elem)
            ),
            Value::Call(d, args)
                if (*d as usize) < self.cx.data.definitions.len()
                    && self.cx.data.def(*d).name() == "OpGetField" =>
            {
                let Some(Value::Int(content)) = args.get(2).map(Value::unspan) else {
                    return false;
                };
                let Ok(tp) = u16::try_from(*content) else {
                    return false;
                };
                let stores = self.cx.stores;
                if !stores.is_plain_vector(tp) {
                    return false;
                }
                let elem = stores.content(tp);
                elem != u16::MAX && !stores.type_owns_heap(elem) && !stores.is_linked(elem)
            }
            _ => false,
        }
    }

    /// The index `idx` names when it is proven inside the held vector `h` (`counters_in_range`):
    /// a counter, or a counter wrapped at a local holding `h`'s length
    /// (`loop_shape::wrapped_counter`: `(i + c) % n` is in `[0, n)` there).  A step of 1 is
    /// written as a compare (`i == n - 1 ? 0 : i + 1`, the same value since `0 <= i < n`): gcc
    /// divides for the `%` on every turn, a 64-bit division clang and rustc already turn into
    /// a wrapping counter, which this spelling leaves clang free to keep.
    /// `LOFT_NO_WRAP_SELECT=1` writes the `%`.
    fn counter_index(&self, idx: &Value, held: &str) -> Option<String> {
        let ours = |ctr: u16| self.in_range.iter().any(|(c, hh)| *c == ctr && hh == held);
        // @PLN217 — an accessor takes its index as the build's integer (`loft_int`); a counter
        // proven inside the vector fits it, so a 64-bit one is cast and not tested.
        let fit = |code: String| {
            if crate::keys::width32_all() {
                format!("(loft_int) ({code})")
            } else {
                code
            }
        };
        if let Value::Var(ctr) = idx.unspan() {
            return ours(*ctr).then(|| fit(self.var(*ctr)));
        }
        let (ctr, step, divisor) = crate::loop_shape::wrapped_counter(self.cx.data, idx)?;
        let Value::Var(len) = divisor.unspan() else {
            return None;
        };
        if !ours(ctr)
            || !self
                .in_range_lens
                .iter()
                .any(|(m, hh)| m == len && hh == held)
        {
            return None;
        }
        let (i, n) = (self.var(ctr), self.var(*len));
        Some(fit(if step == 0 {
            i
        } else if step == 1 && !std::env::var("LOFT_NO_WRAP_SELECT").is_ok_and(|v| v != "0") {
            crate::rewrite_census::fired("R-Base/wrap-select", 1);
            format!("({i} == {n} - INT64_C(1) ? INT64_C(0) : {i} + INT64_C(1))")
        } else {
            format!("(({i} + INT64_C({step})) % {n})")
        }))
    }

    /// The bind of a record's address `pa` (`bind_record_ptr`): the store lookup, or — the
    /// held-element clause — the held base's address on a hit, the store's only on a miss (a
    /// discharge's minted default); the address is the same either way, `LOFT_VERIFY` checks.
    fn record_ptr_line(&mut self, op: &Value, r: u16, pa: &str, rec: &str, ind: usize) {
        let Some((held, size, idx, ncc, raw)) = self.held_element_bind(op) else {
            if let Some(why) = self.held_element_miss(op) {
                crate::rewrite_census::declined("R-RecPtr/held", self.vars.name(r), why);
            }
            self.line(ind, &format!("{pa} = loft_rec_ptr(cx, {rec});"));
            return;
        };
        let addr = if raw {
            format!("loft_vh_at_addr(cx, {held}, {size}, {idx})")
        } else {
            format!("loft_vh_addr(cx, {held}, {size}, {idx})")
        };
        match ncc {
            Some(ncc) => self.line(
                ind,
                &format!("if (LOFT_LIKELY({ncc}.rec != 0)) {pa} = {addr}; else {pa} = loft_rec_ptr(cx, {rec});"),
            ),
            None => self.line(ind, &format!("{pa} = {addr};")),
        }
        let proof_site = format!(
            "{}:{}",
            self.cx.data.def(self.d).original_name(),
            self.vars.name(r)
        );
        self.line(
            ind,
            &format!(
                "LOFT_PROVED({pa} == loft_rec_ptr(cx, {rec}), {});",
                c_string(&proof_site)
            ),
        );
        crate::rewrite_census::fired("R-RecPtr/held", 1);
    }

    /// `@FR-R-RecPtr`'s held-element clause: the bind `p = v[i]` (an `OpGetVector[Nullable]`),
    /// a `for p in v` iterator's `{ i = i + 1; v[i] }`, the `?` discharge
    /// (`__ncc = v[i]; if __ncc { __ncc } else { a minted default }`), or the `!` discharge
    /// (`__ncr = v[i]; if !__ncr { panic(…) }; __ncr`, [`Self::halts_on_null`]), `v`
    /// held for the loop and `i` a variable: the header, the element size, the index, and the
    /// discharge's tested temporary.  `None` for any other bind.
    fn held_element_bind(&self, op: &Value) -> Option<(String, i64, String, Option<String>, bool)> {
        if crate::env_once!(std::env::var("LOFT_NO_RECPTR_HELD").is_ok_and(|v| v != "0")) {
            return None;
        }
        let Value::Set(bound, value) = op.unspan() else {
            return None;
        };
        // `@FR-B-Copy` — the element's address is the binding's only while the binding IS the
        // element: a bind the scope pass gave its own copy (`Function::materialised_views`)
        // lives at the copy's address, and a write into the element must not reach it.
        if self.vars.materialised_views.contains(bound) {
            return None;
        }
        let data = self.cx.data;
        let read = |node: &Value| -> Option<(String, i64, String, bool)> {
            let Value::Call(def_nr, args) = node.unspan() else {
                return None;
            };
            if args.len() != 3
                || (*def_nr as usize) >= data.definitions.len()
                || !matches!(
                    data.def(*def_nr).name(),
                    "OpGetVector" | "OpGetVectorNullable"
                )
            {
                return None;
            }
            let Value::Int(size) = args[1].unspan() else {
                return None;
            };
            let header = self.held_vector(&args[0])?;
            // A variable index, or one the loop proves inside the vector (a wrapped counter).
            let (index, raw) = match (args[2].unspan(), self.counter_index(&args[2], &header)) {
                (_, Some(i)) => (i, true),
                // @PLN217 — the accessor's index is the build's integer: a 64-bit variable is
                // narrowed, its null and a value outside the width both reading as outside.
                (Value::Var(index), None)
                    if crate::keys::width32_all()
                        && self.shapes[*index as usize] != CType::Int32 =>
                {
                    (format!("loft_n32(cx, {})", self.var(*index)), false)
                }
                (Value::Var(index), None) => (self.var(*index), false),
                _ => return None,
            };
            Some((header, i64::from(*size), index, raw))
        };
        if let Some((header, size, idx, raw)) = read(value) {
            return Some((header, size, idx, None, raw));
        }
        let Value::Block(block) = value.unspan() else {
            return None;
        };
        let ops: Vec<&Value> = block
            .operators
            .iter()
            .filter(|o| !matches!(o.unspan(), Value::Line(_)))
            .collect();
        // A `for e in v` element: the iterator's step of its index, then the read at it — the
        // read is the block's last operation, so the index after the statement is the one read.
        if let [step, elem] = ops[..]
            && let Value::Set(i, _) = step.unspan()
            && let Value::Call(_, ra) = elem.unspan()
            && matches!(ra.get(2).map(Value::unspan), Some(Value::Var(v)) if v == i)
            && let Some((header, size, idx, raw)) = read(elem)
        {
            return Some((header, size, idx, None, raw));
        }
        // The `!` discharge (`handle_present`): `__ncr = v[i]; if !__ncr { panic(…) } else
        // { null }; __ncr` — the halting statement leaves `__ncr` as the read left it, so the
        // block answers the element itself, as the `?` form does on a hit.  The bind keeps its
        // `rec != 0` test, so a miss after a panic that returned still resolves the store.
        if let [first, halt, answer] = ops[..]
            && let Value::Set(ncr, elem) = first.unspan()
            && matches!(answer.unspan(), Value::Var(v) if v == ncr)
            && self.halts_on_null(halt, *ncr)
        {
            let (header, size, idx, raw) = read(elem)?;
            return Some((header, size, idx, Some(self.var(*ncr)), raw));
        }
        let [first, last] = ops[..] else {
            return None;
        };
        let Value::Set(ncc, elem) = first.unspan() else {
            return None;
        };
        let (header, size, idx, raw) = read(elem)?;
        let Value::If(cond, hit, _) = last.unspan() else {
            return None;
        };
        let tests_ncc = matches!(cond.unspan(), Value::Call(def_nr, args) if args.len() == 1
            && (*def_nr as usize) < data.definitions.len()
            && data.def(*def_nr).name() == "OpConvBoolFromRef"
            && matches!(args[0].unspan(), Value::Var(v) if v == ncc));
        let answers_ncc = matches!(Self::arm_value(hit).unspan(), Value::Var(v) if v == ncc);
        (tests_ncc && answers_ncc).then(|| (header, size, idx, Some(self.var(*ncc)), raw))
    }

    /// Why [`Self::held_element_bind`] answered `None` for a bind that reads a vector element
    /// (`OpGetVector[Nullable]`) somewhere in its value — the census's reason, the first of
    /// its tests that fails: the vector is not held for the loop, the index is neither a
    /// variable nor a counter, or the element read stands in a bind the clause has no shape
    /// for (a `!` discharge was one until the clause learnt it).  `None` when the bind reads
    /// no element — that is not the clause's pattern — or the census is off.
    fn held_element_miss(&self, op: &Value) -> Option<&'static str> {
        if !crate::rewrite_census::declines_wanted()
            || crate::env_once!(std::env::var("LOFT_NO_RECPTR_HELD").is_ok_and(|v| v != "0"))
        {
            return None;
        }
        let Value::Set(_, value) = op.unspan() else {
            return None;
        };
        let data = self.cx.data;
        let mut read: Option<&[Value]> = None;
        value.any_node(&mut |n| {
            if let Value::Call(d, args) = n
                && args.len() == 3
                && (*d as usize) < data.definitions.len()
                && matches!(data.def(*d).name(), "OpGetVector" | "OpGetVectorNullable")
            {
                read = Some(args);
                return true;
            }
            false
        });
        let args = read?;
        let Some(header) = self.held_vector(&args[0]) else {
            return Some("the element's vector is not held for the loop");
        };
        if !matches!(args[2].unspan(), Value::Var(_))
            && self.counter_index(&args[2], &header).is_none()
        {
            return Some("the index is neither a variable nor a counter");
        }
        Some("the element read stands in a bind the clause has no shape for")
    }

    /// The `!` discharge's halting statement for `ncr`: `if !ncr { panic(…) } else { null }`
    /// (`handle_present`).  Its only effect is the panic, which reads `ncr` and writes no
    /// variable, so `ncr` holds the element the read bound.  Any other statement — another
    /// test, a non-panic arm, an else arm that does something — may change what the block
    /// answers, and is not this shape.
    fn halts_on_null(&self, stmt: &Value, ncr: u16) -> bool {
        let data = self.cx.data;
        let named = |d: u32, name: &str| {
            (d as usize) < data.definitions.len() && data.def(d).name() == name
        };
        let Value::If(cond, hit, miss) = stmt.unspan() else {
            return false;
        };
        let tests_null = matches!(cond.unspan(), Value::Call(not, a) if a.len() == 1
            && named(*not, "OpNot")
            && matches!(a[0].unspan(), Value::Call(conv, b) if b.len() == 1
                && named(*conv, "OpConvBoolFromRef")
                && matches!(b[0].unspan(), Value::Var(v) if *v == ncr)));
        let panics = matches!(Self::arm_value(hit).unspan(), Value::Call(p, _) if super::runtime_name(data, *p) == "n_panic");
        let nothing_else = matches!(Self::arm_value(miss).unspan(), Value::Null)
            || matches!(miss.unspan(), Value::Block(b) if b.operators.iter().all(|o| matches!(o.unspan(), Value::Line(_))));
        tests_null && panics && nothing_else
    }

    /// A scalar field read or in-place write of a record view whose address an enclosing block
    /// holds (`bind_record_ptr`), through that address; `None` for any other access.
    fn rec_ptr_access(
        &mut self,
        name: &str,
        args: &[Value],
        ind: usize,
    ) -> Result<Option<E>, String> {
        let (getter, base, fld) = match (name, args) {
            (
                "OpGetInt" | "OpGetFloat" | "OpGetSingle" | "OpGetEnum" | "OpGetInt4"
                | "OpGetInt4Raw" | "OpGetInt4Full",
                [base, fld],
            )
            | (
                "OpGetByte" | "OpGetByteNullable" | "OpGetShort" | "OpGetShortRaw"
                | "OpGetShortFull",
                [base, fld, _],
            ) => (true, base, fld),
            ("OpSetInt" | "OpSetFloat" | "OpSetSingle" | "OpSetEnum", [base, fld, _]) => {
                (false, base, fld)
            }
            ("OpGetText", [base, fld]) => return self.rec_ptr_text(base, fld, ind),
            _ => return Ok(None),
        };
        let Some((root, off)) = crate::opt::body_writes::view_field(self.cx.data, base, fld) else {
            return Ok(None);
        };
        let Some((_, pa, pl)) = self
            .rec_ptrs
            .iter()
            .rev()
            .find(|(v, _, _)| *v == root)
            .cloned()
        else {
            return Ok(None);
        };
        let Ok(off) = u32::try_from(off) else {
            return Ok(None);
        };
        if getter {
            let (f, k) = Self::pa_reader(name).ok_or("a read with no address reader")?;
            if args.len() == 3 {
                let min = c_long(Self::literal(&args[2], "minimum")?);
                return Ok(Some(E::new(format!("{f}(cx, {pa}, {off}, {min})"), k)));
            }
            return Ok(Some(E::new(format!("{f}(cx, {pa}, {off})"), k)));
        }
        let val = self.expr(&args[2], ind)?;
        let (ty, val) = match name {
            "OpSetInt" => ("int64_t", as_int(val)?),
            "OpSetFloat" => ("double", as_float(val)?),
            "OpSetSingle" => ("float", as_single(val)?),
            _ => ("uint8_t", as_enum(val)?),
        };
        let t = self.temp(match name {
            "OpSetInt" => CType::Int,
            "OpSetFloat" => CType::Float,
            "OpSetSingle" => CType::Single,
            _ => CType::Enum,
        });
        self.line(ind, &format!("{t} = ({ty}) ({val});"));
        let root = self.var(root);
        Ok(Some(E::new(
            format!(
                "loft_pa_set_at(cx, {pa}, {pl}, {off}, &{t}, sizeof({ty}), {root}, {})",
                self.site()
            ),
            K::Void,
        )))
    }

    /// `@FR-R-RecPtr`'s text clause — `OpGetText(r, off)` of a view whose address was taken
    /// under the base clause (`text_ptrs`): the string record one load at the address,
    /// resolved in the view's own store; the null address answers the null text, as the store
    /// read of the null record does.  A view where the operand is read (`field_view`), else
    /// the owned copy the plain read makes.
    fn rec_ptr_text(&mut self, base: &Value, fld: &Value, ind: usize) -> Result<Option<E>, String> {
        let Value::Var(root) = base.unspan() else {
            return Ok(None);
        };
        let Some((_, pa, _)) = self
            .rec_ptrs
            .iter()
            .rev()
            .find(|(v, _, _)| v == root)
            .cloned()
        else {
            return Ok(None);
        };
        if !self.text_ptrs.contains(&pa) {
            return Ok(None);
        }
        let off = Self::literal(fld, "field")?;
        let read = format!(
            "loft_pa_text(cx, {pa}, {off}, {}.store_nr)",
            self.var(*root)
        );
        crate::rewrite_census::fired("R-RecPtr/text", 1);
        if std::mem::take(&mut self.field_view) {
            return Ok(Some(E::new(read, K::View)));
        }
        let t = self.temp(CType::Text);
        self.line(ind, &format!("loft_text_free(cx, &{t});"));
        self.line(ind, &format!("{t} = loft_text_own(cx, {read});"));
        Ok(Some(self.held(t, CType::Text)))
    }

    /// `@FR-R-FormatAppend` at emission: `dest += { w = ""; <writes into w>; w }`, where every
    /// statement after the clear is a format-family write into `w` (an `OpFormat…` or
    /// `OpAppend…` with `w` as its target) that names neither `w` elsewhere nor the
    /// destination, is the same writes made to `dest` directly — what appending the work text
    /// afterwards leaves.  The parser applies the rule to `x += "…"`; this takes the shapes it
    /// leaves, `big = big + "{ch}"` among them.  `None` for any other value.  A formatted value
    /// leaves an absent text absent only when it is appended whole, so a destination that may
    /// be absent (a `text?`) keeps the work text too.  `LOFT_NO_FORMAT_INTO=1` keeps every one.
    fn format_into_dest(
        &mut self,
        dest: &Value,
        val: &Value,
        ind: usize,
    ) -> Result<Option<E>, String> {
        if crate::env_once!(std::env::var("LOFT_NO_FORMAT_INTO").is_ok_and(|v| v != "0")) {
            return Ok(None);
        }
        let Value::Block(b) = val.unspan() else {
            return Ok(None);
        };
        let ops: Vec<&Value> = b
            .operators
            .iter()
            .filter(|o| !matches!(o.unspan(), Value::Line(_)))
            .collect();
        let [clear, writes @ .., last] = &ops[..] else {
            return Ok(None);
        };
        let Value::Var(w) = last.unspan() else {
            return Ok(None);
        };
        let w = *w;
        if !matches!(clear.unspan(), Value::Set(x, t) if *x == w && matches!(t.unspan(), Value::Text(s) if s.is_empty()))
            || writes.is_empty()
            || self.shapes.get(w as usize) != Some(&CType::Text)
        {
            return Ok(None);
        }
        let may_be_absent = match dest.unspan() {
            Value::Var(x) => self.vars.may_be_absent(*x),
            Value::TupleGet(x, i) => match self.vars.tp(*x).base() {
                crate::data::Type::Tuple(members) => members
                    .get(*i as usize)
                    .is_none_or(crate::data::Type::link_nullable),
                _ => true,
            },
            _ => false,
        };
        if may_be_absent {
            return Ok(None);
        }
        let data = self.cx.data;
        let mut dest_vars: Vec<u16> = Vec::new();
        dest.walk(&mut |n| {
            if let Value::Var(x) = n.unspan() {
                dest_vars.push(*x);
            }
        });
        if dest_vars.contains(&w) {
            return Ok(None);
        }
        let ok = writes.iter().all(|op| {
            let Value::Call(d, args) = op.unspan() else {
                return false;
            };
            let name = if (*d as usize) < data.definitions.len() {
                data.def(*d).name()
            } else {
                return false;
            };
            if !(name.starts_with("OpFormat") || name.starts_with("OpAppend"))
                || !matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == w)
            {
                return false;
            }
            let mut untouched = true;
            for a in &args[1..] {
                a.walk(&mut |n| {
                    if let Value::Var(x) = n.unspan()
                        && (*x == w || dest_vars.contains(x))
                    {
                        untouched = false;
                    }
                });
            }
            untouched
        });
        if !ok {
            return Ok(None);
        }
        let target = self.text_dest(dest)?;
        self.work_alias = Some((w, target));
        let r = writes.iter().try_for_each(|op| self.stmt(op, ind));
        self.work_alias = None;
        r?;
        crate::rewrite_census::fired("R-FormatAppend/c", 1);
        Ok(Some(E::new("((void) 0)", K::Void)))
    }

    /// `@FR-R-HandOver`'s rotate clause (native's `Output::output_rotate_site`): when the vector
    /// is full (`loft_rotate_into` admits it) the copy goes into the oldest element and the
    /// slots rotate, S runs, and the suffix-keep callee's `__nk` twin runs the rest of its body;
    /// otherwise every statement of the range as written.  The index of the range's last
    /// statement, or `None` where `ops[at]` opens no site.  `LOFT_NO_HAND_OVER=1` keeps the
    /// statements as written.
    fn rotate_site(
        &mut self,
        ops: &[Value],
        at: usize,
        ind: usize,
    ) -> Result<Option<usize>, String> {
        if self.gen_elem.is_some() || self.nk_skip.is_some() {
            return Ok(None);
        }
        let Some(site) = crate::lower::hand_over::site(ops, at, self.cx.data, self.cx.stores)
        else {
            return Ok(None);
        };
        let Some((plan, count)) = self.cx.stores.plain_vectors_of(site.elem_tp) else {
            return Ok(None);
        };
        if crate::lower::hand_over::keep_statement(self.cx.data, site.g).is_none() {
            return Ok(None);
        }
        let elem_size = u32::from(self.cx.stores.size(site.elem_tp));
        let pairs: Vec<String> = plan[..count]
            .iter()
            .flat_map(|(o, s)| [format!("{o}u"), format!("{s}u")])
            .collect();
        let plan_c = if pairs.is_empty() {
            "(const uint32_t *) 0".to_string()
        } else {
            format!("(const uint32_t[]){{ {} }}", pairs.join(", "))
        };
        let vec = self.expr(&site.vector, ind)?;
        let vec = as_ref(vec)?;
        // An apart source (`@FR-R-Apart` instance 4) rotates in from its field buffers.
        let rotate = if let Some(apart) =
            self.apr_rotate(site.src, &vec, elem_size, site.k, &plan_c, count)
        {
            apart
        } else {
            let src = self.expr(site.src, ind)?;
            let src = as_ref(src)?;
            format!(
                "loft_rotate_into(cx, {vec}, {src}, {elem_size}u, INT64_C({}), {plan_c}, {count})",
                site.k
            )
        };
        self.line(ind, &format!("if ({rotate}) {{"));
        for s in &site.between {
            self.stmt(s, ind + 1)?;
        }
        let call = Value::Call(site.g, vec![site.owner.clone(), Value::Int(1)]);
        self.nk_call = Some(site.g);
        self.stmt(&call, ind + 1)?;
        if self.nk_call.take().is_some() {
            return Err("the rotate's call of its suffix keep took no __nk twin".into());
        }
        self.line(ind, "} else {");
        for s in &site.range {
            self.stmt(s, ind + 1)?;
        }
        self.line(ind, "}");
        crate::rewrite_census::fired("R-HandOver/rotate", 1);
        Ok(Some(site.last))
    }

    fn null_into(&mut self, target: &str, c: CType, ind: usize) {
        let s = match c {
            CType::Int => format!("{target} = LOFT_NULL;"),
            CType::Int32 => format!("{target} = LOFT_NULL32;"),
            CType::Bool => format!("{target} = LOFT_BOOL_NULL;"),
            CType::Text => format!("loft_text_set(cx, &{target}, loft_null_text(cx));"),
            CType::Ref => format!("{target} = loft_ref_null(cx);"),
            CType::Enum => format!("{target} = 255;"),
            CType::Float => format!("{target} = (double) NAN;"),
            CType::Single => format!("{target} = (float) NAN;"),
            CType::Char => format!("{target} = 0;"),
            CType::Fn => format!("{target} = loft_fn_of(cx, LOFT_NULL);"),
            CType::Ptr(_) | CType::Tr(_) | CType::TrVec => format!("{target} = 0;"),
            CType::Tuple(id) => {
                for (i, e) in self.cx.tuple_shapes(id).into_iter().enumerate() {
                    self.null_into(&format!("{target}.f{i}"), e, ind);
                }
                return;
            }
            CType::Void => return,
        };
        self.line(ind, &s);
    }

    /// A statement that calls into a frame first records the line it calls from, which
    /// `stack_trace()` reports as the callee frame's `line` (`cr_call_site`, STACKTRACE.md).
    /// A wrapped statement leaves it to the one it wraps, which is written as one of its own.
    fn note_site(&mut self, v: &Value, ind: usize) {
        if let Value::Line(n) = v {
            self.cur_line = *n;
            if self.cx.trace_sites && *n != 0 {
                self.line(ind, &format!("loft_frame_site(cx, {n});"));
            }
            // A debugger's line table (`Cx::source_lines`): the statements that follow are this
            // loft line's.  A directive starts its own line; `statement_count` passes over it.
            if self.cx.source_lines && *n != 0 && *n != self.marked_line {
                self.marked_line = *n;
                if self.marked_file.is_empty() {
                    self.marked_file = c_string(
                        &self
                            .cx
                            .source_name(&self.cx.data.def(self.d).position().file),
                    );
                }
            }
        } else if self.cur_line != 0
            && !matches!(v, Value::Block(_) | Value::Insert(_) | Value::Span(_))
            && crate::frame_calls::calls_a_frame(self.cx.data, v)
        {
            self.line(ind, &format!("loft_frame_site(cx, {});", self.cur_line));
        }
    }

    /// `@FR-E-Report` — where a fault on the current statement is reported: the function's
    /// source file and the statement's line, as the two trailing arguments of a `_at` setter.
    fn site(&self) -> String {
        if let Some((file, line)) = &self.span_site {
            return format!("{file}, {line}");
        }
        // A body with no line marker before the fault (a one-line lambda) reports at its
        // declaration, as the interpreter's frame does.
        let pos = self.cx.data.def(self.d).position();
        let line = if self.cur_line == 0 {
            pos.line
        } else {
            self.cur_line
        };
        format!("{}, {line}", c_string(&self.cx.source_name(&pos.file)))
    }

    /// Write `inner` with `pos` as the site its faults report at (`Self::site`).
    fn in_span<T>(
        &mut self,
        pos: &crate::lexer::Position,
        inner: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let saved = if pos.line == 0 {
            self.span_site.clone()
        } else {
            self.span_site
                .replace((c_string(&self.cx.source_name(&pos.file)), pos.line))
        };
        let r = inner(self);
        self.span_site = saved;
        r
    }

    /// The `_at` suffix and the site arguments of a helper that reports a fault, or neither
    /// for its guarded (`Nullable`) twin, which says nothing.
    fn fault_at(&self, report: bool) -> (&'static str, String) {
        if report {
            ("_at", format!(", {}", self.site()))
        } else {
            ("", String::new())
        }
    }

    /// A program write (`OpSet*`) as its `_at` setter: `f(args…, file, line)`.
    fn set_at(&self, f: &str, args: &[String]) -> E {
        E::new(
            format!("{f}(cx, {}, {})", args.join(", "), self.site()),
            K::Void,
        )
    }

    /// Emit `v` for its effect.
    /// `@FR-R-Destination`'s callee half: the scalar locals a `__d` twin answers.
    fn ds_decls(&mut self) {
        if let Some(ds) = &self.ds {
            for (k, sc) in ds.scalars.iter().enumerate() {
                let c = super::dest_scalar_ctype(sc);
                self.decls
                    .push(format!("{} loft_ds{k} = 0;", held(self.cx, c)));
            }
        }
    }

    /// `@FR-R-Destination`'s callee half: a write to a scalar field of the buffer, by that
    /// field's own setter, is the twin's local — the field lies past the caller's element the
    /// buffer stands for.
    fn dest_scalar_set(
        &mut self,
        name: &str,
        args: &[Value],
        ind: usize,
    ) -> Result<Option<E>, String> {
        let Some(ds) = &self.ds else { return Ok(None) };
        let [base, off, val] = args else {
            return Ok(None);
        };
        if !matches!(base.unspan(), Value::Var(b) if *b == ds.rb) {
            return Ok(None);
        }
        let Value::Int(off) = off.unspan() else {
            return Ok(None);
        };
        let Some(k) = ds
            .scalars
            .iter()
            .position(|sc| sc.off == i64::from(*off) && sc.setter == name)
        else {
            return Ok(None);
        };
        let c = super::dest_scalar_ctype(&ds.scalars[k]);
        let e = self.expr(val, ind)?;
        let v = match c {
            CType::Float => as_float(e)?,
            CType::Single => as_single(e)?,
            CType::Bool => as_bool(e)?,
            _ => as_int(e)?,
        };
        Ok(Some(E::new(format!("loft_ds{k} = {v}"), K::Void)))
    }

    /// `@FR-R-Destination`'s callee half: `return buf` answers the scalar locals.
    fn dest_return(&mut self, ind: usize) {
        let n = self.ds.as_ref().map_or(0, |ds| ds.scalars.len());
        let CType::Tuple(id) = self.ret else { return };
        let r = self.temp(self.ret);
        let parts: Vec<String> = (0..n).map(|k| format!("loft_ds{k}")).collect();
        self.line(
            ind,
            &format!("{r} = (loft_tup{id}){{ {} }};", parts.join(", ")),
        );
        self.ret_held(&r, ind);
    }

    /// `@FR-R-Destination`'s caller half (`lower::destination::site`): the element's mint,
    /// hoisted above the chain, then each call into its destination — the callee's `__d` twin
    /// writing the moved field into the element and answering its scalars — and its `ok` arm
    /// with the moves gone; the element finished only where the plain form moved every result,
    /// and each destination filled so far released on a failing path.  `LOFT_NO_DESTINATION=1`
    /// keeps the buffer and the move.
    fn destination_site(
        &mut self,
        ops: &[Value],
        i: usize,
        ind: usize,
    ) -> Result<Option<usize>, String> {
        // A transient twin builds its elements outside the store: the plain form's placed buffer
        // and move are what its arms answer (`body::transient`).
        if !crate::lower::destination::enabled() || self.gen_elem.is_some() || self.tr.is_some() {
            return Ok(None);
        }
        let site = {
            let mut memo = self.cx.dest_memo.borrow_mut();
            crate::lower::destination::site(ops, i, self.cx.data, self.cx.stores, self.d, &mut memo)
        };
        let Some(site) = site else { return Ok(None) };
        // Every level's callee answers through its `__d` twin, which reads its body.
        let mut level = Some(&site.top);
        while let Some(l) = level {
            if !self.cx.body_seen(self.d, l.callee) {
                return Ok(None);
            }
            level = l.inner.as_deref();
        }
        for m in &site.mint {
            self.stmt(m, ind)?;
        }
        let mut names: Vec<String> = Vec::new();
        let mut filled: Vec<(Value, u16)> = Vec::new();
        self.destination_level(&site.top, &mut names, &mut filled, ind)?;
        Ok(Some(site.last))
    }

    /// Resolve the chain's `__ds#m#.k` placeholders to the C tuples already named.
    fn destination_names(&mut self, v: &Value, names: &[String]) -> Value {
        let mut v = v.clone();
        let mut made: Vec<(String, K)> = Vec::new();
        v.map_nodes(&mut |n| {
            if let Value::RawExpr(e) = n
                && e.starts_with("__ds#")
            {
                for (m, t) in names.iter().enumerate() {
                    let pre = format!("__ds#{m}#.");
                    if let Some(k) = e.strip_prefix(&pre) {
                        *e = format!("{t}.f{k}");
                        made.push((e.clone(), K::Int));
                        break;
                    }
                }
            }
        });
        for (code, _) in made {
            let (t, k) = code.split_once(".f").unwrap_or(("", "0"));
            let kind = self
                .temps
                .iter()
                .find(|(n, _)| n == t)
                .and_then(|(_, c)| match c {
                    CType::Tuple(id) => k
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| self.cx.tuple_shapes(*id).get(i).copied()),
                    _ => None,
                })
                .map_or(K::Int, kind_of);
            self.raw.insert(code, kind);
        }
        v
    }

    fn destination_level(
        &mut self,
        level: &crate::lower::destination::Level,
        names: &mut Vec<String>,
        filled: &mut Vec<(Value, u16)>,
        ind: usize,
    ) -> Result<(), String> {
        let mut args: Vec<Value> = level
            .call_args
            .iter()
            .map(|a| self.destination_names(a, names))
            .collect();
        args[level.at] = level.dest.clone();
        let call = Value::Call(level.callee, args);
        let Value::Call(_, a) = &call else {
            unreachable!()
        };
        self.ds_site = Some((level.callee, a.as_ptr() as usize));
        let e = self.expr(&call, ind)?;
        if self.ds_site.take().is_some() {
            return Err(format!(
                "@FR-R-Destination: the rewritten call of {} was written without its twin",
                self.cx.data.def(level.callee).name()
            ));
        }
        let shape = &level.shape;
        let id = self
            .cx
            .tuple_id(shape.scalars.iter().map(super::dest_scalar_ctype).collect());
        let t = self.temp(CType::Tuple(id));
        self.line(ind, &format!("{t} = {};", e.code));
        names.push(t.clone());
        filled.push((level.dest.clone(), shape.vt));
        self.line(ind, &format!("if ({t}.f{} == 1) {{", level.ok));
        for op in &level.pre {
            if matches!(op, Value::Line(_)) {
                continue;
            }
            let op = self.destination_names(op, names);
            self.stmt(&op, ind + 1)?;
        }
        if let Some(inner) = &level.inner {
            self.destination_level(inner, names, filled, ind + 1)?;
        }
        for op in &level.post {
            if matches!(op, Value::Line(_)) {
                continue;
            }
            let op = self.destination_names(op, names);
            self.stmt(&op, ind + 1)?;
        }
        self.line(ind, "} else {");
        for (d, vt) in filled.clone().iter().rev() {
            self.cx.copy_type(*vt)?;
            let r = self.expr(d, ind + 1)?;
            self.line(
                ind + 1,
                &format!(
                    "loft_remove_claims(cx, loft_types, {vt_c}, {});",
                    as_ref(r)?,
                    vt_c = self.cx.type_number(*vt),
                ),
            );
        }
        self.stmt(&level.else_v, ind + 1)?;
        self.line(ind, "}");
        filled.pop();
        names.pop();
        Ok(())
    }

    /// `@FR-R-AppendTwin` — `X += f(args)` where f has an append twin (`opt::append_twin`):
    /// written as the call of `f__ap` with X as its buffer, so f's appends land after X's
    /// elements.  `LOFT_NO_APPEND_TWIN=1` keeps the copy.
    fn append_site(&mut self, v: &Value, ind: usize) -> Result<bool, String> {
        if !crate::keys::append_twin_enabled() || self.gen_elem.is_some() || self.tr.is_some() {
            return Ok(false);
        }
        let mut memo = std::mem::take(&mut self.ap_memo);
        let site = crate::opt::append_twin::call_site(v, self.cx.data, self.d, &mut memo);
        self.ap_memo = memo;
        let Some(site) = site else { return Ok(false) };
        if !self.cx.body_seen(self.d, site.callee) {
            return Ok(false);
        }
        let mut args = site.args.to_vec();
        args[site.at] = site.dest.clone();
        let call = Value::Call(site.callee, args);
        let Value::Call(_, a) = &call else {
            unreachable!()
        };
        self.ap_site = Some((site.callee, a.as_ptr() as usize));
        let e = self.expr(&call, ind)?;
        if self.ap_site.take().is_some() {
            return Err(format!(
                "@FR-R-AppendTwin: the rewritten call of {} was written without its twin",
                self.cx.data.def(site.callee).name()
            ));
        }
        // The twin answers the buffer it filled, which the statement does not read: discarded
        // as the call-statement leg discards a value, or a strict `-Werror` build refuses the
        // windowed spelling's comma expression (`-Wunused-value`).
        if e.kind == K::Void {
            self.line(ind, &format!("{};", e.code));
        } else {
            self.line(ind, &format!("(void) {};", e.code));
        }
        Ok(true)
    }

    /// Does this call go to the callee's `__ap` twin?  The statement-level site's own call
    /// (matched by callee and argument slice), or — inside a twin — a call handed the twin's
    /// buffer, or a view of it, as the callee's buffer: eligibility admitted the twin only
    /// where every such callee has a twin of its own.
    fn append_call(&mut self, d: u32, args: &[Value]) -> bool {
        let site = self
            .ap_site
            .is_some_and(|(c, at)| c == d && at == args.as_ptr() as usize);
        if site {
            self.ap_site = None;
        }
        let handed = !site
            && self.ap_buf.is_some()
            && self
                .cx
                .data
                .def(d)
                .hidden_return_buffer_attr()
                .and_then(|at| args.get(at))
                .is_some_and(|a| matches!(a.unspan(), Value::Var(x) if self.ap_views.contains(x)));
        if site || handed {
            crate::rewrite_census::fired("R-AppendTwin", 1);
        }
        site || handed
    }

    fn stmt(&mut self, v: &Value, ind: usize) -> Result<(), String> {
        if self.nk_skip == Some(std::ptr::from_ref(v.unspan()) as usize) {
            return Ok(());
        }
        if !matches!(v.unspan(), Value::Line(_)) {
            self.stmt_seq += 1;
        }
        // `@FR-R-DecodeView`'s structure clause: a statement over positions.
        if self.ps.is_some() && self.ps_stmt(v, ind)? {
            return Ok(());
        }
        // `@FR-R-DecodeView`: a span local's holder, placed on its slice guard's fallback only.
        if self.dv.is_some() && self.dv_stmt(v, ind)? {
            return Ok(());
        }
        // `@FR-R-SameRead`'s filed clause: what the previous statement filed reaches this one
        // only when it is a lookup's binding; every other statement forgets it (a line marker
        // is no statement).
        if matches!(v.unspan(), Value::Line(_)) {
            return self.stmt_inner(v, ind);
        }
        let filed = self.filed.take();
        if let Value::Set(_, rhs) = v.unspan()
            && let Value::Call(g, _) = rhs.unspan()
            && self.cx.data.def(*g).name() == "OpGetRecord"
        {
            self.filed_next = filed;
        }
        let r = self.stmt_inner(v, ind);
        self.filed_next = None;
        if r.is_ok() {
            self.filed = self.filed_record(v);
        }
        r
    }

    /// `OpFinishRecord(parent, rec, tp, fld)` filing `rec` into field `fld` of `parent`, a hash
    /// with one 8-byte integer key reached by a pure path: that path, the hash's type, `rec`.
    fn filed_record(&self, v: &Value) -> Option<(crate::opt::writes::PathKey, u16, u16)> {
        let Value::Call(d, args) = v.unspan() else {
            return None;
        };
        if self.cx.data.def(*d).name() != "OpFinishRecord" {
            return None;
        }
        let [parent, Value::Var(rec), tp, fld] = args.as_slice() else {
            return None;
        };
        let (Value::Int(tp), Value::Int(fld)) = (tp.unspan(), fld.unspan()) else {
            return None;
        };
        let (root, mut offs) = crate::opt::writes::vector_path(self.cx.data, parent)?;
        let crate::database::Parts::Struct(fields) =
            &self.cx.stores.types.get(usize::try_from(*tp).ok()?)?.parts
        else {
            return None;
        };
        let f = fields.get(usize::try_from(*fld).ok()?)?;
        let ht = self.cx.stores.types.get(f.content as usize)?;
        if !matches!(ht.parts, crate::database::Parts::Hash(..))
            || ht.keys.len() != 1
            || !matches!(ht.keys[0].type_nr, 1 | 2)
        {
            return None;
        }
        offs.push(i64::from(f.position));
        Some(((root, offs), f.content, *rec))
    }

    fn stmt_inner(&mut self, v: &Value, ind: usize) -> Result<(), String> {
        if !self.lr.is_empty() && self.loop_record_stmt(v) {
            return Ok(());
        }
        if !self.room_minted.is_empty() && !self.room_keeps(v) {
            self.room_minted.clear();
        }
        // `@FR-R-DeferredCopy`: a deferred bind takes the source's reference; any statement that
        // may write a source's store takes the copies it would otherwise disturb first.
        if let Value::Set(var, rhs) = v.unspan()
            && self.dc_set(v, *var, rhs, ind).is_some()
        {
            return Ok(());
        }
        self.dc_before(v, ind);
        if self.append_site(v, ind)? {
            // The twin grew the vector as the plain append does, so the headers held for it
            // are derived again here (`@FR-R-Header`'s growth half) — under a span too, which
            // `append_site` reads through.
            self.refresh_grown_header(v, ind);
            return Ok(());
        }
        // `@FR-E-Report` — an assignment or `return` of a located value (an inlined leaf's
        // statements carry their line as a span on the value) reports a fault in it at that
        // line, whichever writer the statement takes.
        let at = match v.unspan() {
            Value::Set(_, e) | Value::Return(e) => innermost_span(e),
            _ => None,
        };
        let r = match at {
            Some(p) => self.in_span(&p, |s| s.stmt_kind(v, ind)),
            None => self.stmt_kind(v, ind),
        };
        if r.is_ok()
            && let Value::Set(var, _) = v.unspan()
        {
            self.refresh_rebound_header(*var, ind);
            self.dc_after(v, ind);
        }
        // A span is emitted as the statement it wraps, which refreshes for itself.
        if r.is_ok() && !matches!(v, Value::Span(_)) {
            self.refresh_grown_header(v, ind);
        }
        // `LOFT_C_WHERE=1`: a refusal names the innermost statement it came from, on stderr.
        if let Err(why) = &r
            && !self.where_told
            && std::env::var("LOFT_C_WHERE").is_ok_and(|w| w != "0")
            && !matches!(
                v.unspan(),
                Value::Block(_) | Value::Loop(_) | Value::If(..) | Value::Insert(_)
            )
        {
            self.where_told = true;
            let mut at = format!("{v:?}");
            at.truncate(600);
            eprintln!(
                "loft: --emit-c: {}: {why}\n  at: {at}",
                self.cx.data.def(self.d).original_name()
            );
        }
        r
    }

    /// `@FR-H-KeepRoom`: may a just-minted wrapper's vector still be the mint's empty one after
    /// statement `v`?  A line marker, a binding of one of its fields, and the zero itself.
    fn room_keeps(&self, v: &Value) -> bool {
        let data = self.cx.data;
        let of_minted =
            |x: &Value| matches!(x.unspan(), Value::Var(w) if self.room_minted.contains_key(w));
        match v.unspan() {
            Value::Line(_) => true,
            Value::Set(_, x) => matches!(x.unspan(), Value::Call(op, a)
                if data.def(*op).name() == "OpGetField" && a.first().is_some_and(of_minted)),
            Value::Call(op, a) => {
                data.def(*op).name() == "OpSetInt4"
                    && a.first().is_some_and(of_minted)
                    && matches!(a.get(2).map(Value::unspan), Some(Value::Int(0)))
            }
            _ => false,
        }
    }

    /// `@FR-R-Header`'s rebind clause: after `var` is rebound, every header an enclosing loop
    /// holds for it as a bare variable is derived again — element base included — so it
    /// describes the vector `var` names now (`hoist::rebound_apart_headers`).
    fn refresh_rebound_header(&mut self, var: u16, ind: usize) {
        let held: Vec<String> = self
            .headers
            .iter()
            .flat_map(|f| f.iter())
            .filter(|(p, _, _)| p.0 == var && p.1.is_empty())
            .map(|(_, h, _)| h.clone())
            .collect();
        for h in held {
            let v = self.var(var);
            self.line(ind, &format!("{h} = loft_vh_of(cx, {v});"));
        }
    }

    /// `@FR-R-Header`'s growth half: after statement `op` — when it is one `apart::growth_args`
    /// recognises — every grown header held for a variable it names is derived again, element
    /// base included, so the reads after it see the vector's record, length and memory now.
    fn refresh_grown_header(&mut self, op: &Value, ind: usize) {
        if self.grown_headers.is_empty() {
            return;
        }
        let passed = std::mem::take(&mut self.kh_passed);
        let Some(xs) = crate::opt::apart::growth_args(op, self.cx.data) else {
            return;
        };
        for x in xs {
            let held: Vec<String> = self
                .headers
                .iter()
                .flat_map(|f| f.iter())
                .filter(|(p, h, _)| {
                    p.0 == x
                        && p.1.is_empty()
                        && self.grown_headers.contains(h)
                        && !passed.contains(h)
                })
                .map(|(_, h, _)| h.clone())
                .collect();
            for h in held {
                let v = self.var(x);
                self.line(ind, &format!("{h} = loft_vh_of(cx, {v});"));
            }
        }
    }

    /// A loop: its held vectors and its push window before it, the window closed after —
    /// written twice under `@FR-R-Alias`'s versioned clause (`distinct_version`): the copy
    /// that assumes the parameters apart from the return buffer runs when a test of their
    /// store numbers says so at its entry, the plain one otherwise.
    fn loop_stmt(&mut self, b: &Block, ind: usize) -> Result<(), String> {
        // `@FR-R-Range`'s relational step clause: a range that holds throughout this loop's
        // body (`Ranges::bodies`) narrows the facts its statements are written under.
        let narrowed = self.body_facts(b.scope);
        let pushed = narrowed.is_some();
        if let Some(facts) = narrowed {
            self.range_override.push(std::rc::Rc::new(facts));
        }
        let r = self.loop_stmt_facts(b, ind);
        if pushed {
            self.range_override.pop();
        }
        r
    }

    /// The facts the body of the loop `scope` is written under where `Ranges::bodies` narrows a
    /// variable there; `None` where it narrows none.
    fn body_facts(&mut self, scope: u16) -> Option<crate::opt::range::Ranges> {
        if crate::env_once!(std::env::var("LOFT_NO_RANGE_ARITH").is_ok_and(|v| v != "0")) {
            return None;
        }
        let facts = self.nn_facts();
        let body = facts.1.bodies.get(&scope)?;
        let mut over = self
            .range_override
            .last()
            .map_or_else(|| facts.1.clone(), |o| (**o).clone());
        for (v, r) in body {
            over.vars.insert(*v, *r);
        }
        Some(over)
    }

    /// `@FR-R-Range`'s INDEX clause: an element index the range proof shows non-negative is
    /// handed to the accessor as such (`loft_nonneg`), so its from-the-end wrap folds away.
    /// Answers the argument and the accessor suffix (`_nn`, the accessors that test the index
    /// with one unsigned compare).
    ///
    /// @PLN217 — the accessor takes the index as the build's integer (`as_wint`).  In a 32-bit
    /// build a 64-bit index is narrowed there, and one past the width reads null, which is
    /// negative: so the claim is made for such an index only when the proof also bounds it
    /// inside the width.
    fn index_arg(&mut self, idx: &Value, index: E) -> Result<(String, &'static str), String> {
        let narrowed = crate::keys::width32_all() && index.kind != K::Int32;
        let code = as_wint(index)?;
        if crate::env_once!(std::env::var("LOFT_NO_RANGE_ARITH").is_ok_and(|v| v != "0")) {
            return Ok((code, ""));
        }
        let facts = self.nn_facts();
        let over = self.range_override.last().cloned();
        let ranges = over.as_deref().unwrap_or(&facts.1);
        match crate::opt::range::range(self.cx.data, &facts.0, ranges, idx, 0) {
            Some((lo, hi)) if lo >= 0 && (!narrowed || hi <= i64::from(i32::MAX)) => {
                crate::rewrite_census::fired("R-Range/index", 1);
                let site = format!("\"R-Range:{}\"", self.cx.data.def(self.d).name());
                Ok((format!("loft_nonneg({code}, {site})"), "_nn"))
            }
            _ => Ok((code, "")),
        }
    }

    fn loop_stmt_facts(&mut self, b: &Block, ind: usize) -> Result<(), String> {
        let mut kept: Vec<u16> = self
            .lr
            .recs
            .iter()
            .filter(|(v, s)| **s == b.scope && self.lr_kept(**v))
            .map(|(v, _)| *v)
            .collect();
        kept.sort_unstable();
        // `@FR-R-FnRefBuffer`'s frame clause: a function value's kept record store is parked
        // between calls of this function — taken before the loop, parked after it — so the
        // target fills one store rather than one per call.
        let d = self.d;
        let park = move |v: u16| -> String { format!("loft_park{d}_{v}") };
        let parked: Vec<u16> =
            if crate::env_once!(std::env::var("LOFT_NO_FNREF_PARK").is_ok_and(|v| v != "0"))
                || self.gen_elem.is_some()
            {
                Vec::new()
            } else {
                kept.iter()
                    .copied()
                    .filter(|v| self.lr.in_place.contains(v))
                    .collect()
            };
        for &v in &parked {
            let (var, slot) = (self.var(v), park(v));
            self.decls
                .push(format!("static loft_ref {slot} = {{ 0xFFFF, 0, 0, 0 }};"));
            self.line(ind, &format!("loft_park_take(cx, &{slot}, &{var});"));
        }
        if !parked.is_empty() {
            // @decline-owed: a binding that is an argument or carries an owner or entry
            //   witness; one bound by anything but an unresolved function-value call answering
            //   a record (or null), with a bind outside a loop or under two outermost loops, or
            //   with a mention that is no free and no argument of a scalar-answering call or
            //   getter; a record held apart; a target that takes no hidden record buffer (it is
            //   passed null)
            crate::rewrite_census::fired("R-FnRefBuffer/frame", parked.len());
        }
        self.loop_stmt_inner(b, ind)?;
        // `@FR-R-FnRefBuffer`: the records this loop keeps are freed once, after every copy of it.
        for v in kept {
            let var = self.var(v);
            if parked.contains(&v) {
                let slot = park(v);
                self.line(ind, &format!("loft_park_put(cx, &{slot}, &{var});"));
            } else {
                self.line(ind, &format!("loft_free_var(cx, &{var});"));
            }
        }
        Ok(())
    }

    fn loop_stmt_inner(&mut self, b: &Block, ind: usize) -> Result<(), String> {
        if let Some((tests, pairs)) = self.distinct_version(b) {
            let test = tests
                .iter()
                .map(|&(p, rb)| format!("{}.store_nr != {}.store_nr", self.var(rb), self.var(p)))
                .collect::<Vec<_>>()
                .join(" && ");
            self.flush(ind);
            self.line(ind, &format!("if ({test}) {{"));
            self.assumed = pairs;
            let r = self.loop_copy(b, ind + 1);
            self.assumed.clear();
            r?;
            self.line(ind, "} else {");
            self.loop_copy(b, ind + 1)?;
            self.line(ind, "}");
            crate::rewrite_census::fired("R-Alias/versioned", 1);
            return Ok(());
        }
        self.loop_copy(b, ind)
    }

    /// `@FR-R-Base`'s split clause: a counted loop that reads or writes OTHER held vectors at
    /// its counter runs `[0, m)`, `m` the least of their lengths and the end, with the counter in
    /// range of every one of them (no index test), then — only when it ran to `m`, not out by a
    /// `break` — on through the rest of the range in the loop as it was.  The end variable holds
    /// `m` for the first stretch and its own value again after, so the body may not name it.
    /// Anything the clause does not admit is written once ([`Self::split_plan`]).
    fn split_copies(&mut self, b: &Block, ind: usize) -> Result<(), String> {
        let Some((end, idx, heads, counters)) = self.split_plan(b) else {
            return self.guarded_copies(b, ind);
        };
        let (e, i) = (self.var(end), self.var(idx));
        let c = self.cx.ctype(self.vars.tp(end)).unwrap_or(CType::Int);
        let saved = self.temp(c);
        self.line(ind, &format!("{saved} = {e};"));
        for h in &heads {
            self.line(
                ind,
                &format!("if ((loft_int) {h}.len < {e}) {e} = (loft_int) {h}.len;"),
            );
        }
        let at = self.in_range.len();
        for h in &heads {
            for ctr in &counters {
                self.in_range.push((*ctr, h.clone()));
            }
        }
        let first = self.guarded_copies(b, ind);
        self.in_range.truncate(at);
        first?;
        self.line(ind, &format!("if ({i} >= {e}) {{"));
        self.line(ind + 1, &format!("{e} = {saved};"));
        self.line(ind + 1, &format!("{i} = {i} - 1;"));
        let rest = self.guarded_copies(b, ind + 1);
        self.line(ind, "}");
        self.line(ind, &format!("{e} = {saved};"));
        rest?;
        crate::rewrite_census::fired("R-Base/split", 1);
        Ok(())
    }

    /// What [`Self::split_copies`] needs of loop `b`, or `None` where the split clause does not
    /// hold: an exclusive counted range seeded at 0 whose end variable only the iterator names
    /// and whose counters the body never assigns; a body of at most 1200 IR nodes (the bound
    /// `(R-Peel)` puts on its copies); and at least one OTHER vector read or written at a counter
    /// through a header the loop holds with its base fixed (a vector the loop grows or hands to a
    /// call is re-derived on each access, `loft_vh_fresh`, or after the statement,
    /// `grown_headers`, and its length is not fixed).  Answers the end variable,
    /// the index the iterator steps, the headers and the counters an access may index them by.
    fn split_plan(&self, b: &Block) -> Option<(u16, u16, Vec<String>, Vec<u16>)> {
        if crate::env_once!(std::env::var("LOFT_NO_COUNTER_SPLIT").is_ok_and(|v| v != "0")) {
            return None;
        }
        let rc = crate::loop_shape::range_counters(b, self.cx.data).ok()?;
        if rc.inclusive || rc.next.is_some() {
            return None;
        }
        let Value::Var(end) = rc.hi.unspan() else {
            return None;
        };
        let end = *end;
        if !self
            .peel_seeds
            .iter()
            .any(|(v, k)| *v == rc.index && *k == -1)
        {
            return None;
        }
        let counters = [rc.index, rc.loop_var];
        let mut nodes = 0usize;
        let mut blocked = false;
        for op in &b.operators[1..] {
            op.walk(&mut |n| {
                nodes += 1;
                match n {
                    Value::Set(x, _) if counters.contains(x) || *x == end => blocked = true,
                    Value::Var(x) if *x == end => blocked = true,
                    _ => {}
                }
            });
        }
        if blocked || nodes > 1200 {
            return None;
        }
        let names = ["OpGetVector", "OpGetVectorNullable"];
        let mut heads: Vec<String> = Vec::new();
        for op in &b.operators[1..] {
            op.walk(&mut |n| {
                let Value::Call(d, a) = n else {
                    return;
                };
                if a.len() != 3 || !names.contains(&self.cx.data.def(*d).name()) {
                    return;
                }
                let Value::Var(ix) = a[2].unspan() else {
                    return;
                };
                if !counters.contains(ix) {
                    return;
                }
                let Some(h) = self.held_vector(&a[0]) else {
                    return;
                };
                let ours = self.in_range.iter().any(|(c, hh)| c == ix && *hh == h);
                if !ours && !heads.contains(&h) && self.length_fixed(b, &h) {
                    heads.push(h);
                }
            });
        }
        if heads.is_empty() {
            return None;
        }
        Some((end, rc.index, heads, counters.to_vec()))
    }

    /// `@FR-R-GuardedChain`: loop `b` as its chain guard writes it — an innermost loop twice
    /// (the plain copy under the guard, the checked loop as the `else`), a loop written once
    /// for its calls alone twice too when every call is a versioned site (the version clause),
    /// any other guarded loop once with each admitted operator branching on the guard.
    fn guarded_copies(&mut self, b: &Block, ind_loop: usize) -> Result<(), String> {
        match self.chain_guard(b, ind_loop)? {
            Some((guard, admitted, true)) => {
                // An innermost loop: the guarded copy plain, the checked loop as the `else`.
                self.line(ind_loop, &format!("if ({guard}) {{"));
                self.plain_chains.push((admitted, None));
                let r = self.loop_core(b, ind_loop + 1);
                self.plain_chains.pop();
                r?;
                self.line(ind_loop, "} else {");
                self.loop_core(b, ind_loop + 1)?;
                self.line(ind_loop, "}");
            }
            Some((guard, admitted, false)) if let Some(flags) = self.version_unswitch(b) => {
                // Written once only for its calls, each a versioned site: the plain copy under
                // the guard and every flag, calling the fast twins; the written loop otherwise.
                let all = std::iter::once(guard.clone())
                    .chain(flags.iter().cloned())
                    .collect::<Vec<_>>()
                    .join(" && ");
                self.line(ind_loop, &format!("if ({all}) {{"));
                self.plain_chains.push((admitted.clone(), None));
                let held = self.versions_hold.len();
                self.versions_hold.extend(flags);
                let r = self.loop_core(b, ind_loop + 1);
                self.versions_hold.truncate(held);
                self.plain_chains.pop();
                r?;
                self.line(ind_loop, "} else {");
                self.plain_chains.push((admitted, Some(guard)));
                let r = self.loop_core(b, ind_loop + 1);
                self.plain_chains.pop();
                r?;
                self.line(ind_loop, "}");
                crate::rewrite_census::fired("R-GuardedChain/versions", 1);
            }
            Some((guard, admitted, false)) => {
                // Loops inside: written once, each admitted operator branching on the guard.
                self.plain_chains.push((admitted, Some(guard)));
                let r = self.loop_core(b, ind_loop);
                self.plain_chains.pop();
                r?;
            }
            None => self.loop_core(b, ind_loop)?,
        }
        Ok(())
    }

    fn loop_copy(&mut self, b: &Block, ind: usize) -> Result<(), String> {
        let held_file = self.open_file_hold(b, ind)?;
        let mut calls = std::collections::BTreeSet::new();
        for op in &b.operators {
            op.walk(&mut |n| {
                if let Value::Call(c, _) = n {
                    calls.insert(*c);
                }
            });
        }
        self.loop_calls.push(calls);
        let selects = self.select_vars(b);
        self.straight_loops.push(selects);
        self.hold_invariants(b, ind)?;
        let mints = self.hold_vectors(b, ind)?;
        self.hold_versions(b, ind)?;
        let in_range_at = (self.in_range.len(), self.in_range_lens.len());
        let grid_at = self.grid_facts.len();
        self.counters_in_range(b);
        self.grid_counter_facts(b);
        let window = self.open_window(b, ind)?;
        if !window {
            self.hash_reserve(b, ind)?;
        }
        self.hold_pushes(b, mints, ind)?;
        let ap_windows = self.open_loop_windows(b, ind);
        let text_windows = self.open_text_windows(b, ind);
        // `@FR-R-Fill`: the fill is tried before a guard that writes a second copy of the loop,
        // so both copies are its fallback.
        let fill = self.fill_head(b, ind)?;
        let ind_loop = if fill.is_some() { ind + 1 } else { ind };
        if let Some(flag) = &fill {
            self.line(ind, &format!("if (!{flag}) {{"));
        }
        self.split_copies(b, ind_loop)?;
        if fill.is_some() {
            self.fill_tail(b, ind)?;
        }
        for _ in 0..ap_windows {
            let (_, w) = self
                .ap_loop_windows
                .pop()
                .expect("the window this loop opened");
            self.line(ind, &format!("loft_win_sync(cx, {w});"));
        }
        for _ in 0..text_windows {
            let (_, place, w) = self
                .text_windows
                .pop()
                .expect("the window this loop opened");
            self.line(ind, &format!("loft_tw_sync(cx, &{w}, &{place});"));
        }
        self.in_range.truncate(in_range_at.0);
        self.in_range_lens.truncate(in_range_at.1);
        self.grid_facts.truncate(grid_at);
        self.headers.pop();
        self.loop_calls.pop();
        self.straight_loops.pop();
        self.push_heads.pop();
        self.scalars.pop();
        self.invariants.pop();
        self.versions.pop();
        if window {
            // The loop's one exit: the counted push loop has no break, return or
            // continue of its own (`hoist::push_loop`).
            let (path, w, _, _) = self.windows.pop().expect("the window this loop opened");
            match self.window_parents.remove(&w) {
                Some(parent) => self.line(ind, &format!("{parent} = {w};")),
                None => self.line(ind, &format!("loft_win_sync(cx, {w});")),
            }
            // `@FR-R-Refresh`: an enclosing loop's push header on the same path did not see the
            // window's reservation or its pushes — the record may have moved and the length
            // grew — so it is derived again here, where the window gave the path back.
            if let Some((h, size)) = self.push_head(&path) {
                self.line(ind, &format!("{h} = loft_ph_of(cx, {h}.v, {size});"));
            }
        }
        if held_file {
            // The loop's own end; its other exits gave the cursor back where they leave.
            let (_, c, _) = self.file_holds.pop().expect("the cursor this loop holds");
            self.line(ind, &format!("loft_fcur_release(cx, &{c}, {c}p);"));
        }
        Ok(())
    }

    /// `@FR-R-AppendTwin`'s loop clause — open ONE window, before loop `b`, for each buffer the
    /// loop touches only through its append sites (`X += f(…)` written as `f__ap(…, X, &w)`),
    /// and answer how many it opened; the caller syncs them after the loop's end.  The window
    /// stands for the buffer between the calls, so the loop may name the buffer, or a view of
    /// it, nowhere else, and may leave only by its own end: a `return`, or a `break` or
    /// `continue` past `b`, would skip the sync.  A twin handed its caller's window keeps that.
    fn open_loop_windows(&mut self, b: &Block, ind: usize) -> usize {
        if !crate::keys::append_twin_enabled()
            || self.gen_elem.is_some()
            || self.tr.is_some()
            || crate::env_once!(std::env::var("LOFT_NO_APPEND_LOOP_WINDOW").is_ok_and(|v| v != "0"))
        {
            return 0;
        }
        let data = self.cx.data;
        let vars = data.body(self.d).variables();
        let mut memo = std::mem::take(&mut self.ap_memo);
        let mut sites: Vec<(u16, u32)> = Vec::new();
        let mut leaves = false;
        let mut stmts: Vec<&Value> = Vec::new();
        for op in &b.operators {
            loop_statements(op, 0, &mut stmts, &mut leaves);
        }
        let mut site_nodes: std::collections::HashSet<*const Value> =
            std::collections::HashSet::new();
        for st in &stmts {
            if let Some(site) = crate::opt::append_twin::call_site(st, data, self.d, &mut memo)
                && let Value::Var(x) = site.dest.unspan()
                && let Some(size) = self.cx.ap_window(site.callee)
                && !(self.apw.is_some() && self.ap_views.contains(x))
            {
                sites.push((*x, size));
                site_nodes.insert(std::ptr::from_ref(*st));
            }
        }
        self.ap_memo = memo;
        if leaves || sites.is_empty() {
            return 0;
        }
        let mut opened = 0;
        let mut seen: Vec<u16> = Vec::new();
        for (x, size) in sites.clone() {
            // A buffer an enclosing loop already holds a window for keeps that one: a second,
            // opened over the record the first has not synced, would read a stale length.
            if seen.contains(&x) || self.ap_loop_windows.iter().any(|(v, _)| *v == x) {
                continue;
            }
            seen.push(x);
            if sites.iter().any(|(y, z)| *y == x && *z != size) {
                continue;
            }
            let reach = crate::opt::body_writes::views(vars, x);
            let mut elsewhere = false;
            for op in &b.operators {
                mentions_outside(op, &reach, &site_nodes, &mut elsewhere);
            }
            if elsewhere {
                continue;
            }
            let w = format!("loft_aw{}", self.decls.len());
            self.decls.push(format!("loft_win {w};"));
            let xv = self.var(x);
            self.line(ind, &format!("{w} = loft_win_of(cx, {xv}, {size});"));
            self.ap_loop_windows.push((x, w));
            crate::rewrite_census::fired("R-AppendTwin/loop-window", 1);
            opened += 1;
        }
        opened
    }

    /// `@FR-R-PushFill`'s text clause — open ONE push window, before loop `b`, for each text the
    /// loop names only as the destination of character pushes (`t += "{c}"`, `OpAppendCharacter`)
    /// whose characters do not read it, and answer how many it opened; the caller syncs them
    /// after the loop's end.  The window stands for the text's length between the pushes, so the
    /// loop may name the text, or a view of it, nowhere else, and may leave only by its own end:
    /// a `return`, or a `break` or `continue` past `b`, would skip the sync.  A text an enclosing
    /// loop holds a window for keeps that one.  `LOFT_NO_TEXT_WINDOW=1`.
    fn open_text_windows(&mut self, b: &Block, ind: usize) -> usize {
        if self.gen_elem.is_some()
            || self.tr.is_some()
            || crate::env_once!(std::env::var("LOFT_NO_TEXT_WINDOW").is_ok_and(|v| v != "0"))
        {
            return 0;
        }
        let data = self.cx.data;
        let vars = data.body(self.d).variables();
        let mut leaves = false;
        let mut stmts: Vec<&Value> = Vec::new();
        for op in &b.operators {
            loop_statements(op, 0, &mut stmts, &mut leaves);
        }
        if leaves {
            return 0;
        }
        let mut sites: Vec<(u16, &Value)> = Vec::new();
        let mut site_nodes: std::collections::HashSet<*const Value> =
            std::collections::HashSet::new();
        for st in &stmts {
            if let Value::Call(d, args) = st.unspan()
                && matches!(
                    data.def(*d).name(),
                    "OpAppendCharacter" | "OpAppendStackCharacter"
                )
                && let [dest, c] = args.as_slice()
                && let Value::Var(x) = dest.unspan()
            {
                sites.push((*x, c));
                site_nodes.insert(std::ptr::from_ref(*st));
                site_nodes.insert(std::ptr::from_ref(st.unspan()));
            }
        }
        let mut opened = 0;
        let mut seen: Vec<u16> = Vec::new();
        for (x, _) in sites.clone() {
            if seen.contains(&x)
                || self.text_windows.iter().any(|(v, _, _)| *v == x)
                || self.ap_loop_windows.iter().any(|(v, _)| *v == x)
            {
                continue;
            }
            seen.push(x);
            let reach = crate::opt::body_writes::views(vars, x);
            let mut elsewhere = false;
            for op in &b.operators {
                mentions_outside(op, &reach, &site_nodes, &mut elsewhere);
            }
            for (y, c) in &sites {
                if *y == x {
                    mentions_outside(c, &reach, &std::collections::HashSet::new(), &mut elsewhere);
                }
            }
            if elsewhere {
                continue;
            }
            let Ok(place) = self.text_dest(&Value::Var(x)) else {
                continue;
            };
            let w = format!("loft_tw{}", self.decls.len());
            self.decls.push(format!("loft_tw {w};"));
            self.line(ind, &format!("{w} = loft_tw_of(cx, &{place});"));
            self.text_windows.push((x, place, w));
            crate::rewrite_census::fired("R-PushFill/text", 1);
            opened += 1;
        }
        opened
    }

    /// `@FR-R-Fill` — loop `b` is ONE fill (`hoist::fill_loop`, native's analysis) over a
    /// vector a header is held for here: write the fill as one range test and one store run
    /// over the header (`loft_vh_fill_*`), and answer the flag that is true when it took the
    /// range.  The caller runs the loop under `if (!flag)` and [`Self::fill_tail`] leaves the
    /// counters where the loop would.  The start is the `next` counter's value (§ V-ab) or
    /// `#index + 1` (P3b, seeded one below a literal start); the guarded clause fills
    /// `lo..min(end, N - base)` from `FILL_MIN_SPAN` elements.  Switches `LOFT_NO_FILL_HOIST`,
    /// `LOFT_NO_GUARDED_FILL` (native's).
    fn fill_head(&mut self, b: &Block, ind: usize) -> Result<Option<String>, String> {
        if self.cx.switches.fill_hoist_disabled {
            return Ok(None);
        }
        let Some(f) = crate::opt::hoist::fill_loop(b, self.cx.data) else {
            return Ok(None);
        };
        if f.bound.is_some() && self.cx.switches.guarded_fill_disabled {
            return Ok(None);
        }
        let Some(hdr) = self.held_path(&f.path) else {
            return Ok(None);
        };
        let lo = if let Some(nx) = f.next_var {
            self.var(nx)
        } else {
            let step = self.counter_step(Value::Var(f.index_var));
            as_int(self.expr(&step, ind)?)?
        };
        let base = match f.base {
            Some(v) => as_int(self.expr(v, ind)?)?,
            None => "(int64_t) 0".to_string(),
        };
        let hi = as_int(self.expr(f.hi, ind)?)?;
        let val = self.expr(f.val, ind)?;
        let (func, val) = match f.rust_type {
            "i64" => ("loft_vh_fill_i64", as_int(val)?),
            "f64" => ("loft_vh_fill_f64", as_float(val)?),
            "f32" => ("loft_vh_fill_f32", as_single(val)?),
            "u32" => ("loft_vh_fill_u32", as_int(val)?),
            _ => return Ok(None),
        };
        let bound = match f.bound {
            Some(n) => Some(as_int(self.expr(n, ind)?)?),
            None => None,
        };
        self.flush(ind);
        crate::rewrite_census::fired("R-Fill", 1);
        let s = b.scope;
        let incl = i32::from(f.inclusive);
        if let Some(n) = bound {
            crate::rewrite_census::fired("R-Fill/guarded", 1);
            self.line(
                ind,
                &format!(
                    "int64_t flhi_{s} = loft_fill_guard_end(cx, {hi}, {incl}, {n}, {base}); int64_t fllo_{s} = {lo};"
                ),
            );
            self.line(
                ind,
                &format!(
                    "int fill_{s} = loft_fill_span(cx, flhi_{s}, fllo_{s}) >= {} && {func}(cx, {hdr}, {base}, fllo_{s}, flhi_{s}, 0, {val}); /* @FR-R-Fill guarded */",
                    crate::opt::hoist::FILL_MIN_SPAN
                ),
            );
        } else {
            self.line(
                ind,
                &format!("int fill_{s} = {func}(cx, {hdr}, {base}, {lo}, {hi}, {incl}, {val}); /* @FR-R-Fill */"),
            );
        }
        Ok(Some(format!("fill_{s}")))
    }

    /// The `else` arm of [`Self::fill_head`]'s test: the counters as the whole range leaves
    /// them — `#index` at the last index yielded (P3b's single counter one past it), the `next`
    /// counter one past.  An inclusive range's step past `hi` is the loop's own step (the null
    /// sentinel at the top, `@FR-I-RangeIncl`); an exclusive `hi - 1` cannot underflow here,
    /// because the fill took the range and so proved `lo <= hi - 1`.
    fn fill_tail(&mut self, b: &Block, ind: usize) -> Result<(), String> {
        let f = crate::opt::hoist::fill_loop(b, self.cx.data).ok_or("the fill's own loop")?;
        let hi = as_int(self.expr(f.hi, ind + 1)?)?;
        let last = if f.inclusive {
            format!("({hi})")
        } else {
            format!("(({hi}) - 1)")
        };
        self.line(ind, "} else {");
        self.flush(ind + 1);
        // `#index` takes the last index; the counter that steps (`next`, or `#index` itself in
        // the single-counter form) takes the step past it.
        let idx = self.var(f.index_var);
        self.line(ind + 1, &format!("{idx} = {last};"));
        let past = self.counter_step(Value::Var(f.index_var));
        let past = as_int(self.expr(&past, ind + 1)?)?;
        self.flush(ind + 1);
        let stepped = f.next_var.map_or(idx, |nx| self.var(nx));
        self.line(ind + 1, &format!("{stepped} = {past};"));
        self.line(ind, "}");
        Ok(())
    }

    /// The counted loop's step `e + 1`, as the loop spells it: the IR's own `OpAddInt`, so the
    /// checked lane writes `loft_add` and the probe lane its wrapping add — one spelling.
    fn counter_step(&self, e: Value) -> Value {
        Value::Call(self.cx.data.def_nr("OpAddInt"), vec![e, Value::Int(1)])
    }

    /// The loop itself: its labels, its `for (;;)` (or a character walk's) and its body.
    fn loop_core(&mut self, b: &Block, ind: usize) -> Result<(), String> {
        self.labels += 1;
        let l = self.labels;
        self.loops.push(l);
        if let Some(walk) = self.char_walks.get(&b.scope).cloned() {
            self.char_walk_loop(b, &walk, ind)?;
            self.line(ind, &format!("cont_{l}:;"));
            self.line(ind, "}");
            self.line(ind, &format!("brk_{l}:;"));
        } else if let Some(plan) = self.peel_plan(b) {
            self.loops.pop();
            return self.peel_loop(b, &plan, ind);
        } else {
            let sums = self.open_sticky_sums(b, ind);
            self.line(ind, "for (;;) {");
            // `@PLN206 P7` — the loop's head, where a hosted unit's routine can hand itself over
            // to the debugging interpreter (`expand_safepoints`).  Not where a round leaves
            // state of its own in flight: a write window, a held file cursor, a sticky sum.
            // A sticky sum is offered as its checked value, its flag read (`flag ? null : sum`).
            if self.cx.open
                && !crate::keys::no_handover()
                && self.windows.is_empty()
                && self.ap_loop_windows.is_empty()
                && self.text_windows.is_empty()
                && self.file_holds.is_empty()
                && !self.in_range_copy
            {
                let flags: Vec<String> = self
                    .sticky
                    .iter()
                    .chain(sums.iter())
                    .map(|(v, f)| format!("{v}={f}"))
                    .collect();
                self.line(
                    ind + 1,
                    &format!("/*LOFT_SAFEPOINT:{}:{}*/", b.scope, flags.join(",")),
                );
            }
            self.block_stmt(b, ind + 1)?;
            self.line(ind, &format!("cont_{l}:;"));
            self.line(ind, "}");
            self.line(ind, &format!("brk_{l}:;"));
            self.close_sticky_sums(&sums, ind);
        }
        self.loops.pop();
        Ok(())
    }

    /// `@FR-R-CharWalk` — a `for c in t` walk: its null test once before the loop where the loop
    /// never writes `t`, and its step's ASCII arm — a byte below 0x80 at `next` is the character,
    /// one byte wide — ahead of the step as the lowering writes it, which every other byte takes.
    /// Opens the loop's `for (;;) {`; the caller closes it.
    fn char_walk_loop(
        &mut self,
        b: &Block,
        walk: &crate::opt::char_walk::CharWalk,
        ind: usize,
    ) -> Result<(), String> {
        if walk.hoist_null
            && let Some(test) = b.operators.get(walk.null_test)
        {
            self.stmt(test, ind)?;
        }
        self.line(ind, "for (;;) {");
        for (i, op) in b.operators.iter().enumerate() {
            if walk.hoist_null && i == walk.null_test {
                continue;
            }
            if i == 0 {
                let src = self.expr(&Value::Var(walk.src), ind + 1)?;
                let src = as_view(src)?;
                let (next, index, c) = (
                    self.var(walk.next),
                    self.var(walk.index),
                    self.var(walk.loop_var),
                );
                self.line(
                    ind + 1,
                    &format!(
                        "if (LOFT_LIKELY((uint64_t) {next} < ({src}).len && (unsigned) (unsigned char) ({src}).p[{next}] - 1u < 0x7Fu)) {{"
                    ),
                );
                self.line(ind + 2, &format!("{index} = {next};"));
                self.line(
                    ind + 2,
                    &format!("{c} = (uint32_t) (unsigned char) ({src}).p[{next}];"),
                );
                self.line(ind + 2, &format!("{next} = {next} + 1;"));
                self.line(ind + 1, "} else {");
                self.stmt(op, ind + 2)?;
                self.line(ind + 1, "}");
                continue;
            }
            self.stmt(op, ind + 1)?;
        }
        Ok(())
    }

    #[expect(clippy::too_many_lines)]
    fn stmt_kind(&mut self, v: &Value, ind: usize) -> Result<(), String> {
        self.note_site(v, ind);
        match v {
            // A value block's result where nothing takes it: a leaf has no effect.
            Value::Null
            | Value::Line(_)
            | Value::Var(_)
            | Value::TupleGet(..)
            | Value::Int(_)
            | Value::Long(_)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Single(_)
            | Value::Enum(..)
            | Value::Text(_) => Ok(()),
            Value::Span(b) => self.in_span(&b.0, |s| s.stmt(&b.1, ind)),
            // `@FR-R-ValueRecord` — a materialised view return, or a build that returns what
            // it builds, standing as a statement returns its struct.
            Value::Block(b) if self.vr_stmt_leaf(b) => self.vr_stmt(v, b, ind),
            Value::Block(b) => self.block_stmt(b, ind),
            Value::Insert(ops) => ops.iter().try_for_each(|o| self.stmt(o, ind)),
            Value::Set(var, x) => {
                // `@FR-R-Cold`'s loft clause: an outlined arm's own variable is initialised there.
                if self.undeclared.contains(var) {
                    return Ok(());
                }
                // `@FR-R-Transient`: a lifted text argument served by the transient text it
                // copies is not bound at all.
                if self.tr.is_some() && self.tr_text_lift(*var).is_some() {
                    self.bound[*var as usize] = true;
                    // A work-buffer result: the call fills the buffer, through its `__wr` twin.
                    if let Value::Call(_, cargs) = x.unspan()
                        && !self.tr_lift_is_copy(*var)
                    {
                        self.wr_call = Some(cargs.as_ptr() as usize);
                        let e = self.expr(x, ind)?;
                        if self.wr_call.take().is_some() {
                            return Err("a work-buffer call written without its twin".into());
                        }
                        self.line(ind, &format!("{};", e.code));
                        self.flush(ind);
                    }
                    return Ok(());
                }
                if self.tr.is_some()
                    && let Some(r) = self.tr_set(*var, x, ind)
                {
                    self.bound[*var as usize] = true;
                    return r;
                }
                if self.apr_set(*var, x, ind)?
                    || self.apv_stmt(v, ind)
                    || self.av_set(*var, x, ind)?
                {
                    return Ok(());
                }
                self.set_stmt(*var, x, ind)?;
                self.give_members(*var, None, ind);
                Ok(())
            }
            Value::TuplePut(var, i, x) => {
                let CType::Tuple(id) = self.shapes[*var as usize] else {
                    return Err("a tuple write into a non-tuple".into());
                };
                let shapes = self.cx.tuple_shapes(id);
                let c = *shapes
                    .get(*i as usize)
                    .ok_or("a tuple index out of range")?;
                let target = format!("{}.f{i}", self.var(*var));
                self.assign(x, &target, c, ind)?;
                self.give_members(*var, Some(*i), ind);
                self.flush(ind);
                Ok(())
            }
            Value::If(..) if self.apv_stmt(v, ind) => Ok(()),
            Value::If(c, t, e) if self.vf.is_some() && self.version_decided(c).is_some() => {
                let arm = if self.version_decided(c) == Some(true) {
                    t
                } else {
                    e
                };
                self.stmt(arm, ind)?;
                self.flush(ind);
                Ok(())
            }
            // `@FR-R-Cold`'s loft clause: a variable only an outlined arm uses is the arm's own —
            // its frees here go with it.
            Value::Call(..)
                if cold::text_free(v, self.cx.data)
                    .is_some_and(|w| self.undeclared.contains(&w)) =>
            {
                Ok(())
            }
            Value::If(cond, then_arm, else_arm)
                if self
                    .cold_arms
                    .contains_key(&(&raw const **then_arm as usize)) =>
            {
                self.cold_if(cond, then_arm, else_arm, ind)
            }
            Value::If(cond, then_arm, else_arm) => {
                let null_test = self.null_test(cond);
                // The test first; each arm inside its braces (`@FR-E-And`, `@FR-E-Or`, as in
                // `assign_if`).
                let test = self.expr(cond, ind)?;
                let test = as_cond(test)?;
                self.line(ind, &format!("if ({}) {{", bare(&test)));
                let facts = self.grid_facts.len();
                self.grid_test_facts(cond, then_arm);
                let written = self.stmt(then_arm, ind + 1);
                self.grid_facts.truncate(facts);
                written?;
                if !matches!(else_arm.unspan(), Value::Null) {
                    self.line(ind, "} else {");
                    if null_test && !self.int_literal_fallback(cond, else_arm) {
                        self.line(ind + 1, "LOFT_COLD_PATH();");
                    }
                    self.stmt(else_arm, ind + 1)?;
                }
                self.line(ind, "}");
                self.flush(ind);
                Ok(())
            }
            Value::Loop(b) => self.loop_stmt(b, ind),
            Value::Break(n) => {
                let l = self.label(*n)?;
                self.flush(ind);
                // The holds of the loops it leaves; the target's own goes back after its end.
                self.release_holds(self.loops.len() - *n as usize, ind);
                self.line(ind, &format!("goto brk_{l};"));
                Ok(())
            }
            Value::Continue(n) => {
                let l = self.label(*n)?;
                self.flush(ind);
                // The holds of the loops it leaves; the target's own stays held.
                self.release_holds(self.loops.len() - *n as usize, ind);
                self.line(ind, &format!("goto cont_{l};"));
                Ok(())
            }
            // A generator's `return` ends it: what it returns is done for its effect.
            Value::Return(x) if self.av_any() && self.av_return(x, ind)? => Ok(()),
            Value::Return(x) if self.gen_elem.is_some() => {
                self.stmt(x, ind)?;
                self.line(ind, "goto loft_gen_end;");
                Ok(())
            }
            Value::Return(x)
                if self
                    .ds
                    .as_ref()
                    .is_some_and(|ds| matches!(x.unspan(), Value::Var(b) if *b == ds.rb)) =>
            {
                self.dest_return(ind);
                Ok(())
            }
            Value::Return(x) => self.ret_value(Some(x), ind),
            Value::Yield(x) => self.gen_yield(x, ind),
            // `parallel { … }`: each arm a function of its own, all on threads at once
            // (`@FR-C-Arms`).
            Value::Parallel(arms) => self.parallel_block(arms, ind),
            // A dropped branch or block runs as a statement: each arm for its effect, a value
            // arm's value discarded (`@FR-F-Drop`) — where an arm assigns, it has no value to read.
            Value::Drop(x)
                if matches!(
                    x.unspan(),
                    Value::If(..) | Value::Block(_) | Value::Insert(_)
                ) =>
            {
                self.stmt(x, ind)
            }
            // A dropped `null` has nothing to run and no type to ask for (`@FR-F-Drop`).
            Value::Drop(x) if matches!(x.unspan(), Value::Null) => Ok(()),
            Value::Drop(_) | Value::Call(..) | Value::CallRef(..) => {
                let x = if let Value::Drop(x) = v { &**x } else { v };
                let e = self.expr(x, ind)?;
                if e.kind == K::Void {
                    self.line(ind, &format!("{};", e.code));
                } else {
                    self.line(ind, &format!("(void) {};", e.code));
                }
                self.flush(ind);
                Ok(())
            }
            // A tuple in statement position is a dropped value — the result of a dropped
            // block or inlined call (`drop {#Inline … (a, b) }`) — so each member runs for its
            // effect, in order, and its value is discarded (`@FR-F-Drop`).
            Value::Tuple(vals) => vals
                .iter()
                .try_for_each(|m| self.stmt(&Value::Drop(Box::new(m.clone())), ind)),
            other => Err(unsupported(other)),
        }
    }

    /// `v = src` binding one record variable to another of a type that copies
    /// (`@FR-B-Copy`, @C86): the source and the store type — the bytecode writer's
    /// `gen_set_first_ref_var_copy` test, `record_copy_source` and `copies_as`.
    fn whole_value_bind(&self, v: u16, x: &Value) -> Option<(u16, u16)> {
        let Value::Var(src) = x.unspan() else {
            return None;
        };
        let data = self.cx.data;
        let d = self.vars.tp(v).base().heap_def_nr()?;
        let sd = self.vars.record_copy_source(data, v, *src)?;
        data.copies_as(d, sd)
            .then(|| (*src, data.def(d).known_type()))
    }

    /// `v = f(…)` binding a record variable to a loft function's result that the bind must
    /// copy rather than adopt — the bytecode writer's first-bind test: a callee that hands
    /// over a fresh store, an elided view and a minted store are adopted; anything else is
    /// copied, its source freed when `call_return_frees_source` says the copy owns it.  The
    /// record's store type and that flag; `None` to adopt.
    /// A rebind whose result is fresh on one arm and borrowed on the other (`Own::Join`) that
    /// `join_stmt` does not bind — the call reads the variable, or the variable does not own
    /// what it displaces — is this copy, as the bytecode writer's #360 path copies it.
    fn call_copy(&self, v: u16, x: &Value, first: bool) -> Option<(u16, bool)> {
        use crate::data::Type;
        use crate::use_analysis as ua;
        let data = self.cx.data;
        let shape = ua::first_bind_shape(self.vars.tp(v)).clone();
        // A `τ?` that `first_bind_shape` leaves wrapped (`LOFT_NO_NULLABLE_RETBUF`) is not
        // bound here, as in the bytecode writer.
        if matches!(shape, Type::Optional(_)) {
            return None;
        }
        let (Type::Reference(d, _) | Type::Enum(d, true, _)) = shape.base().clone() else {
            return None;
        };
        if let Value::CallRef(fv, _) = x.unspan()
            && self
                .vars
                .tp(*fv)
                .function_consts()
                .is_some_and(crate::data::ConstParams::ret_ref)
        {
            // @FR-O-Proxy asks copy — a view (`!depend().is_empty()`) or synthetic `skip_free`
            // slot carrier (`_pslot_N`, `@FR-B-RefType-Return`) binds the place directly.
            if (first && !self.vars.tp(v).depend().is_empty()) || self.vars.is_skip_free(v) {
                return None;
            }
            return Some((data.def(d).known_type(), false));
        }
        let f = ua::callee_of(data, self.d, x)?;
        if !data.loft_defined(f) {
            return None;
        }
        if data.def(f).returned_ref {
            // @FR-B-RefType-Return — a first bind keeping its deps (or synthetic `skip_free`
            // `_pslot_N` slot carrier) views/stores the 12B `DbRef` directly; stripped deps
            // (materialised view or temporary arg) copy into `v`'s own store — through
            // `element_copy` when `first_arm` classifies the call as a container projection
            // (`F4`), and `call_copy` otherwise.
            // @FR-O-Proxy asks copy — chooses direct place view vs copy into `v`'s store.
            if self.vars.is_skip_free(v)
                || (first
                    && (!self.vars.tp(v).depend().is_empty()
                        || matches!(
                            crate::bind_lowering::first_arm(data, self.d, self.vars, v, x),
                            crate::bind_lowering::FirstArm::ElementCopy { .. }
                        )))
            {
                return None;
            }
            return Some((data.def(d).known_type(), false));
        }
        if data.def(f).return_adopts_fresh_store()
            || self.vars.is_view_elided(v)
            || ua::adopts_minted_at_bind(data, self.d, self.vars, v, x)
        {
            return None;
        }
        Some((
            data.def(d).known_type(),
            ua::call_return_frees_source(data, self.d, x),
        ))
    }

    /// `v = f(…)` where the callee's result is fresh on one arm and a view of `base` on the
    /// other (`Own::Join`): the record type and `base`, the witness `OpBindOrCopy` tests.
    fn join_bind(&self, v: u16, x: &Value, first: bool) -> Option<(u16, u16)> {
        use crate::data::Type;
        use crate::use_analysis as ua;
        let data = self.cx.data;
        let shape = ua::first_bind_shape(self.vars.tp(v)).clone();
        // A `τ?` that `first_bind_shape` leaves wrapped (`LOFT_NO_NULLABLE_RETBUF`) is not
        // bound here, as in the bytecode writer.
        if matches!(shape, Type::Optional(_)) {
            return None;
        }
        let (Type::Reference(d, _) | Type::Enum(d, true, _)) = shape.base().clone() else {
            return None;
        };
        if !crate::keys::join_own_enabled() || self.vars.is_view_elided(v) {
            return None;
        }
        // `@FR-B-Copy` — a choice that hands another heap variable over whole on one arm
        // joins on that variable, as `bind_lowering::re_bind` decides for the bytecode writer.
        // A FIRST bind joins only into a local that owns what it binds
        // (`bind_lowering::first_bind_choice_join`, the bytecode writer's question): a copy into
        // a view the exits never free leaked one record per run (`call_args`' `last_t = if n > 0
        // { def.attributes[-1].typedef[0] ?? TyVoid } else { TyVoid }`, which keeps `def`'s
        // borrow).  `LOFT_C_FIRST_CHOICE_JOIN_ANY=1` joins any first bind as before.
        let Some(f) = ua::callee_of(data, self.d, x) else {
            let base = if first
                && !crate::env_once!(std::env::var_os("LOFT_C_FIRST_CHOICE_JOIN_ANY").is_some())
            {
                crate::bind_lowering::first_bind_choice_join(data, self.d, self.vars, v, x)
            } else if first {
                crate::bind_lowering::choice_var_arm(data, self.d, self.vars, x, v)
            } else if !matches!(x.unspan(), Value::Var(_)) {
                crate::bind_lowering::join_base_c(data, self.d, self.vars, x, v)
                    .filter(|&b| b != u16::MAX && b != v)
            } else {
                None
            };
            return base.map(|base| (data.def(d).known_type(), base));
        };
        if !data.loft_defined(f) || data.def(f).returned_ref {
            return None;
        }
        match ua::ownership_of(data, self.d, x) {
            ua::Own::Join { base } if base != u16::MAX => Some((data.def(d).known_type(), base)),
            _ => None,
        }
    }

    /// `v = c[i]` binding a record variable to an element of a container it takes a copy of: the
    /// store type.  Whether the bind copies is `bind_lowering`'s decision (`F4`, `R2d`), which the
    /// bytecode writer reads too (`@FR-O-NoDiverge`), and no test is added here.
    fn element_copy(&self, v: u16, x: &Value, first: bool) -> Option<u16> {
        use crate::bind_lowering::{FirstArm, ReArm, first_arm, re_bind};
        let data = self.cx.data;
        let d_nr = if first {
            match first_arm(data, self.d, self.vars, v, x) {
                FirstArm::ElementCopy { d_nr } => d_nr,
                _ => return None,
            }
        } else {
            // The other `R2d`, a value that reads `v` and answers a view, is computed before
            // anything is displaced: `reading_view_copy`.
            match re_bind(data, self.d, self.vars, v, x).arm {
                ReArm::ElementCopy { d_nr }
                    if crate::use_analysis::is_copyable_projection(data, x) =>
                {
                    d_nr
                }
                _ => return None,
            }
        };
        Some(data.def(d_nr).known_type())
    }

    /// `var = x` where `var` owns what it displaces and `x` reads it and answers a view
    /// (`bind_lowering::answers_a_view_to_copy`, the bytecode writer's `R2d` arm): the store type.
    fn reading_view_copy(&self, var: u16, x: &Value) -> Option<u16> {
        let d = self.vars.tp(var).base().heap_def_nr()?;
        (x.reads_var(var)
            && self.vars.owns_displaced_store(var, x, self.cx.data)
            && crate::bind_lowering::answers_a_view_to_copy(self.cx.data, self.d, self.vars, x))
        .then(|| self.cx.data.def(d).known_type())
    }

    /// Register record type `tp` for the deep copy, or refuse a kind it does not walk yet.
    fn copyable(&self, tp: u16) -> Result<u16, String> {
        self.cx.copy_type(tp)?;
        Ok(tp)
    }

    /// `v = f(…)` whose result is fresh on one arm and borrowed on the other (`Own::Join`):
    /// a first bind, or a rebind of a variable that owns what it displaces.  False when the
    /// bind is not one.
    fn join_stmt(
        &mut self,
        var: u16,
        x: &Value,
        first: bool,
        name: &str,
        ind: usize,
    ) -> Result<bool, String> {
        let join = self.join_bind(var, x, first);
        // A rebind releases the store it displaces when the variable owns it, as the bytecode
        // writer's owned reassignment does — never the base's, nor a store the call was handed.
        let rebind_owned = !first
            && join.is_some()
            && self.vars.owns_displaced_store(var, x, self.cx.data)
            && !x.reads_var(var);
        // A rebind `bind_lowering::re_bind` joins (R1) is joined here too — a KEPT local (one a
        // construction buffer's store was adopted into, `buffer_kept`) as well as an owning one;
        // only an owning rebind frees what it displaces.  Declined, such a rebind fell to
        // `call_copy`, a copy where the interpreter adopts a fresh answer.
        // `LOFT_C_OWN_JOIN=1` joins owning rebinds only.
        let rb = (!first && join.is_some())
            .then(|| crate::bind_lowering::re_bind(self.cx.data, self.d, self.vars, var, x));
        let rebind_joins = rebind_owned
            || (!crate::keys::c_own_join()
                && rb.is_some_and(|rb| matches!(rb.arm, crate::bind_lowering::ReArm::Join { .. })));
        // `@FR-O-Move` — a rebind whose value reads the variable (`__ref_N = f(x, __ref_N)`, a
        // join arm's owning call handed its own buffer) frees what it displaces AFTER the bind
        // and only where the new value names another store: `bind_lowering`'s stashed free
        // (`DisplacedFree::Stash`), which the bytecode writer's `free_stashed` emits.  Without it
        // the store the previous pass left in the variable was dropped whenever this pass's
        // answer was a copy or a store the callee made — one record per pass of a loop (the
        // self-hosted `without_terminal_copies`; C only).  `LOFT_C_NO_STASHED_JOIN_FREE=1`
        // drops it again.
        let stashed_free = !rebind_owned
            && rebind_joins
            && rb.is_some_and(|rb| rb.free == crate::bind_lowering::DisplacedFree::Stash)
            && !crate::env_once!(std::env::var_os("LOFT_C_NO_STASHED_JOIN_FREE").is_some());
        if let Some((tp, base)) = join.filter(|_| first || rebind_joins) {
            // OpBindOrCopy: a result in the base's store is a view, copied into a fresh store;
            // any other is the callee's fresh store, adopted.
            let bytes = self.copyable(tp)?;
            let e = self.expr(x, ind)?;
            let r = self.temp(CType::Ref);
            // A tuple base is witnessed by each of its heap members (loft#2471, loft#2472).
            let ws: Vec<String> = match crate::use_analysis::join_witness_members(self.vars, base) {
                Some(m) => m
                    .iter()
                    .map(|i| format!("{}.f{i}", self.var(base)))
                    .collect(),
                None => vec![self.var(base)],
            };
            let old = self.temp(CType::Ref);
            self.line(ind, &format!("{old} = {name};"));
            self.line(ind, &format!("{r} = {};", as_ref(e)?));
            self.line(
                ind,
                &format!(
                    "if ({r}.store_nr != 0xFFFF && ({})) {{",
                    ws.iter()
                        .map(|w| format!("{r}.store_nr == {w}.store_nr"))
                        .collect::<Vec<_>>()
                        .join(" || ")
                ),
            );
            self.line(ind + 1, &format!("{name} = loft_ref_null(cx);"));
            self.line(
                ind + 1,
                &format!(
                    "loft_bind_copy(cx, loft_types, {bytes_c}, &{name}, {r});",
                    bytes_c = self.cx.type_number(bytes),
                ),
            );
            self.line(ind, &format!("}} else {{ {name} = {r}; }}"));
            // `@FR-O-Buffer` — a promoted return buffer is an ARGUMENT holding, at entry, the
            // store its CALLER handed: it frees what it displaces only with its entry witness,
            // and never that store, as `displacing_rebind` and the bytecode writer's `re_bind`
            // do (@FR-O-NoDiverge).  Freed bare here, a rebind of the buffer from a call that
            // may answer its argument released the caller's store, which the caller freed
            // again (loft#2686).  `LOFT_NO_C_JOIN_ENTRY_GUARD=1` frees it bare again.
            let entry_guard = crate::keys::c_join_entry_guard() && self.vars.is_argument(var);
            let entry = self.vars.entry_witness(var).filter(|_| entry_guard);
            if rebind_owned && !(entry_guard && entry.is_none()) {
                // Native's guard (`dispatch.rs`'s `_old_<v>` free, @FR-O-NoDiverge): kept only
                // where the new value or the call's pooled buffer (`@FR-O-Buffer`) is that store.
                // Not the base or another argument: the variable owns what it displaces, so an
                // argument naming that store is a view of the variable itself (`f(c ?? d)`'s
                // `__lift`), and keeping it there leaked the displaced record on every rebind.
                let mut keep = vec![format!("{old}.store_nr != {name}.store_nr")];
                if let Some(w) = entry {
                    keep.push(format!("{old}.store_nr != {}.store_nr", self.var(w)));
                }
                self.join_arg_bare = self.vars.is_argument(var) && entry.is_none();
                if let Some(buf) = self.vars.displaced_buffer_witness(var, x, self.cx.data) {
                    keep.push(format!("{old}.store_nr != {}.store_nr", self.var(buf)));
                }
                self.line(
                    ind,
                    &format!("if ({}) loft_free_ref(cx, {old});", keep.join(" && ")),
                );
            } else if let Some(rb) = rb.filter(|_| stashed_free) {
                // `free_stashed`'s witnesses: the entry's, else the call's hidden buffer.
                let mut keep = vec![format!("{old}.store_nr != {name}.store_nr")];
                if let Some(w) = rb.entry_w.or(rb.buffer_witness) {
                    keep.push(format!("{old}.store_nr != {}.store_nr", self.var(w)));
                }
                self.line(
                    ind,
                    &format!("if ({}) loft_free_ref(cx, {old});", keep.join(" && ")),
                );
            }
            self.flush(ind);
            return Ok(true);
        }
        Ok(false)
    }

    /// A rebind's copy lands in a fresh store unless `var` owns the store it displaces
    /// (`Function::owns_displaced_store`, @FR-O-Proxy): a witnessed or borrowing local may hold
    /// a view of another record at that moment, and refilling its store in place wrote the copy
    /// into the viewed record.  An owned store is refilled, which is its free and a fresh mint.
    fn fresh_unless_owned(&mut self, var: u16, x: &Value, first: bool, name: &str, ind: usize) {
        // A witnessed local (`@FR-O-Witness`) never owns the store its slot names — its witness
        // does — and its slot may hold a VIEW into another store when its declaration runs again
        // in a loop; the bytecode's `OpInitRef` resets it there, so the copy mints a fresh store
        // instead of clearing the viewed one (the hash the view was into, measured).
        // Any FIRST bind owns nothing in its slot either: a local first bound in a loop whose
        // value moved on to another name (`again = _ncr_3`, freed through `again` at the pass's
        // end) still names that released store, and the allocator hands its number to another
        // live value — swapped or copied into, that value is taken over and later freed twice.
        // The bytecode's first bind mints a fresh store whatever its slot holds.  A slot a free
        // already nulled makes this a no-op.  `LOFT_C_FIRST_KEEPS_SLOT=1` keeps the slot.
        let witnessed = self.vars.owner_witness(var).is_some();
        let first_resets = !crate::env_once!(std::env::var_os("LOFT_C_FIRST_KEEPS_SLOT").is_some());
        if (first && (witnessed || first_resets))
            || (!first && !self.vars.owns_displaced_store(var, x, self.cx.data))
        {
            self.line(ind, &format!("{name} = loft_ref_null(cx);"));
        }
    }

    /// `@FR-O-Owner` — a rebind copying into a variable that owns its displaced store, from a
    /// call whose answer may lie in that very store (an argument's deps reach the variable:
    /// `s = get(bl.ops[0]!)` with `bl` a view of `s`).  `loft_bind_copy` then copies into a
    /// FRESH store, as it must — the source reads the old one — and lets go of the old store
    /// without freeing it.  The bytecode writer holds the prior store and frees it after the
    /// copy (`OpFreeRefUnlessEntry`); this emits the same: `prior = name;` before, and the
    /// returned statement after the copy frees `prior` where the copy moved to another store.
    /// A variable that does not own its displaced store had its slot reset by
    /// [`Self::fresh_unless_owned`], and answers the empty statement.  A promoted return buffer's
    /// prior store may be the one its caller handed in, which the entry witness names and the
    /// release leaves alone (`@FR-O-Buffer`).  `LOFT_C_ALIASED_PRIOR_KEEP=1` emits nothing.
    fn release_aliased_prior(
        &mut self,
        var: u16,
        x: &Value,
        first: bool,
        name: &str,
        ind: usize,
    ) -> String {
        if first
            || crate::env_once!(std::env::var_os("LOFT_C_ALIASED_PRIOR_KEEP").is_some())
            || !self.displaces_what_it_reads(var, x)
        {
            return String::new();
        }
        self.prior_released = true;
        let prior = self.temp(CType::Ref);
        self.line(ind, &format!("{prior} = {name};"));
        let entry = self.vars.entry_witness(var).map_or_else(String::new, |w| {
            format!(" && {prior}.store_nr != {}.store_nr", self.var(w))
        });
        format!(
            " if ({prior}.store_nr != 0xFFFF && {name}.store_nr != 0xFFFF && {prior}.store_nr != {name}.store_nr{entry}) loft_free_ref(cx, {prior});"
        )
    }

    /// Does a rebind of `var` to `x` displace a store `var` owns, and may `x` lie in it?  The temp
    /// an arm of a branch is copied into is viewed by the binding of that branch, and where that
    /// binding is assigned elsewhere too no dep says so (`Scopes::lift_join_arm_tails`): the arm of
    /// the next pass may read the temp's own store (`cur = match cur { C { args: a } => a[0]!, … }`).
    fn displaces_what_it_reads(&self, var: u16, x: &Value) -> bool {
        self.vars.owner_witness(var).is_none()
            && self.vars.owns_displaced_store(var, x, self.cx.data)
            && (self.vars.label(var).starts_with("__lift_") && matches!(x.unspan(), Value::Var(_))
                || self.reads_a_view_of(x, var))
    }

    /// Does `x` read a variable whose dep chain reaches `var` (or `var` itself)?  The fallback
    /// is no: a value with no dep path to `var` cannot lie in `var`'s store.
    fn reads_a_view_of(&self, x: &Value, var: u16) -> bool {
        let mut read: Vec<u16> = Vec::new();
        x.walk(&mut |n| {
            if let Value::Var(v) = n.unspan() {
                read.push(*v);
            }
        });
        let mut seen: std::collections::HashSet<u16> = std::collections::HashSet::new();
        while let Some(v) = read.pop() {
            if v == var {
                return true;
            }
            if !seen.insert(v) || v as usize >= self.vars.count() as usize {
                continue;
            }
            read.extend(
                self.vars
                    .tp(v)
                    .depend()
                    .into_iter()
                    .filter(|&d| d != u16::MAX),
            );
        }
        false
    }

    /// `@FR-O-Buffer` — a promoted return buffer still holding its caller's entry witness must
    /// not be passed live to `loft_bind_copy`, whose null arm frees `*dst`.
    fn keep_entry_on_null(&mut self, var: u16, src: &str, name: &str, first: bool, ind: usize) {
        if !first
            && let Some(witness) = self.vars.entry_witness(var)
            && !crate::keys::c_null_frees_entry()
        {
            let w = self.var(witness);
            self.line(
                ind,
                &format!(
                    "if ({src}.store_nr == 0xFFFF && {name}.store_nr != 0xFFFF && {name}.store_nr == {w}.store_nr) {name} = loft_ref_null(cx);"
                ),
            );
        }
    }

    /// `p = x` for a `&` parameter of a heap kind — a record, a vector, a struct-enum, a keyed
    /// collection: the caller's variable takes the new value (`OpSetStackRef`), and when the
    /// value is OWNED the one it held is released unless the new one lives in its store
    /// (`OpFreeRefIfDistinct`, @FR-B-Ref-Repoint) — the interpreter's `set_var` on a link.
    fn link_rebind(&mut self, var: u16, x: &Value, ind: usize) -> Result<(), String> {
        use crate::data::Type;
        let Type::RefVar(inner) = self.vars.tp(var).base() else {
            return Err("a link that is not a parameter".into());
        };
        if !matches!(
            inner.base(),
            Type::Reference(..)
                | Type::Vector(..)
                | Type::Enum(_, true, _)
                | Type::Iterator(..)
                | Type::Hash(..)
                | Type::Sorted(..)
                | Type::Index(..)
                | Type::Radix(..)
                | Type::Trie(..)
        ) {
            return Err(format!("a rebind of a & {} parameter", type_word(inner)));
        }
        let owned = matches!(
            crate::use_analysis::ownership_of(self.cx.data, self.d, x),
            crate::use_analysis::Own::Owned
        );
        // `@FR-F-ParamRef` — a RECORD written back from a borrowed value displaces the caller's
        // store as an owned one does: released unless the new value lives in it (a drain's last
        // `slot = slot.right` reads null).
        // Only where the place the link names owns its store (`link_write_releases`).
        let releases = self.vars.link_write_releases(var);
        let iter_displaces = matches!(inner.base(), Type::Iterator(..)) && releases;
        let displaces = (owned
            || matches!(inner.base(), Type::Reference(..) | Type::Enum(_, true, _)))
            && releases;
        let r = self.temp(CType::Ref);
        if matches!(x.unspan(), Value::Null) {
            self.null_into(&r, CType::Ref, ind);
        } else {
            let e = self.expr(x, ind)?;
            self.line(ind, &format!("{r} = {};", as_ref(e)?));
        }
        // @PLN219 `@FR-F-ParamRef` — a slot cell: the field write when it names a field (an
        // owned value given up there), the write-back otherwise.  A field-naming cell is the
        // same before and after, so the displaced-store release below finds nothing to free.
        if releases
            && let Some(d) = self.cx.data.slot_link_def(self.vars.tp(var))
            && let Some(src) = self.cx.data.slot_self_step(x, var)
        {
            let tp = self.copyable(self.cx.data.def(d).known_type())?;
            let e = self.expr(&src, ind)?;
            let name = var_name(self.cx, self.d, var);
            self.line(
                ind,
                &format!(
                    "loft_slot_move(cx, loft_types, {tp_c}, {name}, {});",
                    as_ref(e)?,
                    tp_c = self.cx.type_number(tp),
                ),
            );
            self.flush(ind);
            return Ok(());
        }
        if let Some(d) = self.cx.data.slot_link_def(self.vars.tp(var)) {
            let raw = format!("(*{})", var_name(self.cx, self.d, var));
            let tp = self.copyable(self.cx.data.def(d).known_type())?;
            let old = self.temp(CType::Ref);
            self.line(ind, &format!("{old} = {raw};"));
            self.line(
                ind,
                &format!(
                    "loft_slot_write(cx, loft_types, {tp_c}, &{raw}, {r}, {});",
                    u8::from(owned),
                    tp_c = self.cx.type_number(tp),
                ),
            );
            // P3-D3 — the buffer gave its record up (`Data::slot_write_buffer`).
            if owned && let Some(b) = crate::data::Data::slot_write_buffer(x, self.vars) {
                let buf = self.var(b);
                self.null_into(&buf, CType::Ref, ind);
            }
            if displaces {
                self.line(ind, &format!("loft_free_displaced(cx, {old}, {raw});"));
            }
            self.flush(ind);
            return Ok(());
        }
        let name = self.var(var);
        if iter_displaces {
            let old = self.temp(CType::Ref);
            self.line(ind, &format!("{old} = {name};"));
            self.line(ind, &format!("{name} = {r};"));
            self.line(ind, &format!("loft_free_ref(cx, {old});"));
        } else if displaces {
            let old = self.temp(CType::Ref);
            self.line(ind, &format!("{old} = {name};"));
            self.line(ind, &format!("{name} = {r};"));
            self.line(ind, &format!("loft_free_displaced(cx, {old}, {name});"));
        } else {
            self.line(ind, &format!("{name} = {r};"));
        }
        self.flush(ind);
        Ok(())
    }

    /// `var = x`: a copy where loft copies a record, else the plain assignment.
    /// `@FR-R-TextBorrow` — the bind of a borrowed walk variable: the view the element read
    /// answers.  A view that would point into a temporary of this statement (freed when the
    /// statement ends) is refused by name rather than left dangling.
    fn borrowed_bind(&mut self, var: u16, x: &Value, ind: usize) -> Result<(), String> {
        // A block (the walk's `iter next` step): its statements run, its value is bound.
        if let Value::Block(b) = x.unspan()
            && let Some(at) = b
                .operators
                .iter()
                .rposition(|o| !matches!(o.unspan(), Value::Line(_)))
        {
            for op in &b.operators[..at] {
                self.stmt(op, ind)?;
            }
            self.flush(ind);
            return self.borrowed_bind(var, &b.operators[at], ind);
        }
        // The element's text field read as the view it is: the analysis proved the loop writes
        // no store, so the bytes stay where they are for as long as the variable is read.
        if let Value::Call(d, args) = x.unspan()
            && self.cx.data.def(*d).name() == "OpGetText"
            && let [r, fld] = args.as_slice()
            && self.lazy_vector(r, "OpGetVectorNullable").is_none()
            && !matches!(r.unspan(), Value::Call(_, ra) if ra.first().is_some_and(|v| self.split_tab_of(v).is_some()))
        {
            // `@FR-R-DecodeView`'s structure clause: a text leaf of a position.
            if self.ps.is_some() {
                self.field_view = true;
                let e = self.ps_operator(*d, args, ind);
                self.field_view = false;
                if let Some(e) = e? {
                    let view = as_view(e)?;
                    return self.borrowed_assign(var, x, &view, ind);
                }
            }
            let span = self.dv_text_spare(r, fld);
            let fld = Self::literal(fld, "field")?;
            let before = self.pending.len();
            let r = self.expr(r, ind)?;
            if self.pending.len() != before {
                return Err("a borrowed text would view a temporary".into());
            }
            // `@FR-R-DecodeView`: a span text field views the frame's bytes.
            let view = match span {
                Some(spare) => format!("loft_dv_text(cx, {}, {fld}, {spare})", as_ref(r)?),
                None => format!("loft_get_text(cx, {}, {fld})", as_ref(r)?),
            };
            return self.borrowed_assign(var, x, &view, ind);
        }
        let before = self.pending.len();
        let e = self.expr(x, ind)?;
        if self.pending.len() != before {
            return Err("a borrowed text would view a temporary".into());
        }
        let view = as_view(e)?;
        self.borrowed_assign(var, x, &view, ind)
    }

    /// A borrowed local takes its view — under `@FR-R-TextBorrow`'s tested clause only while
    /// each root parameter's store is not the return buffer's, which the bind tests; else the
    /// bytes are copied into the local's own text (`loft_own<v>`) and it views that.  A literal,
    /// a null or another variable borrows as it stands.
    fn borrowed_assign(
        &mut self,
        var: u16,
        x: &Value,
        view: &str,
        ind: usize,
    ) -> Result<(), String> {
        let name = self.var(var);
        let roots = self.tested.get(&var).cloned();
        let rb = crate::opt::hoist::retbuf_var(self.cx.data, self.d);
        let (Some(roots), Some(rb)) = (roots, rb) else {
            self.line(ind, &format!("{name} = {view};"));
            return Ok(());
        };
        if matches!(x.unspan(), Value::Text(_) | Value::Null | Value::Var(_)) {
            self.line(ind, &format!("{name} = {view};"));
            return Ok(());
        }
        let b = as_ref(self.expr(&Value::Var(rb), ind)?)?;
        let mut tests = Vec::new();
        for p in roots {
            let r = as_ref(self.expr(&Value::Var(p), ind)?)?;
            tests.push(format!("{r}.store_nr != {b}.store_nr"));
        }
        crate::rewrite_census::fired("R-TextBorrow/tested", 1);
        self.line(
            ind,
            &format!(
                "{{ loft_str lt = {view}; if ({}) {name} = lt; else {{ loft_text_set(cx, &loft_own{var}, lt); {name} = loft_view(cx, &loft_own{var}); }} }}",
                tests.join(" && ")
            ),
        );
        Ok(())
    }

    /// `@FR-R-LazySplit` — the lazy vector `vec` when `v` is `reader(Var(vec), …)`.
    fn lazy_vector(&self, v: &Value, reader: &str) -> Option<u16> {
        let Value::Call(d, args) = v.unspan() else {
            return None;
        };
        if self.cx.data.def(*d).name() != reader {
            return None;
        }
        let Value::Var(vec) = args.first()?.unspan() else {
            return None;
        };
        self.lazy.contains_key(vec).then_some(*vec)
    }

    /// `@FR-R-LazySplit` — the three operators a lazy loop's vector is mentioned by: its element
    /// read is the iterator's next piece, its length test (`len <= i`, the loop's exit) is the
    /// iterator having run out, and the mint of the split's own buffer, which only this call
    /// served, is nothing.  `None` for every other operator.
    fn lazy_split_op(&self, name: &str, args: &[Value]) -> Option<E> {
        match (name, args) {
            ("OpGetText", [elem, _]) => {
                let vec = self.lazy_vector(elem, "OpGetVectorNullable")?;
                Some(E::new(
                    format!("loft_ls_next(cx, &ls{vec}, &lsd{vec})"),
                    K::View,
                ))
            }
            ("OpLeInt", [len, _]) => {
                let vec = self.lazy_vector(len, "OpLengthVector")?;
                Some(E::new(format!("(lsd{vec} != 0)"), K::Cond))
            }
            ("OpDatabase", [Value::Var(b), _])
                if self.lazy.values().any(|ls| ls.dead_buf == Some(*b)) =>
            {
                Some(E::new("((void) 0)", K::Void))
            }
            _ => None,
        }
    }

    /// `@FR-R-SplitTable` — the bind of a table's local: the pieces recorded in `st<var>`.  The
    /// vector's own null initialisation binds nothing.
    fn split_tab_bind(
        &mut self,
        var: u16,
        tab: &crate::opt::text_borrow::SplitTable,
        x: &Value,
        ind: usize,
    ) -> Result<(), String> {
        if matches!(x.unspan(), Value::Null) {
            return Ok(());
        }
        let Value::Call(_, args) = x.unspan() else {
            return Err("a split table bound from something other than its call".into());
        };
        let src = args.first().ok_or("a split call without its text")?;
        let e = self.expr(src, ind)?;
        let view = as_view(e)?;
        self.line(
            ind,
            &format!(
                "loft_stab_fill(cx, &st{var}, {view}, {}u);",
                u32::from(tab.separator)
            ),
        );
        // @decline-owed: a function that yields; a separator that is no character constant or
        //   is the null character; a target that is no plain local `vector<text>` bound once; a
        //   mention the table cannot answer (anything but a length, an element read or a plain
        //   walk whose hidden vector is read only that way), or one outside the binding block
        //   or ahead of the bind
        crate::rewrite_census::fired("R-SplitTable", 1);
        self.flush(ind);
        Ok(())
    }

    /// The table a vector expression `v` names: a table's local or a walk's alias of one.
    fn split_tab_of(&self, v: &Value) -> Option<u16> {
        let Value::Var(x) = v.unspan() else {
            return None;
        };
        if self.split_tabs.contains_key(x) {
            Some(*x)
        } else {
            self.tab_alias.get(x).copied()
        }
    }

    /// `@FR-R-SplitTable`'s readers: the length, the element's text, and the mint of a buffer
    /// only the split call served.  `None` for every other operator.
    fn split_tab_op(
        &mut self,
        name: &str,
        args: &[Value],
        ind: usize,
    ) -> Result<Option<E>, String> {
        let data = self.cx.data;
        match (name, args) {
            ("OpLengthVector", [v]) => Ok(self
                .split_tab_of(v)
                .map(|t| E::new(format!("((int64_t) st{t}.n)"), K::Int))),
            ("OpGetText", [elem, _]) => {
                let Value::Call(d, inner) = elem.unspan() else {
                    return Ok(None);
                };
                let report = match data.def(*d).name() {
                    "OpGetVector" => true,
                    "OpGetVectorNullable" => false,
                    _ => return Ok(None),
                };
                let (Some(v), Some(idx)) = (inner.first(), inner.get(2)) else {
                    return Ok(None);
                };
                let Some(t) = self.split_tab_of(v) else {
                    return Ok(None);
                };
                let i = self.expr(idx, ind)?;
                // `@FR-E-Report` — the unguarded read reports an index naming no part
                // (`split_table_get_or_raise`).
                let code = if report {
                    format!(
                        "loft_stab_get_at(cx, &st{t}, {}, {})",
                        as_int(i)?,
                        self.site()
                    )
                } else {
                    format!("loft_stab_get(cx, &st{t}, {})", as_int(i)?)
                };
                Ok(Some(E::new(code, K::View)))
            }
            ("OpDatabase", [Value::Var(b), _])
                if self.split_tabs.values().any(|t| t.dead_buf == Some(*b)) =>
            {
                Ok(Some(E::new("((void) 0)", K::Void)))
            }
            _ => Ok(None),
        }
    }

    /// `@FR-R-LazySplit` — the bind of a lazy loop's vector: an iterator over the source text.
    /// A text parameter nothing in the function writes is walked in place; any other source is
    /// copied first, so no write in the loop body can reach what is being walked.
    fn lazy_split_bind(
        &mut self,
        var: u16,
        ls: &crate::opt::lazy_split::LazySplit,
        x: &Value,
        ind: usize,
    ) -> Result<(), String> {
        // The vector's own null initialisation: it is never built, so there is nothing to set.
        if matches!(x.unspan(), Value::Null) {
            return Ok(());
        }
        let Value::Call(_, args) = x.unspan() else {
            return Err("a lazy split bound from something other than its call".into());
        };
        let src = args.first().ok_or("a split call without its text")?;
        if !self
            .decls
            .iter()
            .any(|d| d.starts_with(&format!("loft_ls ls{var} ")))
        {
            self.decls.push(format!(
                "loft_ls ls{var} = {{ {{ 0, 0 }}, 0, {{ 0 }}, 0 }};"
            ));
            self.decls.push(format!("uint8_t lsd{var} = 0;"));
        }
        let sep = u32::from(ls.separator);
        let in_place = matches!(src.unspan(), Value::Var(p)
            if self.vars.is_argument(*p)
                && !self.links[*p as usize]
                && self.shapes[*p as usize] == CType::Text
                && !crate::opt::char_walk::text_written(self.code, *p, self.cx.data));
        let e = self.expr(src, ind)?;
        let view = as_view(e)?;
        if in_place {
            self.line(ind, &format!("ls{var} = loft_ls_of(cx, {view}, {sep}u);"));
        } else {
            let own = self.temp(CType::Text);
            self.line(ind, &format!("loft_text_set(cx, &{own}, {view});"));
            self.line(
                ind,
                &format!("ls{var} = loft_ls_of(cx, loft_view(cx, &{own}), {sep}u);"),
            );
        }
        self.line(ind, &format!("lsd{var} = 0;"));
        self.flush(ind);
        Ok(())
    }

    /// The binds a rewrite writes itself: a borrowed text's view (`@FR-R-TextBorrow`) and a
    /// lazy split's iterator (`@FR-R-LazySplit`).  `None` for every other bind.
    fn rewritten_bind(&mut self, var: u16, x: &Value, ind: usize) -> Option<Result<(), String>> {
        // A walk's alias names the table; a buffer only the table's split would have filled is
        // never minted.
        if self.tab_alias.contains_key(&var)
            || self.split_tabs.values().any(|t| t.dead_buf == Some(var))
        {
            return Some(Ok(()));
        }
        if let Some(tab) = self.split_tabs.get(&var).cloned() {
            return Some(self.split_tab_bind(var, &tab, x, ind));
        }
        if self.shapes[var as usize] == CType::Text && self.borrowed[var as usize] {
            return Some(self.borrowed_bind(var, x, ind));
        }
        let ls = self.lazy.get(&var).cloned()?;
        Some(self.lazy_split_bind(var, &ls, x, ind))
    }

    /// One assignment; under `LOFT_TRACE_BIND_C=<file>` also one row naming the lowering it
    /// took, in the interpreter's `LOFT_TRACE_BIND` form (`function⇥variable⇥first|re⇥arm`), so
    /// the two writers' choices can be compared row by row (STORE_RECORDS.md § Phases, 2).
    fn set_stmt(&mut self, var: u16, x: &Value, ind: usize) -> Result<(), String> {
        let first = !self.bound[var as usize];
        let line = crate::bind_lowering::row_line(x, self.cur_line);
        self.bind_arm.push("");
        let outer = std::mem::replace(&mut self.prior_released, false);
        let r = self.set_stmt_arms(var, x, ind);
        let arm = self.bind_arm.pop().unwrap_or("");
        let released = std::mem::replace(&mut self.prior_released, outer);
        if r.is_ok() && !first && arm == "element-copy" {
            self.copy_beside_decision(var, x, line);
        }
        if r.is_ok() && !first && arm == "join" {
            self.release_beside_decision(var, x, line);
        }
        if r.is_ok() && !first && !released {
            self.copy_leaves_its_store(var, x, arm, line);
        }
        if r.is_ok() && crate::bind_lowering::trace_enabled("LOFT_TRACE_BIND_C") {
            // Beside the arm this writer took, the one `bind_lowering` decides for the same
            // assignment (`lowering=`), so a row shows its own disagreement.
            let lowering = crate::bind_lowering::decided_lowering(
                self.cx.data,
                self.d,
                self.vars,
                var,
                x,
                first,
            );
            self.cx.trace_bind_row(
                self.cx.data.def(self.d).name(),
                self.vars.name(var),
                first,
                line,
                &format!("lowering={lowering} {arm}"),
            );
        }
        r
    }

    /// `@FR-O-NoDiverge` — under the store-records checker (`LOFT_OWN_ORACLE=check-records`), a
    /// rebind this writer copied into a fresh store where `bind_lowering` decides no copy is a
    /// finding: the records follow the IR's decision, so a copy only the C program makes is a
    /// store they never see (loft#2896, the copied step of a walker).  `own_sweep.py --native`
    /// reads it.
    fn copy_beside_decision(&self, var: u16, x: &Value, line: u32) {
        if !std::env::var("LOFT_OWN_ORACLE").is_ok_and(|m| m == "check-records") {
            return;
        }
        let (data, d) = (self.cx.data, self.d);
        let rb = crate::bind_lowering::re_bind(data, d, self.vars, var, x);
        if !matches!(rb.arm, crate::bind_lowering::ReArm::ElementCopy { .. }) {
            self.cx.bind_finding(format!(
                "RED {}: store-diverge {} (v{var}) copied at line {line} where the bytecode binds {} (@FR-O-NoDiverge)",
                data.def(d).name(),
                self.vars.name(var),
                rb.arm.trace_name(),
            ));
        }
    }

    /// `@FR-H-FreeTwice` — under the same checker, a rebind whose displaced store this writer
    /// releases where `bind_lowering` releases none is a finding: the store has another owner,
    /// and only the C program frees it under that owner.
    fn release_beside_decision(&self, var: u16, x: &Value, line: u32) {
        if std::env::var("LOFT_OWN_ORACLE").is_ok_and(|m| m == "check-records")
            && matches!(x.unspan(), Value::CallRef(_, _))
            && self.rebinds_a_place(var, x)
        {
            self.cx.bind_finding(format!(
                "RED {}: store-refree {} (v{var}) rebound at line {line} releases a store the bytecode leaves to its owner (@FR-H-FreeTwice)",
                self.cx.data.def(self.d).name(),
                self.vars.name(var),
            ));
        }
    }

    /// `@FR-O-Owner` — under the same checker, a rebind this writer copied out of the store its
    /// variable owned, with no release of that store after the copy, is a finding: only the C
    /// program makes that release, so the records never see it missing.
    fn copy_leaves_its_store(&self, var: u16, x: &Value, arm: &str, line: u32) {
        let copies = matches!(
            arm,
            "call-copy" | "call-copy-free" | "element-copy" | "var-copy"
        );
        if copies
            && std::env::var("LOFT_OWN_ORACLE").is_ok_and(|m| m == "check-records")
            && self.displaces_what_it_reads(var, x)
        {
            self.cx.bind_finding(format!(
                "RED {}: store-leak {} (v{var}) copied at line {line} out of the store it owned, which nothing releases (@FR-O-Owner)",
                self.cx.data.def(self.d).name(),
                self.vars.name(var),
            ));
        }
    }

    /// Name the arm the innermost open `set_stmt` takes.
    fn set_arm(&mut self, arm: &'static str) {
        if let Some(top) = self.bind_arm.last_mut() {
            *top = arm;
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one arm per kind of bind; the rewritten binds are already helpers"
    )]
    fn set_stmt_arms(&mut self, var: u16, x: &Value, ind: usize) -> Result<(), String> {
        if self.vr.is_some()
            && let Some(r) = self.vr_set(var, x, ind)
        {
            self.bound[var as usize] = true;
            self.set_arm("value-record");
            return r;
        }
        // An `&` local is bound to the variable `OpCreateStack` names: it points there, and
        // every later read and write of it goes through.
        if self.store_links[var as usize] {
            self.set_arm("store-link");
            return self.store_link_set(var, x, ind);
        }
        if self.link_repoint(var, x, ind)? {
            self.set_arm("link-repoint");
            return Ok(());
        }
        if self.links[var as usize] && self.shapes[var as usize] == CType::Ref {
            self.set_arm("link-write");
            return self.link_rebind(var, x, ind);
        }
        if let Some(a) = self.adopt
            && var == a.v
            && matches!(x.unspan(), Value::Call(d, _) if self.cx.data.def(*d).name() == "OpGetField")
        {
            self.bound[var as usize] = true;
            self.adopted_init(a, ind)?;
            self.set_arm("adopted-init");
            return Ok(());
        }
        let first = !std::mem::replace(&mut self.bound[var as usize], true);
        // An owned vector variable bound to null gets a store of its own whose record holds
        // the (empty) vector — the bytecode writer's `gen_set_first_vector_null`: the variable
        // then names that field.  A skip-free, inline or lazy-buffer one, and a view of another
        // variable (bound to its target later), keep the sentinel.  A lazy buffer's LATER
        // `Set(v, Null)` is its mint (`@FR-O-LazyBuffer`): the scopes pass guards it with
        // `OpRefIsNull(v)`.
        let lazy = self.vars.is_lazy_buffer(var);
        if matches!(x.unspan(), Value::Null)
            && crate::parser::vectors::owns_keyed_store(self.vars.tp(var))
        {
            self.keyed_null(var, first, ind);
            self.set_arm("keyed-null");
            return Ok(());
        }
        // A FIRST null init mints exactly where the bytecode writer's does
        // (`bind_lowering::vector_null_mints`, the one answer): a `vector<T>?` local's takes the
        // sentinel there (`NullableVectorNull`) and minted a store here.
        if matches!(x.unspan(), Value::Null)
            && let crate::data::Type::Vector(_, dep) = self.vars.tp(var).base()
            && dep.is_empty()
            && (if first && !crate::keys::c_own_vector_null() {
                crate::bind_lowering::vector_null_mints(self.vars, var)
            } else if lazy {
                !first
            } else {
                !(self.vars.is_skip_free(var) || self.vars.is_inline_ref(var))
            })
            && !self.split_tabs.values().any(|t| t.dead_buf == Some(var))
        {
            self.owned_vector_null(var, ind);
            self.set_arm("vector-null");
            return Ok(());
        }
        let c = self.shapes[var as usize];
        if let Some(done) = self.rewritten_bind(var, x, ind) {
            self.set_arm("rewritten");
            return done;
        }
        if c == CType::Int && self.sticky_update(var, x, ind)? {
            self.set_arm("sticky");
            return Ok(());
        }
        if c == CType::Int && self.spec_chain(var, x, ind)? {
            self.set_arm("spec-chain");
            return Ok(());
        }
        if c == CType::Text && !self.text_held(var) {
            return Err("assigns a text parameter".into());
        }
        let name = self.var(var);
        self.join_arg_bare = false;
        if self.join_stmt(var, x, first, &name, ind)?
            || self.opaque_callref_stmt(var, x, first, &name, ind)?
        {
            self.set_arm(if self.join_arg_bare {
                "join-arg-bare"
            } else {
                "join"
            });
            return Ok(());
        }
        // A REBIND copies a call's answer into the variable's own store only where
        // `bind_lowering::re_bind` copies (`ReArm::CallCopy`, arm R2b) or joins (`ReArm::Join`,
        // R1: a join `join_stmt` above declined, for a variable that is kept rather than owned,
        // is copied — adopting or copying, the copy is never wrong for a join's answer).  Any
        // other variable — a lift temporary carrying a call's answer to its place — binds it as
        // it is, and the displaced store, if any, is released by `displacing_rebind`.
        // `LOFT_C_OWN_CALL_COPY=1` copies wherever `call_copy` says.
        let rebind_copies = first
            || crate::keys::c_own_call_copy()
            || matches!(
                crate::bind_lowering::re_bind(self.cx.data, self.d, self.vars, var, x).arm,
                crate::bind_lowering::ReArm::CallCopy { .. }
                    | crate::bind_lowering::ReArm::Join { .. }
            )
            // The place a function value answers (`@FR-B-RefType-Return`) is copied by the
            // element copy's arm, which `element_copy` below takes for a projection only.
            || (crate::use_analysis::callref_answers_a_place(self.vars, x)
                && matches!(
                    crate::bind_lowering::re_bind(self.cx.data, self.d, self.vars, var, x).arm,
                    crate::bind_lowering::ReArm::ElementCopy { .. }
                ));
        if rebind_copies && let Some((tp, frees)) = self.call_copy(var, x, first) {
            self.set_arm(if frees { "call-copy-free" } else { "call-copy" });
            let bytes = self.copyable(tp)?;
            let e = self.expr(x, ind)?;
            let r = self.temp(CType::Ref);
            self.line(ind, &format!("{r} = {};", as_ref(e)?));
            // `@FR-O-Witness` — a witnessed destination's displaced store is released by its
            // witness alone, and the slot may have held a VIEW.  `fresh_unless_owned` resets the
            // slot, so a call handed the destination itself (`t = with_deps(t, …)`) that answers
            // that very store must be recognised by the store the slot held, or the copy frees
            // the store the local viewed.
            let release = self.release_aliased_prior(var, x, first, &name, ind);
            let held = if frees && self.vars.owner_witness(var).is_some() {
                let prior = self.temp(CType::Ref);
                self.line(ind, &format!("{prior} = {name};"));
                prior
            } else {
                name.clone()
            };
            self.fresh_unless_owned(var, x, first, &name, ind);
            // `@FR-O-Buffer` — a local promoted onto the return buffer may still hold the store
            // its CALLER handed in (the entry witness).  A null answer binds null there and
            // releases nothing: `loft_bind_copy` frees what the destination held, which was the
            // caller's buffer, and the caller read it afterwards (the self-hosted elaborator's
            // `rewrite_unknown`, recursing into `r = rewrite_unknown(inner, …)`).  The bytecode
            // and Rust writers already decline there.  `LOFT_C_NULL_FREES_ENTRY=1` frees it.
            let null_keeps_entry = match self.vars.entry_witness(var) {
                Some(witness) if !crate::keys::c_null_frees_entry() => format!(
                    "if ({r}.store_nr == 0xFFFF && {name}.store_nr != 0xFFFF && {name}.store_nr == {}.store_nr) {name} = loft_ref_null(cx); else ",
                    self.var(witness)
                ),
                _ => String::new(),
            };
            if frees {
                // The stores of the call's reference arguments are compared, as the bytecode
                // writer compares them (`protectable_ref_args`): a result that is a view into
                // one of them is not the callee's to give away.
                // The store the destination held is compared only where the value reads it: an
                // answer that does not reach the destination cannot be its store, and its number
                // may be stale — a local first bound in a loop, released at the end of each pass
                // by its owner witness, still names that freed slot, and the allocator hands it
                // to the next answer.  The copy then kept the answer and skipped its free (the
                // self-hosted elaborator's `fill_instance`, `t = substitute_var(…)`; C only).
                // `LOFT_C_STALE_HELD_KEEP=1` compares it always.
                let mut keep = Vec::new();
                if x.reads_var(var)
                    || crate::env_once!(std::env::var_os("LOFT_C_STALE_HELD_KEEP").is_some())
                {
                    keep.push(format!("{r}.store_nr != {held}.store_nr"));
                }
                for a in crate::use_analysis::bracketed_ref_args(self.cx.data, self.d, x) {
                    // `@FR-R-Transient`: an argument held in the arena has no store for the
                    // result to share — a pointer, where `.store_nr` is not even C.  Nor has
                    // a value record (`@FR-R-ValueRecord`): its members are copied, never a
                    // store the result could live in.
                    if a != var
                        && (self.tr_is(a) || matches!(self.shapes[a as usize], CType::Tuple(_)))
                    {
                        continue;
                    }
                    let arg = if a == var { held.clone() } else { self.var(a) };
                    keep.push(format!("{r}.store_nr != {arg}.store_nr"));
                }
                keep.dedup();
                let keep = if keep.is_empty() {
                    "1".to_string()
                } else {
                    keep.join(" && ")
                };
                // `@FR-H-SwapRebind`: a result the bind gives up is exchanged into the
                // destination where the store allows; a fn-ref call's result may be a store it
                // borrowed, and a type whose tree holds a stored reference keeps the copy.
                if matches!(x.unspan(), Value::Call(..)) && self.cx.swap_safe(bytes) {
                    crate::rewrite_census::fired("H-SwapRebind", 1);
                    self.line(
                        ind,
                        &format!(
                            "{null_keeps_entry}if (!({keep} && loft_swap_rebind(cx, loft_types, {bytes_c}, {r}, &{name}))) {{ \
                             loft_bind_copy(cx, loft_types, {bytes_c}, &{name}, {r});{release} \
                             if ({keep}) loft_free_ref(cx, {r}); }}", bytes_c = self.cx.type_number(bytes)),
                    );
                } else {
                    self.line(
                        ind,
                        &format!(
                            "{null_keeps_entry}{{ loft_bind_copy(cx, loft_types, {bytes_c}, &{name}, {r});{release} \
                             if ({keep}) loft_free_ref(cx, {r}); }}", bytes_c = self.cx.type_number(bytes)),
                    );
                }
            } else {
                self.line(
                    ind,
                    &format!(
                        "{null_keeps_entry}{{ loft_bind_copy(cx, loft_types, {bytes_c}, &{name}, {r});{release} }}", bytes_c = self.cx.type_number(bytes)),
                );
            }
            self.flush(ind);
            return Ok(());
        }
        // `@FR-B-Copy` — a tuple member bound first (`(ca, cb) = (mk(1), mk(2))` lowers to
        // `ca = __ref_3.0`): `bind_lowering`'s `TupleElementCopy` (F5), the arm the bytecode
        // writer takes, copied into the local's own store.  `element_copy` matches the call
        // spelling of a projection only; bound plainly, the local and the tuple member were
        // two frees of one store.  `LOFT_C_OWN_TUPLE_MEMBER_BIND=1` binds it plainly.
        let tuple_member = if first && !crate::keys::c_own_tuple_member_bind() {
            match crate::bind_lowering::first_arm(self.cx.data, self.d, self.vars, var, x) {
                crate::bind_lowering::FirstArm::TupleElementCopy { d_nr } => {
                    Some(self.cx.data.def(d_nr).known_type())
                }
                _ => None,
            }
        } else {
            None
        };
        if let Some(tp) = tuple_member.or_else(|| self.element_copy(var, x, first)) {
            self.set_arm("element-copy");
            let bytes = self.copyable(tp)?;
            let e = self.expr(x, ind)?;
            let r = self.temp(CType::Ref);
            self.line(ind, &format!("{r} = {};", as_ref(e)?));
            // (`x = k.sub[0]` with `k` an element of `x`: the source lies in the store displaced.)
            let release = self.release_aliased_prior(var, x, first, &name, ind);
            self.fresh_unless_owned(var, x, first, &name, ind);
            self.keep_entry_on_null(var, &r, &name, first, ind);
            self.line(
                ind,
                &format!(
                    "loft_bind_copy(cx, loft_types, {bytes_c}, &{name}, {r});{release}",
                    bytes_c = self.cx.type_number(bytes),
                ),
            );
            self.flush(ind);
            return Ok(());
        }
        if !first && let Some(tp) = self.reading_view_copy(var, x) {
            self.set_arm("reading-view-copy");
            // `x = x.next ?? y`: the value reads `var` and answers another store; computed
            // first, copied into a fresh store, and the displaced one released after — bound
            // plainly, `var` named the other store and both freed it (`@FR-H-FreeTwice`).
            let bytes = self.copyable(tp)?;
            let e = self.expr(x, ind)?;
            let r = self.temp(CType::Ref);
            let old = self.temp(CType::Ref);
            self.line(ind, &format!("{r} = {};", as_ref(e)?));
            self.line(ind, &format!("{old} = {name};"));
            self.line(ind, &format!("{name} = loft_ref_null(cx);"));
            self.line(
                ind,
                &format!(
                    "loft_bind_copy(cx, loft_types, {bytes_c}, &{name}, {r});",
                    bytes_c = self.cx.type_number(bytes),
                ),
            );
            self.line(
                ind,
                &format!("if ({old}.store_nr != 0xFFFF) loft_free_ref(cx, {old});"),
            );
            self.flush(ind);
            return Ok(());
        }
        // A REBIND copies another variable's record only where `bind_lowering::re_bind` does
        // (`ReArm::VarCopy`, arm R2c): a variable that owns none of what it binds — a return
        // temporary taking a parameter it hands back — binds it as the view it is.
        // `LOFT_C_OWN_VAR_COPY=1` copies wherever `whole_value_bind` says.
        let rebind_var_copies = first
            || crate::keys::c_own_var_copy()
            || matches!(
                crate::bind_lowering::re_bind(self.cx.data, self.d, self.vars, var, x).arm,
                crate::bind_lowering::ReArm::VarCopy { .. }
            );
        if rebind_var_copies && let Some((src, tp)) = self.whole_value_bind(var, x) {
            self.set_arm("var-copy");
            let bytes = self.copyable(tp)?;
            let src = self.var(src);
            let release = self.release_aliased_prior(var, x, first, &name, ind);
            self.fresh_unless_owned(var, x, first, &name, ind);
            self.keep_entry_on_null(var, &src, &name, first, ind);
            self.line(
                ind,
                &format!(
                    "loft_bind_copy(cx, loft_types, {bytes_c}, &{name}, {src});{release}",
                    bytes_c = self.cx.type_number(bytes),
                ),
            );
            return Ok(());
        }
        if !first && c == CType::Ref && self.displacing_rebind(var, x, &name, ind)? {
            self.set_arm("displacing-rebind");
            return Ok(());
        }
        // A tuple local this function owns gives up the texts of its old value when a call's
        // tuple moves in (`assign`); a parameter's or a link's texts are the caller's.
        let owner = !self.params[var as usize] && !self.links[var as usize];
        let outer = std::mem::replace(&mut self.frees_old_tuple, owner);
        self.set_arm("assign");
        let done = self.assign(x, &name, c, ind);
        self.frees_old_tuple = outer;
        done?;
        self.flush(ind);
        Ok(())
    }

    /// The variable `OpCreateStack(v)` names, whose shape a link to it shares; `None` for any
    /// other value, and for a target that is itself a parameter passed by value.
    /// `var = x` for a `&` variable that `x` re-points (`@FR-B-Ref-Repoint`): it points at a
    /// variable, a tuple member, what another link names, or a store place from here on.
    /// Answers whether it wrote the re-point; a write through the link is no re-point.
    fn link_repoint(&mut self, var: u16, x: &Value, ind: usize) -> Result<bool, String> {
        let repoint = self.links[var as usize]
            && (!self.params[var as usize]
                || crate::scopes::link_set_repoints(self.cx.data, self.vars, var, x));
        if !repoint {
            return Ok(false);
        }
        // A transient value is a plain struct pointer: no store link can name its variable.
        if let Value::Call(d, args) = x.unspan()
            && self.cx.data.def(*d).name() == "OpCreateStack"
            && matches!(args.first().map(Value::unspan), Some(Value::Var(t)) if self.tr_is(*t))
        {
            return Err("a link to a transient value".into());
        }
        let to = match self.stack_target(x) {
            Some(to) => Some(to),
            None if crate::c::LinkTarget::of(self.shapes[var as usize]).is_some()
                && matches!(x.unspan(), Value::Call(..) | Value::CallRef(..))
                && !self.store_links[var as usize] =>
            {
                let want = crate::c::LinkTarget::of(self.shapes[var as usize]).expect("checked");
                let e = self.expr(x, ind)?;
                if e.kind == K::Ptr(want) {
                    Some(e.code)
                } else if self.shapes[var as usize] != CType::Ref {
                    self.direct_place(var, x, ind)?
                } else {
                    None
                }
            }
            None if self.shapes[var as usize] != CType::Ref => self.direct_place(var, x, ind)?,
            None => None,
        };
        if let Some(to) = to {
            self.bound[var as usize] = true;
            let name = var_name(self.cx, self.d, var);
            self.line(ind, &format!("{name} = {to};"));
            return Ok(true);
        }
        if !self.bound[var as usize] {
            return Err("an & local bound to something other than a variable".into());
        }
        Ok(false)
    }

    /// A link of `var`'s kind re-pointed to a store place — a field or an element — whose bytes
    /// are the C value itself (an 8-byte integer, a float, a single, a character, a boolean, a
    /// plain enum): the address of the place, as `--native` takes it.  An absent place (a null
    /// record) is a temporary holding the null, which a write through the link leaves unseen.
    fn direct_place(&mut self, var: u16, x: &Value, ind: usize) -> Result<Option<String>, String> {
        use crate::data::Type;
        let Value::Call(d, _) = x.unspan() else {
            return Ok(None);
        };
        if !matches!(self.cx.data.def(*d).name(), "OpGetVector" | "OpGetField") {
            return Ok(None);
        }
        let Type::RefVar(tp) = self.vars.tp(var).base() else {
            return Ok(None);
        };
        let direct = match tp.base() {
            Type::Integer(_) => crate::data::NarrowSlot::of_type(tp).is_none(),
            Type::Float | Type::Single | Type::Character | Type::Boolean => true,
            Type::Enum(_, false, _) => true,
            _ => false,
        };
        if !direct {
            return Ok(None);
        }
        let c = self.shapes[var as usize];
        let absent = self.temp(c);
        self.null_into(&absent, c, ind);
        let e = self.expr(x, ind)?;
        Ok(Some(format!(
            "({} *) loft_place(cx, {}, &{absent})",
            held(self.cx, c),
            as_ref(e)?
        )))
    }

    fn stack_target(&self, x: &Value) -> Option<String> {
        let Value::Call(d, args) = x.unspan() else {
            return None;
        };
        match (self.cx.data.def(*d).name(), args.as_slice()) {
            ("OpCreateStack", [Value::Var(t)])
                if !(self.params[*t as usize]
                    && !self.links[*t as usize]
                    && self.shapes[*t as usize] == CType::Text) =>
            {
                Some(self.var_addr(*t))
            }
            // A member of a tuple local is a place a link names (`@FR-B-Ref-Lvalue`).
            // A text member of a tuple parameter is the caller's: no link writes it.
            ("OpCreateStack", [Value::TupleGet(t, i)])
                if !self.params[*t as usize]
                    || self.links[*t as usize]
                    || !matches!(self.shapes[*t as usize], CType::Tuple(id)
                        if self.cx.tuple_shapes(id).get(*i as usize) == Some(&CType::Text)) =>
            {
                Some(format!("&{}.f{i}", self.var(*t)))
            }
            // A link to a link names what that link names.
            ("OpVarRef", [Value::Var(t)])
                if self.links[*t as usize] && !self.store_links[*t as usize] =>
            {
                Some(var_name(self.cx, self.d, *t))
            }
            _ => None,
        }
    }

    /// An owned vector variable bound to null: a fresh store minted as `main_vector<elm>`, the
    /// type the bytecode writer's `OpDatabase` names (`gen_owned_vector_store`), so a later
    /// wrapper mint of it clears it in place.
    fn owned_vector_null(&mut self, var: u16, ind: usize) {
        let crate::data::Type::Vector(elm, _) = self.vars.tp(var).base() else {
            return;
        };
        let data = self.cx.data;
        let known = data.owned_vector_type(elm, data.def(self.d).source());
        let size = self.cx.stores.enum_parent_size(known);
        self.cx.describe_type(known);
        let name = self.var(var);
        self.line(ind, &format!("{name} = loft_ref_null(cx);"));
        self.line(
            ind,
            &format!(
                "loft_database_typed(cx, &{name}, {size}, {});",
                self.cx.type_number(known)
            ),
        );
    }

    /// A keyed local bound to null gets a store too, unless it borrows one
    /// (`gen_keyed_null`); a later bind to null empties that store in place.
    fn keyed_null(&mut self, var: u16, first: bool, ind: usize) {
        let name = self.var(var);
        if first {
            self.line(ind, &format!("{name} = loft_ref_null(cx);"));
        }
        if !(self.vars.is_inline_ref(var) || self.vars.is_overwritten_view(var)) {
            // The store is minted AS the collection type, as `gen_keyed_null`'s `OpDatabase`
            // mints it: its root is that type's record and carries its tag.
            match self.cx.keyed_local_type(self.vars.tp(var)) {
                Some(tp) => {
                    let size = self.cx.stores.enum_parent_size(tp);
                    self.cx.describe_type(tp);
                    self.line(
                        ind,
                        &format!(
                            "loft_database_typed(cx, &{name}, {size}, {});",
                            self.cx.type_number(tp)
                        ),
                    );
                }
                None => self.line(ind, &format!("loft_database(cx, &{name}, 8);")),
            }
        }
    }

    /// Does `bind_lowering` bind this rebind of a local plainly, with nothing displaced to
    /// release?  A parameter and a witnessed local answer no: their own rules say what is kept.
    fn rebinds_a_place(&self, var: u16, x: &Value) -> bool {
        if self.params[var as usize] || self.vars.owner_witness(var).is_some() {
            return false;
        }
        let rb = crate::bind_lowering::re_bind(self.cx.data, self.d, self.vars, var, x);
        matches!(rb.arm, crate::bind_lowering::ReArm::Plain)
            && rb.free == crate::bind_lowering::DisplacedFree::None
    }

    /// `v = f(…)` through a function value whose target nothing here resolves
    /// (`use_analysis::opaque_callref_bind`, `@FR-O-Unknown`): the body a function value names
    /// answers a store the caller owns on every exit (`@FR-O-Opaque`), so `v` adopts it and
    /// releases the store it displaces (`State::bind_fn_ref_result`).  False when the bind is
    /// not one, and for a rebind `bind_lowering` binds plainly with nothing to release: a
    /// temporary that holds the PLACE a `-> &T` function answered (`@FR-B-RefType-Return`) owns
    /// neither that store nor the one it named on the pass before.
    fn opaque_callref_stmt(
        &mut self,
        var: u16,
        x: &Value,
        first: bool,
        name: &str,
        ind: usize,
    ) -> Result<bool, String> {
        let data = self.cx.data;
        if !matches!(x.unspan(), Value::CallRef(_, _))
            || crate::use_analysis::opaque_callref_bind(data, self.d, self.vars, var, x.unspan())
                .is_none()
        {
            return Ok(false);
        }
        if !first && !crate::keys::c_place_call_frees() && self.rebinds_a_place(var, x) {
            return Ok(false);
        }
        let witnessed = self.vars.owner_witness(var).is_some();
        let (dst, src) = (self.temp(CType::Ref), self.temp(CType::Ref));
        self.line(ind, &format!("{dst} = {name};"));
        // `@FR-R-FnRefBuffer`: a kept binding is handed to the target as its record buffer, and
        // an answer in that store is the binding already.
        let in_place = self.lr.in_place.contains(&var) && self.lr_kept(var);
        if in_place {
            self.callref_buf = Some(name.to_string());
            crate::rewrite_census::fired("R-FnRefBuffer", 1);
        }
        let e = self.expr(x, ind)?;
        self.callref_buf = None;
        self.line(ind, &format!("{src} = {};", as_ref(e)?));
        if in_place {
            self.line(
                ind,
                &format!(
                    "if ({src}.store_nr != 0xFFFF && {src}.store_nr == {name}.store_nr && {src}.rec == {name}.rec && {src}.pos == {name}.pos) {{"
                ),
            );
            self.line(ind, "} else {");
        } else {
            self.line(ind, "{");
        }
        // A parameter's displaced store is the caller's (a promoted return buffer the caller
        // pools, `@FR-R-Reuse`): the bind only rebinds it.
        if !witnessed && !self.params[var as usize] {
            self.line(
                ind + 1,
                &format!(
                    "if ({dst}.store_nr != 0xFFFF && {dst}.store_nr != {src}.store_nr) loft_free_ref(cx, {dst});"
                ),
            );
        } else if !witnessed && let Some(w) = self.vars.entry_witness(var) {
            // …unless it is not the caller's: a promoted return buffer's entry witness names
            // the store the caller handed (`@FR-O-Buffer`), and any other it displaces is one
            // this frame adopted on an earlier pass.
            self.line(
                ind + 1,
                &format!(
                    "if ({dst}.store_nr != 0xFFFF && {dst}.store_nr != {src}.store_nr && {dst}.store_nr != {}.store_nr) loft_free_ref(cx, {dst});",
                    self.var(w)
                ),
            );
        }
        self.line(ind + 1, &format!("{name} = {src};"));
        self.line(ind, "}");
        self.flush(ind);
        Ok(true)
    }

    /// A rebind of an owned reference from an expression that produces a store releases the
    /// store it displaces, unless the new value or the call's buffer lives there (native's
    /// `owned_ref_reassign`; the interpreter's post-Set `OpFreeRefIfDistinct`).  False when
    /// the rebind displaces nothing it owns.
    fn displacing_rebind(
        &mut self,
        var: u16,
        x: &Value,
        name: &str,
        ind: usize,
    ) -> Result<bool, String> {
        // A promoted return buffer is an argument, and frees what it displaces only with its
        // entry witness (`@FR-O-Buffer`), which keeps the caller's store: native's
        // `owned_ref_reassign` with `_rb_w_<v>`.
        let entry = self.vars.entry_witness(var);
        if (self.vars.is_argument(var) && entry.is_none())
            || !matches!(
                x.unspan(),
                Value::Call(..)
                    | Value::CallRef(..)
                    | Value::Insert(_)
                    | Value::Block(_)
                    | Value::If(..)
            )
            || !self.vars.owns_displaced_store(var, x, self.cx.data)
        {
            return Ok(false);
        }
        // Whether the displaced store is freed at all is `bind_lowering::re_bind`'s answer, the
        // one the bytecode writer and the store records read: a compiler temporary reset to
        // null has released or handed over its store already (`DisplacedFree::None`), so a
        // free here could only release that store a second time (`@FR-H-FreeTwice`).
        let rb = crate::bind_lowering::re_bind(self.cx.data, self.d, self.vars, var, x);
        if !crate::keys::c_own_displaced_free()
            && rb.free == crate::bind_lowering::DisplacedFree::None
        {
            return Ok(false);
        }
        // Every displaced store, `DisplacedFree::Pre` included, is released AFTER the value is
        // built and only when the value names another store.  A Pre free ahead of the value
        // released a lifted temporary that viewed the store an earlier lift of the same
        // statement had just been rebuilt in (store numbers are reused), so the call that read
        // that lift read a freed store: the self-hosted front end built by this backend ran out
        // of memory in a deep copy over it (`base(tp(vars, n))`, el_expressions.loft).  The
        // allocation ORDER then differs from the bytecode's where it frees first, which
        // `scripts/c_alloc_diff.py` reports and nothing observes (STORE_MODEL.md D38).
        let old = self.temp(CType::Ref);
        self.line(ind, &format!("{old} = {name};"));
        self.assign(x, name, CType::Ref, ind)?;
        let mut keep = format!("{old}.store_nr != {name}.store_nr");
        if let Some(w) = entry.filter(|_| self.vars.is_argument(var)) {
            let _ = write!(keep, " && {old}.store_nr != {}.store_nr", self.var(w));
        }
        if let Some(buf) = self.vars.displaced_buffer_witness(var, x, self.cx.data) {
            let _ = write!(keep, " && {old}.store_nr != {}.store_nr", self.var(buf));
        }
        self.line(ind, &format!("if ({keep}) loft_free_ref(cx, {old});"));
        self.flush(ind);
        Ok(true)
    }

    fn block_stmt(&mut self, b: &Block, ind: usize) -> Result<(), String> {
        // `@FR-R-RangedCall`'s guarded copy: the block once more behind `|x| <= G` for each
        // leaf the plan names, its calls taking their ranged twins under the copy's facts.
        if b.name == "For block"
            && !self.in_range_copy
            && let Some((test, facts)) = self.range_guard(b, ind)?
        {
            self.flush(ind);
            self.line(ind, &format!("if ({test}) {{"));
            self.in_range_copy = true;
            self.range_override.push(std::rc::Rc::new(facts));
            let r = self.ops_stmt(&b.operators, ind + 1);
            self.range_override.pop();
            r?;
            self.line(ind, "} else {");
            let r = self.ops_stmt(&b.operators, ind + 1);
            self.in_range_copy = false;
            r?;
            self.line(ind, "}");
            crate::rewrite_census::fired("R-RangedCall/guard", 1);
            return Ok(());
        }
        let delivery = self.delivery_block(b);
        if b.name == "scalar_match" && !delivery && self.switch_match(b, ind)? {
            return Ok(());
        }
        self.in_delivery += u32::from(delivery);
        let r = self.ops_stmt(&b.operators, ind);
        self.in_delivery -= u32::from(delivery);
        r
    }

    /// `@FR-R-RangedCall`'s guarded copy for the `For` block `b`: the test (`|x| <= G` for
    /// each leaf, spelled so that a null fails it) and the facts the copy runs under, as
    /// `opt::ranged_call::guard_plan` decides them over this loop's hoisted integer fields.
    fn range_guard(
        &mut self,
        b: &Block,
        ind: usize,
    ) -> Result<Option<(String, crate::opt::range::Ranges)>, String> {
        let data = self.cx.data;
        if !crate::opt::range::ranged_calls_enabled()
            || crate::env_once!(std::env::var("LOFT_NO_RANGE_ARITH").is_ok_and(|v| v != "0"))
            || self.gen_elem.is_some()
            || b.operators.iter().any(|op| {
                op.any_node(&mut |n| {
                    matches!(
                        n,
                        Value::Yield(_) | Value::Parallel(_) | Value::CallRef(_, _)
                    )
                })
            })
        {
            return Ok(None);
        }
        let Some(lp) = b.operators.iter().find_map(|op| match op.unspan() {
            Value::Loop(lp) => Some(lp.clone()),
            _ => None,
        }) else {
            return Ok(None);
        };
        let mut fields: Vec<crate::opt::ranged_call::GuardField> = Vec::new();
        if let Some(verdict) = self.verdict(&lp) {
            for (key, getter) in verdict.scalars {
                if let Value::Call(g, args) = getter.unspan()
                    && data.def(*g).name() == "OpGetInt"
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if *v == key.0)
                {
                    fields.push((key, getter.clone()));
                }
            }
        }
        let facts = self.nn_facts();
        let over = self.range_override.last().cloned();
        let known = over.as_deref().unwrap_or(&facts.1);
        let gf = crate::opt::ranged_call::GuardFacts {
            f: self.d,
            known,
            nn: &facts.0,
            walks: &self.char_walks,
        };
        let plan = crate::opt::ranged_call::guard_plan(
            data,
            b,
            fields,
            &gf,
            &mut self.cx.rg_gains.borrow_mut(),
        );
        let Some((fields, leaves, merged)) = plan else {
            return Ok(None);
        };
        let g = crate::opt::ranged_call::G;
        let bound = |x: &str| format!("((uint64_t) ({x}) + UINT64_C({g}) <= UINT64_C({}))", 2 * g);
        let mut test: Vec<String> = Vec::new();
        for (_, getter) in &fields {
            let e = self.nested(|w| w.expr(getter, ind))?;
            test.push(bound(&as_int(e)?));
        }
        for v in &leaves {
            test.push(bound(&self.var(*v)));
        }
        Ok(Some((test.join(" && "), merged)))
    }

    /// `@FR-R-RetAdopt` — is `b` the exit delivery of an adopted result local?  Inside it the
    /// buffer's clear would wipe the result and its append would copy the buffer into itself,
    /// so both emit nothing; the entry clear (outside any such block) stays, as the buffer's
    /// reuse contract.
    fn delivery_block(&self, b: &Block) -> bool {
        self.adopt.is_some() && b.name == "one_buffer_vec_copy"
    }

    /// `@FR-R-RetAdopt` — the adopted local's bind: it IS the return buffer.  A caller that
    /// offered none gets one minted exactly as the witness would have been, so ownership
    /// travels the same route; an offered one is emptied, as the delivery's clear did.
    fn adopted_init(
        &mut self,
        a: crate::opt::ret_adopt::RetAdopt,
        ind: usize,
    ) -> Result<(), String> {
        let mint =
            self.store_operator("OpDatabase", &[Value::Var(a.buf), Value::Int(a.db_tp)], ind)?;
        self.cx.name_types();
        let buf = self.var(a.buf);
        let clear = if self.clear_releases_nothing(&Value::Var(a.buf)) {
            // @decline-owed: a vector local of scalar elements, and an `OpGetField` vector that
            //   is a plain vector whose element owns no heap and is not linked
            //   (`clear_releases_nothing`): each takes the plain length reset; at run time, a
            //   store whose root is not the one-field vector wrapper keeps the reset
            crate::rewrite_census::fired("H-ClearRelease/plain", 1);
            format!("loft_vec_clear(cx, {buf})")
        } else {
            format!("loft_vec_clear_release(cx, loft_types, loft_ntypes, {buf})")
        };
        self.line(
            ind,
            &format!(
                "if ({buf}.store_nr == 0xFFFF || {buf}.rec == 0) {{ {}; }} else {{ {clear}; }}",
                mint.code
            ),
        );
        let v = self.var(a.v);
        self.line(ind, &format!("{v} = {buf};"));
        Ok(())
    }

    /// The adopted return buffer's variable when `v` names it.
    fn adopted_buffer(&self, v: &Value) -> bool {
        matches!((self.adopt, v.unspan()), (Some(a), Value::Var(b)) if a.buf == *b)
    }

    /// Emit the statements `v` needs and put its value in `target`, of shape `c`.
    fn assign(&mut self, v: &Value, target: &str, c: CType, ind: usize) -> Result<(), String> {
        if self.vr.is_some() && self.vr_assign(v, target, c, ind)? {
            return Ok(());
        }
        // `@FR-E-Report` — a located value reports a fault in it at its own line; the value
        // is written as before, only the site changes.
        if let Some(pos) = innermost_span(v) {
            return self.in_span(&pos, |s| s.assign_value(v, target, c, ind));
        }
        self.assign_value(v, target, c, ind)
    }

    /// [`Self::assign`] once the value-record writer declined.
    #[expect(
        clippy::too_many_lines,
        reason = "past the bar where the 32-bit arms met the value-record arms on a join; the split is release work (M-file-split)"
    )]
    fn assign_value(
        &mut self,
        v: &Value,
        target: &str,
        c: CType,
        ind: usize,
    ) -> Result<(), String> {
        // `@FR-R-DecodeView`'s structure clause: a return over positions in value position is
        // written as the statement it is.
        if self.ps.is_some() && self.ps_stmt(v, ind)? {
            return Ok(());
        }
        match v.unspan() {
            // A tuple that owns texts is copied element by element: a struct copy would share them.
            Value::Var(src) if matches!(c, CType::Tuple(id) if self.cx.tuple_has_text(id)) => {
                let CType::Tuple(id) = c else { unreachable!() };
                for (i, e) in self.cx.tuple_shapes(id).into_iter().enumerate() {
                    let i16 = u16::try_from(i).map_err(|_| "a tuple too wide")?;
                    self.assign(
                        &Value::TupleGet(*src, i16),
                        &format!("{target}.f{i}"),
                        e,
                        ind,
                    )?;
                }
                Ok(())
            }
            // The same for a tuple read out of a tuple local (`pr = t.1`): its texts are the
            // ones the epilogue frees, so the local takes copies — a struct copy shared the
            // source's, and the free released text the caller still held.
            Value::TupleGet(src, i) if matches!(c, CType::Tuple(id) if self.cx.tuple_has_text(id)) =>
            {
                let CType::Tuple(id) = c else { unreachable!() };
                let from = format!("{}.f{i}", self.var(*src));
                self.copy_member(&from, target, CType::Tuple(id), ind);
                Ok(())
            }
            // A function value read out of a store: its definition number and its closure, the
            // two values the bytecode pushes as the pair (`fn_ref_field_read`).
            Value::Block(b) if c == CType::Fn && b.name == "fn_ref_field_read" => {
                let ops: Vec<&Value> = b
                    .operators
                    .iter()
                    .filter(|o| !matches!(o.unspan(), Value::Line(_)))
                    .collect();
                // The definition number is pushed first, after what makes the record this read is of
                // (`(text as T).f()`), whose release runs after the closure is read.
                // Statements between the two values (a displaced record's release) run before it.
                let releases = |o: &Value| {
                    matches!(o.unspan(), Value::Call(d, _)
                        if self.cx.data.def(*d).name().starts_with("OpFree"))
                };
                let number = ops
                    .iter()
                    .position(|o| {
                        matches!(o.unspan(), Value::Call(d, _)
                            if self.cx.data.def(*d).name() == "OpGetInt4")
                    })
                    .unwrap_or(0);
                let at = ops.iter().rposition(|o| !releases(o)).unwrap_or(0);
                if at <= number {
                    return Err("a function value read with an unexpected shape".into());
                }
                for o in &ops[..number] {
                    self.stmt(o, ind)?;
                }
                let (d, clos) = (ops[number], ops[at]);
                let first = self.expr(d, ind)?;
                let dt = self.temp(CType::Int);
                self.line(ind, &format!("{dt} = {};", as_int(first)?));
                for o in &ops[number + 1..at] {
                    self.stmt(o, ind)?;
                }
                let d = E::new(dt, K::Int);
                let clos = self.expr(clos, ind)?;
                self.line(
                    ind,
                    &format!(
                        "{target} = loft_fn_make(cx, {}, {});",
                        as_int(d)?,
                        as_ref(clos)?
                    ),
                );
                for o in &ops[at + 1..] {
                    self.stmt(o, ind)?;
                }
                Ok(())
            }
            // A function named as a value: its definition number.
            Value::Int(d) if c == CType::Fn && self.cx.is_function(*d) => {
                let f = self.cx.fn_value(d.unsigned_abs());
                self.line(ind, &format!("{target} = {f};"));
                Ok(())
            }
            Value::Null => {
                self.null_into(target, c, ind);
                Ok(())
            }
            Value::Block(b) => {
                let delivery = self.delivery_block(b);
                self.in_delivery += u32::from(delivery);
                let r = self.assign_seq(&b.operators, target, c, ind);
                self.in_delivery -= u32::from(delivery);
                r
            }
            Value::Insert(ops) => self.assign_seq(ops, target, c, ind),
            Value::If(cond, t, e) => self.assign_if(cond, t, e, target, c, ind),
            Value::Tuple(vals) => self.assign_tuple(vals, target, c, ind),
            v @ (Value::Return(_) | Value::Break(_) | Value::Continue(_)) => self.stmt(v, ind),
            // A self tail call's loop (`opt::tail_self`) leaves only by a `return`: it has no
            // value to put anywhere.
            v @ Value::Loop(lp) if lp.name == "tail_self" => self.stmt(v, ind),
            // @PLN204 — a value stored into a 32-bit local is narrowed, so an operation of two
            // 32-bit operands it stores is the 32-bit operation (`narrow32`): a loop's
            // `i = i + 1` runs in `int32_t`.
            v @ (Value::Call(..) | Value::Int(_)) if c == CType::Int32 => {
                let e = self.narrow32(v, ind)?;
                let code = as_int32(e)?;
                self.line(ind, &format!("{target} = {code};"));
                Ok(())
            }
            v => {
                let e = self.expr(v, ind)?;
                // A temporary tuple that owns texts keeps them — its buffers are reused and the
                // epilogue frees them — so the target takes copies; a call's result moves.
                if let CType::Tuple(id) = c
                    && self.cx.tuple_has_text(id)
                    && self.temps.iter().any(|(t, _)| *t == e.code)
                {
                    self.copy_member(&e.code, target, c, ind);
                    return Ok(());
                }
                if let CType::Tuple(id) = c
                    && self.cx.tuple_has_text(id)
                    && self.frees_old_tuple
                {
                    return self.move_tuple_in(e, target, id, ind);
                }
                // A text value held in a statement temporary (a call's fresh result) moves into
                // the target: the temporary is released at the statement's end and nothing else
                // names it, so the target takes its buffer instead of a copy.
                // `LOFT_NO_C_TEXT_MOVE=1` copies.
                if c == CType::Text
                    && let Some(t) = self.pending_text_temp(&e.code)
                {
                    self.line(ind, &format!("loft_text_move(cx, &{target}, &{t});"));
                    return Ok(());
                }
                // `@FR-R-BufferReturn`'s bind clause: the target takes the call site's own buffer;
                // the next call at the site starts that buffer empty either way.
                if c == CType::Text
                    && let Some(w) = e
                        .code
                        .strip_prefix("loft_view(cx, &")
                        .and_then(|r| r.strip_suffix(')'))
                    && self.pending_work.iter().any(|p| p == w)
                    && w != target
                {
                    self.line(ind, &format!("loft_text_move(cx, &{target}, &{w});"));
                    // @decline-owed: a callee with more than one `&text` parameter, or a
                    //   `return` or tail that is not the buffer, a block ending in it or the
                    //   null text (`answers_work`); a signature the twin does not take
                    //   (`plain_params`); a buffer argument that is no plain place; a native; a
                    //   call that takes another twin; for the bind, a buffer that is not the
                    //   call site's own or is the target itself
                    crate::rewrite_census::fired("R-BufferReturn/bind", 1);
                    return Ok(());
                }
                let s = match c {
                    CType::Text => format!("loft_text_set(cx, &{target}, {});", as_view(e)?),
                    CType::Void => format!("{};", e.code),
                    c => {
                        // An arm that keeps the value (`lo = if lo < 0 { lo + n } else { lo }`)
                        // assigns the target to itself: nothing to write.
                        let value = as_shape(self.cx, e, c)?;
                        if value == target {
                            return Ok(());
                        }
                        format!("{target} = {value};")
                    }
                };
                self.line(ind, &s);
                Ok(())
            }
        }
    }

    /// A call's tuple `e` moved into the owned tuple local `target`, which may still hold the
    /// texts of the value it had (a loop body's local, every pass after the first): those are
    /// freed once the call has run — it may read them — and before the move (loft#2201).
    fn move_tuple_in(&mut self, e: E, target: &str, id: u32, ind: usize) -> Result<(), String> {
        let c = CType::Tuple(id);
        let mut old = Vec::new();
        self.tuple_text_leaves(target, id, &mut old);
        let mut frees = String::new();
        for t in &old {
            let _ = write!(frees, " loft_text_free(cx, &{t});");
        }
        let value = as_shape(self.cx, e, c)?;
        self.line(
            ind,
            &format!(
                "{{ {} mv = {value};{frees} {target} = mv; }}",
                held(self.cx, c)
            ),
        );
        Ok(())
    }

    /// A tuple literal into `target`, of shape `c`.
    fn assign_tuple(
        &mut self,
        vals: &[Value],
        target: &str,
        c: CType,
        ind: usize,
    ) -> Result<(), String> {
        let CType::Tuple(id) = c else {
            return Err("a tuple literal into a non-tuple".into());
        };
        let shapes = self.cx.tuple_shapes(id);
        if shapes.len() != vals.len() {
            return Err("a tuple literal of another arity".into());
        }
        // Every element is evaluated before any is stored, as the bytecode pushes them
        // all first: `s = (s.1, s.0)` reads the old members.  A literal reads nothing.
        let constant = |x: &Value| {
            matches!(
                x.unspan(),
                Value::Int(_)
                    | Value::Long(_)
                    | Value::Float(_)
                    | Value::Single(_)
                    | Value::Boolean(_)
                    | Value::Text(_)
                    | Value::Null
            )
        };
        if vals.len() > 1 && !vals.iter().all(constant) {
            let mut held = Vec::with_capacity(vals.len());
            for (x, s) in vals.iter().zip(&shapes) {
                let t = self.temp(*s);
                self.assign(x, &t, *s, ind)?;
                held.push(t);
            }
            for (i, (t, s)) in held.iter().zip(shapes).enumerate() {
                self.copy_member(t, &format!("{target}.f{i}"), s, ind);
            }
            return Ok(());
        }
        for (i, (x, s)) in vals.iter().zip(shapes).enumerate() {
            self.assign(x, &format!("{target}.f{i}"), s, ind)?;
        }
        Ok(())
    }

    fn assign_seq(
        &mut self,
        ops: &[Value],
        target: &str,
        c: CType,
        ind: usize,
    ) -> Result<(), String> {
        if self.tail_capture(ops).is_some() {
            return self.ops_stmt(ops, ind);
        }
        // The value is the last operator that is not a free: frees after it run once it is
        // taken, as they run under it on the bytecode's evaluation stack.  A `Set` has no value,
        // so the reset that follows a free (`__disp = OpNullRefSentinel()`) is one of them.
        let at = ops
            .iter()
            .enumerate()
            .rposition(|(i, o)| {
                // The place of a release the take-over after it decides.
                let released_after =
                    matches!(o.unspan(), Value::Null) && ops.get(i + 1).is_some_and(is_takeover);
                !matches!(o.unspan(), Value::Line(_) | Value::Set(..))
                    && !self.is_free(o)
                    && !self.yields_nothing(o)
                    && !released_after
            })
            .ok_or("a value block with no value")?;
        // The statements before the value are a statement list like any other, walked by the
        // one list walker (`stmts_in`), so every per-list fact holds there too: a range end's
        // length, the peel seeds, the held record pointers, the push runs.  What the list binds
        // — a view (`@FR-R-View`), a record pointer, a grid bind — serves the value as well, so
        // it closes after the value, with the block (`stmts` closes it at the list's end).
        let frames = self.headers.len();
        let held = self.rec_ptrs.len();
        let binds = self.grid_binds.len();
        let r = (|| {
            self.stmts_upto(ops, at, ind)?;
            self.assign(&ops[at], target, c, ind)?;
            self.flush(ind);
            ops[at + 1..].iter().try_for_each(|o| self.stmt(o, ind))
        })();
        self.grid_binds.truncate(binds);
        self.rec_ptrs.truncate(held);
        self.headers.truncate(frames.min(self.headers.len()));
        r
    }

    /// `to = from` for a value of shape `c` at two C places: a text copied, a tuple member by
    /// member at any depth (its texts the destination's own), anything else assigned.
    pub(super) fn copy_member(&mut self, from: &str, to: &str, c: CType, ind: usize) {
        match c {
            CType::Text => self.line(
                ind,
                &format!("loft_text_set(cx, &{to}, loft_view(cx, &{from}));"),
            ),
            CType::Tuple(id) => {
                for (j, e) in self.cx.tuple_shapes(id).into_iter().enumerate() {
                    self.copy_member(&format!("{from}.f{j}"), &format!("{to}.f{j}"), e, ind);
                }
            }
            _ => self.line(ind, &format!("{to} = {from};")),
        }
    }

    /// `t = null` for a tuple whose texts stay where they are: every member but a text set to
    /// its null, so the text buffers are reused rather than lost.
    fn null_tuple_keeping_texts(&mut self, t: &str, c: CType, ind: usize) {
        match c {
            CType::Text => {}
            CType::Tuple(id) => {
                for (j, e) in self.cx.tuple_shapes(id).into_iter().enumerate() {
                    self.null_tuple_keeping_texts(&format!("{t}.f{j}"), e, ind);
                }
            }
            other => {
                let init = self.cx.initial(other);
                self.line(
                    ind,
                    &format!("{t} = ({}) {init};", super::held(self.cx, other)),
                );
            }
        }
    }

    /// Every text a tuple of struct `id` at C place `at` holds, nested tuples included.
    pub(super) fn tuple_text_leaves(&self, at: &str, id: u32, out: &mut Vec<String>) {
        for (j, e) in self.cx.tuple_shapes(id).into_iter().enumerate() {
            match e {
                CType::Text => out.push(format!("{at}.f{j}")),
                CType::Tuple(inner) => self.tuple_text_leaves(&format!("{at}.f{j}"), inner, out),
                _ => {}
            }
        }
    }

    /// `var = x` on a store link: a re-point takes the new place, anything else is written
    /// through the place (`link_set_repoints` tells them apart, as for the bytecode).
    fn store_link_set(&mut self, var: u16, x: &Value, ind: usize) -> Result<(), String> {
        if crate::scopes::link_set_repoints(self.cx.data, self.vars, var, x) {
            self.bound[var as usize] = true;
            let name = var_name(self.cx, self.d, var);
            let e = self.expr(x, ind)?;
            self.line(ind, &format!("{name} = {};", as_ref(e)?));
            self.flush(ind);
            return Ok(());
        }
        let write = self.link_access(var, Some(x))?;
        self.stmt(&write, ind)
    }

    /// The read (`value` none) or the write of store link `v`, as the operator the bytecode
    /// uses through the link's `DbRef`: the place's own get or set, a narrow integer's with its
    /// `min`, on `OpVarRef(v)` — the place itself.
    fn link_access(&self, v: u16, value: Option<&Value>) -> Result<Value, String> {
        use crate::data::Type;
        let tp = match self.vars.tp(v).base() {
            Type::RefVar(tp) => tp,
            _ if self.room(v).is_some() => self.vars.tp(v),
            _ => return Err("a store link that is not a link".into()),
        };
        let narrow = crate::data::NarrowSlot::of_type(tp);
        let (get, set) = match tp.base() {
            Type::Integer(_) if narrow.is_some() => {
                let n = narrow.expect("checked");
                (n.get_op(), n.set_op())
            }
            Type::Integer(_) => ("OpGetInt", "OpSetInt"),
            Type::Character => ("OpGetCharacter", "OpSetCharacter"),
            Type::Single => ("OpGetSingle", "OpSetSingle"),
            Type::Float => ("OpGetFloat", "OpSetFloat"),
            Type::Boolean => ("OpGetBoolean", "OpSetBoolean"),
            Type::Enum(_, false, _) => ("OpGetEnum", "OpSetEnum"),
            Type::Text(_) => ("OpGetText", "OpSetText"),
            _ => return Err("a store link of this kind".into()),
        };
        let data = self.cx.data;
        let op = data.def_nr(if value.is_some() { set } else { get });
        let place = Value::Call(data.def_nr("OpVarRef"), vec![Value::Var(v)]);
        let mut args = vec![place, Value::Int(0)];
        // A narrow kind's ops take the `min` after the field (`OpGetByte(r, fld, min)`).
        if data.def(op).attributes().len() == if value.is_some() { 4 } else { 3 } {
            args.push(Value::Int(narrow.map_or(0, |n| n.min)));
        }
        if let Some(x) = value {
            args.push(x.clone());
        }
        Ok(Value::Call(op, args))
    }

    /// The typed null of an operand of type `tp`, as an operator call, or `None` for a type
    /// whose null the bytecode does not push as one value.
    fn typed_null(&self, tp: &crate::data::Type) -> Option<Value> {
        use crate::data::Type;
        let op = match tp.base() {
            Type::Integer(..) => "OpConvIntFromNull",
            Type::Float => "OpConvFloatFromNull",
            Type::Single => "OpConvSingleFromNull",
            Type::Text(_) => "OpConvTextFromNull",
            Type::Boolean => "OpConvBoolFromNull",
            Type::Character => "OpConvCharacterFromNull",
            Type::Reference(..)
            | Type::Vector(..)
            | Type::Sorted(..)
            | Type::Hash(..)
            | Type::Index(..)
            | Type::Radix(..)
            | Type::Trie(..)
            | Type::Enum(_, true, _)
            | Type::Iterator(..) => "OpNullRefSentinel",
            _ => return None,
        };
        let nr = self.cx.data.def_nr(op);
        (nr < self.cx.data.definitions()).then(|| Value::Call(nr, Vec::new()))
    }

    /// The C shape a call through function value `v` answers.
    fn call_ref_shape(&self, v: u16) -> Result<CType, String> {
        match self.vars.tp(v).base() {
            crate::data::Type::Function(_, ret, ..) => self
                .cx
                .ctype(ret)
                .ok_or_else(|| format!("a function value returning {}", type_word(ret))),
            _ => Err("a call through a value that is not a function".into()),
        }
    }

    /// The C shape `v` evaluates to, when it is a compound the caller must hold.
    fn shape_of(&self, v: &Value) -> Result<CType, String> {
        let cx = self.cx;
        match v.unspan() {
            Value::Block(b) if b.name == "place_ref_ret" => Ok(self.ret),
            Value::Block(b) if b.name == "place_ref_call" => cx
                .ctype(b.result.peel_link())
                .ok_or_else(|| format!("a block of type {}", type_word(&b.result))),
            Value::Block(b) => cx
                .ctype(&b.result)
                .ok_or_else(|| format!("a block of type {}", type_word(&b.result))),
            Value::Insert(ops) => ops.last().map_or(Ok(CType::Void), |l| self.shape_of(l)),
            Value::If(_, t, e) => match self.shape_of(t) {
                Ok(CType::Void) | Err(_) => self.shape_of(e),
                ok => ok,
            },
            // @PLN217 — in a 32-bit build a literal that fits `i32` is an `int32_t`, as the
            // parameter, result and tuple member it lands in are (`Ctx::ctype`); a 64-bit
            // literal (`123l`, `Value::Long`) stays 64-bit.
            Value::Int(n) if super::width32_c() && *n != i32::MIN => Ok(CType::Int32),
            Value::Int(_) | Value::Long(_) => Ok(CType::Int),
            Value::Enum(..) => Ok(CType::Enum),
            Value::Float(_) => Ok(CType::Float),
            Value::Single(_) => Ok(CType::Single),
            Value::Boolean(_) => Ok(CType::Bool),
            Value::Text(_) => Ok(CType::Text),
            Value::Var(v) => Ok(self.shapes[*v as usize]),
            Value::FnRef(..) => Ok(CType::Fn),
            Value::FnRefDnr(_) => Ok(CType::Int),
            Value::CallRef(v, _) => self.call_ref_shape(*v),
            Value::TupleGet(v, i) => match self.shapes[*v as usize] {
                CType::Tuple(id) => cx
                    .tuple_shapes(id)
                    .get(*i as usize)
                    .copied()
                    .ok_or_else(|| "a tuple index out of range".into()),
                _ => Err("a tuple read of a non-tuple".into()),
            },
            Value::Tuple(vals) => {
                let shapes = vals
                    .iter()
                    .map(|x| self.shape_of(x))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(CType::Tuple(cx.tuple_id(shapes)))
            }
            Value::Call(d, _) if !is_operator(cx.data, *d) => {
                let tp = cx.data.def(*d).returned();
                cx.return_ctype(*d, 0)
                    .ok_or_else(|| format!("a call returning {}", type_word(tp)))
            }
            Value::Call(d, _) => {
                let name = cx.data.def(*d).name();
                op_shape(name).ok_or_else(|| format!("operator {name}"))
            }
            other => Err(unsupported(other)),
        }
    }

    /// A C expression for `v`'s value; the statements it needs are emitted first.
    fn expr(&mut self, v: &Value, ind: usize) -> Result<E, String> {
        if !self.sticky.is_empty()
            && let Value::Var(w) = v.unspan()
            && let Some(read) = self.sticky_read(*w)
        {
            return Ok(E::new(read, K::Int));
        }
        if self.invariants.iter().any(|f| !f.is_empty())
            && let Some(memo) = self.invariant_of(v)
        {
            return self.invariant_use(&memo, ind);
        }
        // `@FR-E-Report` — a located value reports a fault in it at its own line; the value
        // is written as before, only the site changes.
        if let Some(pos) = innermost_span(v) {
            return self.in_span(&pos, |s| s.expr_value(v, ind));
        }
        self.expr_value(v, ind)
    }

    /// [`Self::expr`] once no loop invariant holds the value.
    #[expect(clippy::too_many_lines, reason = "one arm per IR node a value can be")]
    fn expr_value(&mut self, v: &Value, ind: usize) -> Result<E, String> {
        match v.unspan() {
            Value::RawExpr(code) if self.raw.contains_key(code) => {
                Ok(E::new(code.clone(), self.raw[code]))
            }
            Value::Int(i) => Ok(E::new(format!("INT64_C({i})"), K::Int)),
            Value::Long(l) if *l == i64::MIN => Ok(E::new("LOFT_NULL", K::Int)),
            Value::Long(l) => Ok(E::new(c_long(*l), K::Int)),
            Value::Boolean(b) => Ok(E::new(if *b { "1" } else { "0" }, K::Cond)),
            Value::Enum(v, _) => Ok(E::new(format!("(uint8_t) {v}"), K::Enum)),
            Value::Float(f) => Ok(E::new(
                format!("loft_f64(cx, UINT64_C({:#x}))", f.to_bits()),
                K::Float,
            )),
            Value::Single(f) => Ok(E::new(
                format!("loft_f32(cx, UINT32_C({:#x}))", f.to_bits()),
                K::Single,
            )),
            Value::Text(s) => Ok(E::new(
                format!("loft_lit(cx, {}, {})", c_string(s), s.len()),
                K::View,
            )),
            // `@FR-R-Apart` instance 4: an apart value is its buffers — what a twin call takes, and
            // a C type error anywhere a record was meant.
            Value::Var(var) if let Some(buf) = self.apr_buf(*var) => Ok(E::new(buf, K::Ref)),
            Value::Var(var) if self.tr.is_some() && self.tr_text_lift(*var).is_some() => {
                let src = self.tr_text_lift(*var).cloned().ok_or("a text lift")?;
                self.expr(&src, ind)
            }
            // `@FR-R-Transient`: a transient value read where a store value is meant.
            Value::Var(var)
                if self.tr_is(*var) || (self.tr_dead(*var) && !self.params[*var as usize]) =>
            {
                Err(format!(
                    "a transient value read as a store value (`{}`)",
                    self.vars.name(*var)
                ))
            }
            Value::Var(var) if self.apv_vec(*var) => Ok(E::new(format!("loft_apv{var}"), K::Ref)),
            Value::Var(var) if let Some(val) = self.av_val(*var) => Ok(E::new(val, K::Ref)),
            // A link to a field or element reads that place at each use (`@FR-B-Ref-Read`).
            Value::Var(var) if self.store_links[*var as usize] => {
                let read = self.link_access(*var, None)?;
                self.expr(&read, ind)
            }
            Value::Var(var) => {
                self.take_members(*var, ind);
                let name = self.var(*var);
                Ok(match self.shapes[*var as usize] {
                    CType::Text if self.text_held(*var) => {
                        E::new(format!("loft_view(cx, &{name})"), K::View)
                    }
                    CType::Void => return Err("a void variable".into()),
                    c => E::new(name, kind_of(c)),
                })
            }
            Value::TupleGet(var, i) => {
                let c = self.shape_of(&Value::TupleGet(*var, *i))?;
                if let Some((m, at)) = self
                    .roomed_members(*var)
                    .into_iter()
                    .find(|(m, _)| m.i == *i)
                {
                    return Ok(E::new(m.read(&at), kind_of(c)));
                }
                let place = format!("{}.f{i}", self.var(*var));
                if c == CType::Text {
                    return Ok(E::new(format!("loft_view(cx, &{place})"), K::View));
                }
                Ok(E::new(place, kind_of(c)))
            }
            Value::Call(d, args) => {
                // `@FR-R-DecodeView`'s structure clause: a read of a position.
                if let Some(e) = self.ps_operator(*d, args, ind)? {
                    return Ok(e);
                }
                // `@FR-R-DecodeView`: a span field's write, a span text's read.
                if let Some(e) = self.dv_operator(*d, args, ind)? {
                    return Ok(e);
                }
                // `@FR-R-Apart` instance 3: an apart vector's element, push, length or clear.
                if let Some(e) = self.apv_operator(self.cx.data.def(*d).name(), v, args, ind)? {
                    return Ok(e);
                }
                // Instance 2: an element of a record held as a value, its length, its free.
                if let Some(e) = self.av_operator(v, ind)? {
                    return Ok(e);
                }
                self.call(*d, args, ind)
            }
            Value::CallRef(v, args) => self.call_ref(*v, args, ind),
            // The definition number a function value names, as an integer.
            Value::FnRefDnr(v) => Ok(E::new(format!("{}.d", self.var(*v)), K::Int)),
            Value::FnRef(d, clos, _) => {
                let f = self.cx.fn_value(d.unsigned_abs());
                if *clos == u16::MAX {
                    Ok(E::new(f, K::Fn))
                } else {
                    Ok(E::new(
                        format!(
                            "loft_fn_make(cx, {}, {})",
                            self.cx.fn_number(d.unsigned_abs()),
                            self.var(*clos)
                        ),
                        K::Fn,
                    ))
                }
            }
            Value::Block(b) if self.tr.is_some() && self.tr_text_copy(b).is_some() => {
                let src = self.tr_text_copy(b).cloned().ok_or("a text copy")?;
                self.expr(&src, ind)
            }
            compound @ (Value::Block(_) | Value::Insert(_) | Value::If(..) | Value::Tuple(_)) => {
                if let Some(e) = self.view_choice(compound, ind)? {
                    return Ok(e);
                }
                let c = self.shape_of(compound)?;
                if c == CType::Text
                    && let Some(e) = self.nested(|w| w.text_tail_view(compound, ind))?
                {
                    return Ok(e);
                }
                self.nested(|w| {
                    if c == CType::Void {
                        w.stmt(compound, ind)?;
                        Ok(E::new("(void) 0", K::Void))
                    } else {
                        let t = w.temp(c);
                        w.assign(compound, &t, c, ind)?;
                        Ok(w.held(t, c))
                    }
                })
            }
            Value::Null => Err("a null without a type".into()),
            other => Err(unsupported(other)),
        }
    }

    /// `@FR-R-TextBorrow`'s discharge clause, its value: a text choice between views —
    /// `if c { a } else { b }`, as a `?` discharge writes it, or as a text value chooses between
    /// pieces (`out += if last { "=" } else { chars[k..k + 1] }`) — where each arm is a literal,
    /// a borrowed text variable, or a slice of one of those or of a plain text parameter: the
    /// view it picks, the bytes the arm's own, valid as long as that text is, so nothing is
    /// copied.  Each arm is written in its own branch, so the arm not taken computes nothing.
    /// `None` for any other compound.  `LOFT_NO_VIEW_CHOICE_SLICE=1` keeps a slice arm's copy.
    fn view_choice(&mut self, compound: &Value, ind: usize) -> Result<Option<E>, String> {
        let (pre, last): (&[Value], &Value) = match compound.unspan() {
            Value::Block(block) => match block.operators.split_last() {
                Some((value, stmts)) => (stmts, value),
                None => return Ok(None),
            },
            other => (&[], other),
        };
        let Value::If(cond, then, other) = last.unspan() else {
            return Ok(None);
        };
        let slices =
            !crate::env_once!(std::env::var("LOFT_NO_VIEW_CHOICE_SLICE").is_ok_and(|v| v != "0"));
        let (then, other) = (Self::arm_value(then), Self::arm_value(other));
        if !self.viewable_arm(then, slices) || !self.viewable_arm(other, slices) {
            return Ok(None);
        }
        // The block's own statements first — the discharge's bind of the variable it tests.
        for op in pre {
            self.stmt(op, ind)?;
        }
        let test = self.expr(cond, ind)?;
        let test = as_cond(test)?;
        let view = format!("tv{}", self.decls.len() + 1);
        self.decls.push(format!("loft_str {view} = {{ 0, 0 }};"));
        // One pair of parentheses: clang's `-Wparentheses-equality` refuses `if ((a == b))`
        // under `-DLOFT_STRICT`'s `-Werror`.
        self.line(ind, &format!("if ({}) {{", bare(&test)));
        let then = self.expr(then, ind + 1)?;
        self.line(ind + 1, &format!("{view} = {};", as_view(then)?));
        self.line(ind, "} else {");
        let other = self.expr(other, ind + 1)?;
        self.line(ind + 1, &format!("{view} = {};", as_view(other)?));
        self.line(ind, "}");
        Ok(Some(E::new(view, K::View)))
    }

    /// An arm's value: the arm itself, or the one value a block holds beside its line marks.
    fn arm_value(arm: &Value) -> &Value {
        if let Value::Block(b) = arm.unspan() {
            let mut ops = b
                .operators
                .iter()
                .filter(|o| !matches!(o.unspan(), Value::Line(_)));
            if let (Some(only), None) = (ops.next(), ops.next()) {
                return only;
            }
        }
        arm
    }

    /// An arm `view_choice` reads as a view: a literal, a borrowed text variable, or — with
    /// `slices` — a slice of a literal, a borrowed text variable or a plain text parameter,
    /// whose bounds are scalars.
    fn viewable_arm(&self, arm: &Value, slices: bool) -> bool {
        let source = |v: &Value| match v.unspan() {
            Value::Text(_) => true,
            Value::Var(var) => {
                let i = *var as usize;
                self.shapes[i] == CType::Text
                    && (self.borrowed[i]
                        || (self.vars.is_argument(*var)
                            && !matches!(self.vars.tp(*var).base(), crate::data::Type::RefVar(_))))
            }
            _ => false,
        };
        match arm.unspan() {
            Value::Text(_) => true,
            Value::Var(var) => {
                self.shapes[*var as usize] == CType::Text && self.borrowed[*var as usize]
            }
            Value::Call(d, args)
                if slices && self.cx.data.def(*d).name() == "OpGetTextSub" && args.len() == 3 =>
            {
                source(&args[0])
            }
            _ => false,
        }
    }

    /// Statements written inside an expression: they free only the temporaries they make, as
    /// the enclosing expression's are still to be read once they are done.
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        let outer = std::mem::take(&mut self.pending);
        let r = f(self);
        let inner = std::mem::replace(&mut self.pending, outer);
        self.pending.extend(inner);
        r
    }

    /// A text value block whose value is a text local the block leaves alone after it — the
    /// work text a call or a format fills, `{ w = f(…); w }` — is that local's view, as a plain
    /// read of it is, instead of a copy into a temporary: the block's statements run, then its
    /// frees, none of which names the local.  `arg_with` guards the view as it guards a read of
    /// the local.  `None` for every other block, and under `LOFT_NO_C_TAIL_VIEW=1`.
    fn text_tail_view(&mut self, block: &Value, ind: usize) -> Result<Option<E>, String> {
        let Value::Block(bl) = block.unspan() else {
            return Ok(None);
        };
        if std::env::var("LOFT_NO_C_TAIL_VIEW").is_ok_and(|flag| flag != "0") {
            return Ok(None);
        }
        let ops = &bl.operators;
        if self.tail_capture(ops).is_some() {
            return Ok(None);
        }
        let Some(at) = ops.iter().rposition(|o| {
            !matches!(o.unspan(), Value::Line(_) | Value::Set(..)) && !self.is_free(o)
        }) else {
            return Ok(None);
        };
        let Value::Var(work) = ops[at].unspan() else {
            return Ok(None);
        };
        let work = *work;
        if !self.text_held(work)
            || ops[at + 1..]
                .iter()
                .any(|o| o.any_node(&mut |n| matches!(n, Value::Var(x) if *x == work)))
        {
            return Ok(None);
        }
        let frames = self.headers.len();
        let r = (|| -> Result<E, String> {
            for i in 0..at {
                self.stmt(&ops[i], ind)?;
                self.bind_view_header(ops, i, ind);
            }
            let tail = self.expr(&ops[at], ind)?;
            self.flush(ind);
            ops[at + 1..].iter().try_for_each(|o| self.stmt(o, ind))?;
            Ok(tail)
        })();
        self.headers.truncate(frames.min(self.headers.len()));
        let view = r?;
        if view.kind != K::View {
            return Err("a text block's tail read as no view".into());
        }
        Ok(Some(view))
    }

    /// The statement temporary an expression `code` reads, when it is exactly a view of an owned
    /// text temporary this statement made ([`Self::held`]) — a value nothing else names, which a
    /// text target may take by a move.  `None` under `LOFT_NO_C_TEXT_MOVE=1`.
    fn pending_text_temp(&self, code: &str) -> Option<String> {
        let t = code.strip_prefix("loft_view(cx, &")?.strip_suffix(')')?;
        if !self.pending.iter().any(|p| p == t)
            || !self.temps.iter().any(|(n, c)| n == t && *c == CType::Text)
            || std::env::var("LOFT_NO_C_TEXT_MOVE").is_ok_and(|v| v != "0")
        {
            return None;
        }
        Some(t.to_string())
    }

    /// The expression reading temporary `t` of shape `c`.
    fn held(&mut self, t: String, c: CType) -> E {
        match c {
            CType::Text => {
                self.pending.push(t.clone());
                E::new(format!("loft_view(cx, &{t})"), K::View)
            }
            CType::Void => E::new("(void) 0", K::Void),
            c => E::new(t, kind_of(c)),
        }
    }

    /// The name of the text local `v` an operator writes into.
    fn text_dest(&self, v: &Value) -> Result<String, String> {
        match v.unspan() {
            Value::Var(var) if self.work_alias.as_ref().is_some_and(|(w, _)| w == var) => Ok(self
                .work_alias
                .as_ref()
                .map(|(_, d)| d.clone())
                .unwrap_or_default()),
            Value::Var(var) if self.text_held(*var) => Ok(self.var(*var)),
            Value::TupleGet(var, i)
                if matches!(self.shapes[*var as usize], CType::Tuple(id)
                    if self.cx.tuple_shapes(id).get(*i as usize) == Some(&CType::Text)) =>
            {
                Ok(format!("{}.f{i}", self.var(*var)))
            }
            Value::Var(var) => Err(format!(
                "a text operator writing into a {:?} variable",
                self.shapes[*var as usize]
            )),
            other => Err(format!(
                "a text operator writing into {}",
                unsupported(other)
            )),
        }
    }

    /// Evaluate `args` in order: anything but a variable or a literal goes into a temporary
    /// first, because C leaves the order of a call's arguments open and loft does not.
    ///
    /// A variable is read in place unless a later operand may write it (@FR-E-Left: an
    /// operand is read before a later operand writes) — then it is read into a temporary too.
    fn args<V: Borrow<Value>>(&mut self, args: &[V], ind: usize) -> Result<Vec<E>, String> {
        (0..args.len()).map(|i| self.arg(args, i, ind)).collect()
    }

    /// The operands of a text VALUE op (`@FR-R-TextBorrow`: one that reads its operands at once
    /// and writes no store), as `args` evaluates them — except that a text field read no later
    /// operand can disturb (`may_write`) is the field's bytes where the store holds them, as
    /// native's `&str` operand is, not a copy: nothing between the read and the op can grow,
    /// free or rewrite that store.
    /// `LOFT_NO_FIELD_VIEW=1` copies every such field again.
    fn text_reads<V: Borrow<Value>>(&mut self, args: &[V], ind: usize) -> Result<Vec<E>, String> {
        let off = no_field_view();
        (0..args.len())
            .map(|i| {
                let later_writes = args[i + 1..].iter().any(|b| self.may_write(b.borrow()));
                self.text_read(args[i].borrow(), later_writes, off, ind)
            })
            .collect()
    }

    /// One operand of `text_reads`: `later_writes` says whether an operand after it may write.
    fn text_read(
        &mut self,
        a: &Value,
        later_writes: bool,
        off: bool,
        ind: usize,
    ) -> Result<E, String> {
        let data = self.cx.data;
        let field = !off
            && matches!(a.unspan(), Value::Call(d, xs)
            if xs.len() == 2 && data.def(*d).name() == "OpGetText");
        if !field || later_writes {
            return self.arg_with(a, later_writes, ind);
        }
        self.field_view = true;
        let e = self.expr(a, ind);
        self.field_view = false;
        e
    }

    /// Operand `i` of `args`, evaluated in order: a value a later operand may change is held
    /// in a temporary.
    fn arg<V: Borrow<Value>>(&mut self, args: &[V], i: usize, ind: usize) -> Result<E, String> {
        let operand = args[i].borrow();
        let later_writes = args[i + 1..].iter().any(|later| match operand.unspan() {
            Value::Var(x) => self.may_write_var(later.borrow(), *x),
            _ => self.may_write(later.borrow()),
        });
        self.arg_with(operand, later_writes, ind)
    }

    /// May evaluating `v` write variable `x`?  `@FR-E-Left` asks it of each variable operand:
    /// a later operand that never names `x` — a `??` block binding its own temporaries, a call
    /// `x` is not handed to — cannot write a local of this frame, which no other name reaches.
    /// A parameter may share what it names with another reference, a `&` local (`r = &x`)
    /// reads the place another name writes (@PLN236 P15-D5: `r + wi(x)` read `r` after the
    /// call), a borrowed text views bytes another name may rewrite (unless it only ever holds
    /// a literal), and a call through a function value may reach a captured `x`; each keeps
    /// `may_write`'s answer.  `LOFT_NO_OPERAND_VAR_WRITE=1` asks `may_write` for every operand;
    /// `LOFT_NO_OPERAND_LINK_WRITE=1` reads a `&` local in place again.
    fn may_write_var(&self, v: &Value, x: u16) -> bool {
        if !self.may_write(v) {
            return false;
        }
        // A borrowed text is a view of bytes another name may rewrite — unless every bind of
        // it is a literal.
        if self.vars.is_argument(x)
            || (matches!(self.vars.tp(x).base(), crate::data::Type::RefVar(_))
                && crate::keys::operand_link_write_enabled())
            || (self.borrowed.get(x as usize).copied().unwrap_or(false)
                && !self.literal_views.contains(&x))
            || std::env::var("LOFT_NO_OPERAND_VAR_WRITE").is_ok_and(|s| s != "0")
        {
            return true;
        }
        let mut hit = false;
        v.walk(&mut |n| {
            if matches!(n, Value::Var(y) | Value::Set(y, _) if *y == x)
                || matches!(n, Value::CallRef(..))
            {
                hit = true;
            }
        });
        hit
    }

    /// Operand `operand`, evaluated as `arg` does; `later_writes` says whether an operand after
    /// it may write.  The operand is the IR node itself, never a copy: a rewrite keyed on a
    /// node's address (`@FR-R-GuardedChain`'s admitted operators) must meet the node it admitted.
    fn arg_with(&mut self, operand: &Value, later_writes: bool, ind: usize) -> Result<E, String> {
        let value = self.expr(operand, ind)?;
        // A text block's tail view (`text_tail_view`) reads a local, as a variable operand does.
        let reads_local = match operand.unspan() {
            Value::Var(_) => true,
            Value::Block(_) => {
                value.kind == K::View && self.pending_text_temp(&value.code).is_none()
            }
            _ => false,
        };
        if later_writes && reads_local && value.kind == K::View {
            let temp = self.temp(CType::Text);
            self.line(ind, &format!("loft_text_set(cx, &{temp}, {});", value.code));
            return Ok(self.held(temp, CType::Text));
        }
        let simple = match operand.unspan() {
            Value::Var(_) => !later_writes,
            Value::Int(_) | Value::Long(_) | Value::Boolean(_) | Value::Text(_) => true,
            _ => false,
        };
        // A temporary is already stable — and a second one would share the texts a tuple
        // temporary owns, which the epilogue frees through each.
        if simple
            || matches!(value.kind, K::View | K::Void)
            || self.temps.iter().any(|(t, _)| *t == value.code)
        {
            return Ok(value);
        }
        let (shape, code) = match value.kind {
            K::Int => (CType::Int, value.code),
            K::Int32 => (CType::Int32, value.code),
            K::Ref => (CType::Ref, value.code),
            K::Tup(id) => (CType::Tuple(id), value.code),
            K::Enum => (CType::Enum, value.code),
            K::Float => (CType::Float, value.code),
            K::Single => (CType::Single, value.code),
            K::Char => (CType::Char, value.code),
            K::Fn => (CType::Fn, value.code),
            K::Ptr(lt) => (CType::Ptr(lt), value.code),
            _ => (CType::Bool, as_bool(value)?),
        };
        let temp = self.temp(shape);
        if let CType::Tuple(id) = shape
            && matches!(operand.unspan(), Value::Var(_))
            && self.cx.tuple_has_text(id)
        {
            // The variable keeps its texts; the temporary owns copies, which it frees.
            self.copy_tuple_members(&temp, &code, id, ind);
        } else {
            self.line(ind, &format!("{temp} = {code};"));
        }
        Ok(E::new(temp, kind_of(shape)))
    }

    /// The tuple `from` copied into `to`, member by member, its texts as copies of their own.
    fn copy_tuple_members(&mut self, to: &str, from: &str, id: u32, ind: usize) {
        for (i, shape) in self.cx.tuple_shapes(id).into_iter().enumerate() {
            let (to, from) = (format!("{to}.f{i}"), format!("{from}.f{i}"));
            match shape {
                CType::Text => {
                    self.line(
                        ind,
                        &format!("loft_text_set(cx, &{to}, loft_view(cx, &{from}));"),
                    );
                }
                CType::Tuple(inner) => self.copy_tuple_members(&to, &from, inner, ind),
                _ => self.line(ind, &format!("{to} = {from};")),
            }
        }
    }

    /// May evaluating `v` write a variable?  A statement, a block or a call that is not a
    /// pure operator may; a conservative answer only costs a temporary.
    /// Are a call's tuple arguments read after its other arguments ([`Self::call`])?  When some
    /// other argument may write, every tuple argument only reads — variables and literals
    /// combined by the reading operators — and no other argument assigns a variable a tuple
    /// argument names.
    fn vr_args_after(&self, args: &[Value], tuple_params: &[(usize, u16, bool)]) -> bool {
        if tuple_params.is_empty() {
            return false;
        }
        let is_tuple = |j: usize| tuple_params.iter().any(|(t, _, _)| *t == j);
        let writer = args
            .iter()
            .enumerate()
            .any(|(j, a)| !is_tuple(j) && self.may_write(a));
        if !writer {
            return false;
        }
        let mut named = Vec::new();
        for &(i, _, _) in tuple_params {
            let Some(a) = args.get(i) else {
                return false;
            };
            if !self.only_reads(a) {
                return false;
            }
            a.walk(&mut |n| {
                if let Value::Var(v) = n {
                    named.push(*v);
                }
            });
        }
        !args.iter().enumerate().any(|(j, a)| {
            !is_tuple(j) && a.any_node(&mut |n| matches!(n, Value::Set(v, _) if named.contains(v)))
        })
    }

    /// Is `v` a read only: variables and literals combined by the reading operators?
    fn only_reads(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Var(_)
            | Value::Int(_)
            | Value::Long(_)
            | Value::Float(_)
            | Value::Single(_)
            | Value::Boolean(_)
            | Value::Text(_)
            | Value::Null => true,
            Value::Call(d, a) => {
                self.cx.data.def(*d).name().starts_with("OpGet")
                    && a.iter().all(|x| self.only_reads(x))
            }
            _ => false,
        }
    }

    fn may_write(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Var(_)
            | Value::Int(_)
            | Value::Long(_)
            | Value::Boolean(_)
            | Value::Text(_)
            | Value::Float(_)
            | Value::Single(_)
            | Value::Enum(..)
            | Value::Null
            | Value::TupleGet(..)
            | Value::FnRef(..) => false,
            Value::Call(d, xs) if is_operator(self.cx.data, *d) => {
                xs.iter().any(|x| self.may_write(x))
            }
            _ => true,
        }
    }

    /// `v.len()` of a vector this body holds — the stdlib wrapper answered as its op
    /// (`@FR-R-Wrapper`) — a split table's count, a held header's length or a push header's.
    /// `None` for any other vector.
    fn held_len(&mut self, args: &[Value], ind: usize) -> Result<Option<E>, String> {
        let [v] = args else { return Ok(None) };
        if let Some(t) = self.split_tab_of(v) {
            return Ok(Some(E::new(format!("((int64_t) st{t}.n)"), K::Int)));
        }
        if let Some(h) = self.held_vector(v) {
            return Ok(Some(E::new(format!("((loft_int) {h}.len)"), wint())));
        }
        self.pushed_mint("OpLengthVector", args, ind)
    }

    /// An operator call: a bare `null` argument is the null of the operand's declared type, as
    /// the bytecode pushes it (`OpSetDbRef(g, 0, null)`, `OpPushInt(v, null)`).
    fn call_operator(&mut self, d: u32, args: &[Value], ind: usize) -> Result<E, String> {
        let cx = self.cx;
        if args.iter().any(|a| matches!(a.unspan(), Value::Null)) {
            let attrs = cx.data.def(d).attributes();
            let typed: Vec<Value> = args
                .iter()
                .enumerate()
                .map(|(i, a)| match a.unspan() {
                    Value::Null => attrs
                        .get(i)
                        .and_then(|at| self.typed_null(&at.typedef))
                        .unwrap_or(Value::Null),
                    _ => a.clone(),
                })
                .collect();
            return self.operator(cx.data.def(d).name(), &typed, ind);
        }
        self.operator(cx.data.def(d).name(), args, ind)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "past the bar where the 32-bit arms met the value-record arms on a join; the split is release work (M-file-split)"
    )]
    fn call(&mut self, d: u32, args: &[Value], ind: usize) -> Result<E, String> {
        let cx = self.cx;
        // Every route below is keyed by the callee's name, and only a standard-library definition
        // is answered by one: a library's function under a stdlib name keeps its own body.
        let route = super::runtime_name(cx.data, d);
        if let Some(e) = self.apr_length(route, args) {
            return Ok(e);
        }
        if let Some(e) = self.tr_length(route, args, ind)? {
            return Ok(e);
        }
        if is_operator(cx.data, d) {
            return self.call_operator(d, args, ind);
        }
        let def = cx.data.def(d);
        if let Some(e) = self.keyed_native(route, args, ind)? {
            return Ok(e);
        }
        if def.native() == "n_swap_world"
            && let Some(e) = self.swap_world_call(args, ind)?
        {
            return Ok(e);
        }
        if let Some(e) = self.par_native(route, args, ind)? {
            return Ok(e);
        }
        if let Some(e) = self.unicode_native(route, args, ind)? {
            return Ok(e);
        }
        if let Some(e) = self.struct_json_native(route, args, ind)? {
            return Ok(e);
        }
        if route == "n_env_variables" {
            // The element is the stdlib's `EnvVariable`, sized from this program's table.
            let size = self.cx.stores.size(self.cx.stores.name("EnvVariable"));
            return Ok(E::new(format!("loft_env_variables(cx, {size})"), K::Ref));
        }
        let callee = def.original_name();
        // `@FR-R-ValueRecord` — an admitted callee answers its struct and takes no buffer; a
        // tuple parameter takes a struct.
        let (vr_key, dropped, tuple_params) = self.vr_callee(d);
        let ret = match vr_key {
            Some(key) => cx
                .vr_ctype(key)
                .ok_or("a value record without its layout")?,
            None => cx.return_ctype(d, 0).ok_or_else(|| {
                format!("a call to {callee} returning {}", type_word(def.returned()))
            })?,
        };
        let shapes: Vec<CType> = def
            .attributes()
            .iter()
            .map(|a| {
                let tp = a.typedef.peel_link();
                cx.ctype(tp).ok_or_else(|| {
                    format!(
                        "a call to {callee} with a {} parameter",
                        type_word(&a.typedef)
                    )
                })
            })
            .collect::<Result<_, _>>()?;
        if shapes.len() != args.len() {
            return Err("a call whose arguments do not match its parameters".into());
        }
        if route == "t_6vector_len"
            && let Some(e) = self.held_len(args, ind)?
        {
            return Ok(e);
        }
        // A native runtime function is written in `int64_t`: a 32-bit integer crosses it widened.
        let native = super::native_c(route).is_some();
        let (ret, shapes) = if native {
            (
                super::native_shape(ret),
                shapes.into_iter().map(super::native_shape).collect(),
            )
        } else {
            (ret, shapes)
        };
        let name = super::native_c(route).map_or_else(|| c_name(cx.data, d), str::to_string);
        // A link argument is the address of the caller's variable; the others are values,
        // evaluated in order.
        let mut xs = vec![String::new(); args.len()];
        let carriers = self.slice_carriers.len();
        if !std::env::var("LOFT_NO_SLICE_ARG_POOL").is_ok_and(|v| v != "0") {
            for (a, arg) in def.attributes().iter().zip(args) {
                if a.value_const
                    && let Some(w) = slice_carrier(cx.data, arg)
                {
                    self.slice_carriers.push(w);
                }
            }
        }
        let (values, mut places) = self.link_args(d, args, &shapes, &mut xs, ind)?;
        // A function of another file is handed every link as a store place, or none (`place_form`);
        // one of this file, each link its own links join with a place.
        let mut spilled = 0;
        if places != 0 && !native {
            let all = cx.places_handed(d, places, cx.body_seen(self.d, d));
            spilled = all & !places;
            places = all;
        }
        let ret = if vr_key.is_none() && !native && places != 0 {
            cx.return_ctype(d, places).unwrap_or(ret)
        } else {
            ret
        };
        let ptr = cx.vr_ptr_params(d);
        let tuple_params: Vec<(usize, u16, bool)> = tuple_params
            .into_iter()
            .map(|(i, key)| (i, key, ptr.contains(&i)))
            .collect();
        // `@FR-R-ValueRecord`: a tuple argument's fields are read where the callee would read
        // them — after every argument is evaluated, as the interpreter reads a record argument
        // in the callee.  Read first, a later argument that writes the record (a comprehension
        // bumping one of its fields) would hand the callee the fields from before.  So when an
        // argument may write and every tuple argument only reads, the writers are evaluated
        // first, in order, and the fields read after them; a tuple argument with an effect of
        // its own keeps its place, its effects in order.
        let defer = self.vr_args_after(args, &tuple_params);
        let values = if defer {
            values
                .into_iter()
                .filter(|i| dropped != Some(*i) && !tuple_params.iter().any(|(t, _, _)| t == i))
                .collect()
        } else {
            self.vr_args(args, values, dropped, &tuple_params, &mut xs, ind)?
        };
        let (tr_name, values, tr_dropped) = self.tr_args(d, args, values, &mut xs, ind)?;
        let dropped = dropped.or(tr_dropped);
        // A callee that runs no store write reads a text argument as a text VALUE op
        // does (`@FR-F-ParamText`) — unless a store place goes to a `&` parameter, which its twin writes.
        let reads = places == 0 && cx.call_keeps_stores(d);
        let order = ArgOrder {
            reads,
            hoist_writers: defer || spilled != 0,
        };
        let r = self.value_args(args, &shapes, &values, &mut xs, order, ind);
        self.slice_carriers.truncate(carriers);
        r?;
        if defer {
            self.vr_args(args, Vec::new(), dropped, &tuple_params, &mut xs, ind)?;
        }
        // An IR tuple the callee takes by pointer (`Cx::vr_ptr_params`): its address.
        for &i in ptr.iter() {
            if !tuple_params.iter().any(|(t, _, _)| *t == i) && dropped != Some(i) {
                xs[i] = self.tuple_arg_address(args, i, &xs[i], shapes[i], ind);
            }
        }
        let spill = if spilled == 0 {
            None
        } else {
            Some(self.spill_args(d, spilled, &shapes, &mut xs, ind)?)
        };
        if let Some(i) = dropped {
            xs.remove(i);
        }
        // `@FR-R-Header`'s kept-twin clause: a callee handed a vector this body holds a GROWN
        // header for takes that header by pointer and keeps it current; no refresh follows.
        use crate::twins::{Assumption, TwinKey};
        let mut twin = TwinKey::from_places(d, places);
        let mut version: Option<String> = None;
        // A transient twin takes no other twin's arguments.  In a split build a callee of
        // another file takes none either: what a twin assumes is read off the callee's body,
        // which a unit compiled apart from that file does not see (@PLN249 B8).
        let foreign = !cx.body_seen(self.d, d);
        if tr_name.is_none() && !foreign {
            if places == 0
                && super::native_c(route).is_none()
                && args.len() < 64
                && let Some(h) = self.kept_header_arg(d, args)
            {
                xs.push(format!("&{h}"));
                self.kh_passed.insert(h);
                twin.insert(Assumption::Kept);
                crate::rewrite_census::fired("R-Header/kept-twin", 1);
            }
            // `@FR-R-Inputs`: a callee whose every header input this body holds takes them.
            if !twin.has(Assumption::Kept)
                && super::native_c(route).is_none()
                && args.len() < 64
                && !self.apr_twin_call(d, args)
                && let Some(inputs) = self.twin_inputs(d, args, ind)?
            {
                // `@FR-R-Version`: the call in an innermost counted loop may take the fast twin.
                if dropped.is_none() && xs.len() == args.len() {
                    version = self.version_flag(args, &inputs);
                }
                xs.extend(inputs);
                twin.insert(Assumption::Inputs);
            }
            crate::rewrite_census::fired("R-Inputs", usize::from(twin.has(Assumption::Inputs)));
            if self.nk_call == Some(d) {
                self.nk_call = None;
                twin.insert(Assumption::NoKeep);
            }
            if self.append_call(d, args) {
                twin.insert(Assumption::AppendBuf);
            }
            if self
                .ds_site
                .is_some_and(|(c, at)| c == d && at == args.as_ptr() as usize)
            {
                self.ds_site = None;
                twin.insert(Assumption::Destination(0));
                crate::rewrite_census::fired("R-Destination", 1);
            }
            // `@FR-R-NonSentinelParam`'s twin clause: the parameters this call's arguments prove
            // beyond the program-wide fact go to a `__nn` twin that seeds them.
            if super::native_c(route).is_none()
                && args.len() <= NN_TWIN_PARAMS
                && !self.apr_twin_call(d, args)
            {
                for p in self.nn_twin_params(d, args) {
                    twin.insert(Assumption::NonSentinel(p));
                }
            }
            // `@FR-R-RangedCall`: a call whose integer arguments this body proves within
            // `[-L, L]` takes the callee's `__rg` twin, which seeds its parameters there.
            if super::native_c(route).is_none()
                && !self.apr_twin_call(d, args)
                && self.ranged_call(d, args, twin.has(Assumption::Inputs))
            {
                twin.insert(Assumption::Interval);
            }
            // `@FR-R-Apart` instance 4: an apart value handed over goes to the callee's `__apr` twin,
            // which takes it as its buffers (`expr` answered them at that argument).
            if self.apr_twin_call(d, args) {
                twin.insert(Assumption::Apart);
            }
            // `@FR-R-DecodeView`: a region function called from a twin or a root is its `__dv`
            // twin, with whatever other variant this call takes.
            if self.dv_call(d) {
                twin.insert(Assumption::DecodeView);
            }
        }
        let tr_named = tr_name.is_some();
        let name = if let Some(n) = tr_name {
            n
        } else if twin.is_plain() {
            name
        } else if super::native_c(route).is_some() || (places != 0 && args.len() > 63) {
            // (Only the places are a mask with a bit for each argument; any other twin takes any number.)
            return Err(format!("a store place handed to a & parameter of {callee}"));
        } else {
            cx.request_twin(twin.clone());
            if twin.has(Assumption::Inputs)
                && let Some(calls) = self.loop_calls.last()
            {
                cx.loop_callees.borrow_mut().extend(calls.iter().copied());
            }
            super::spell_twin(cx.data, &twin)
        };
        // `@FR-R-AppendTwin`'s window clause: a twin that takes its caller's window gets this
        // twin's own where the buffer is one of its window paths, else one opened over the
        // buffer for the call and synced after it.
        let mut fresh = None;
        if twin.has(Assumption::AppendBuf)
            && let Some(size) = cx.ap_window(d)
        {
            let at = def
                .hidden_return_buffer_attr()
                .ok_or("an append twin without its buffer")?;
            let handed = self.apw.is_some()
                && matches!(args.get(at).map(Value::unspan), Some(Value::Var(x)) if self.ap_views.contains(x));
            let held = match args.get(at).map(Value::unspan) {
                Some(Value::Var(x)) => self
                    .ap_loop_windows
                    .iter()
                    .rev()
                    .find(|(v, _)| v == x)
                    .map(|(_, w)| w.clone()),
                _ => None,
            };
            if handed {
                xs.push("loft_apw".to_string());
            } else if let Some(w) = held {
                xs.push(format!("&{w}"));
            } else {
                let w = format!("loft_aw{}", self.decls.len());
                self.decls.push(format!("loft_win {w};"));
                let x = xs
                    .get(at)
                    .cloned()
                    .ok_or("an append twin call without its buffer")?;
                xs.push(format!("&{w}"));
                fresh = Some((w, x, size));
            }
        }
        // `@FR-R-Transient`'s work clause: the result is read from the caller's buffer.
        let wr = self.wr_call == Some(args.as_ptr() as usize)
            && twin.is_plain()
            && !tr_named
            && !foreign;
        let name = if wr {
            self.wr_call = None;
            cx.work_twin(d).ok_or("no work twin")?
        } else {
            name
        };
        // `@FR-R-Version`'s callee clause: inside a fast twin, a leaf it walked calls that
        // leaf's own fast twin (its decided tests are in this one's precondition).
        let callee_fast = twin.has(Assumption::Inputs)
            && self.vf.as_ref().is_some_and(|l| l.callees.contains(&d));
        let call = match &version {
            _ if callee_fast => {
                let fast_key = twin.with(Assumption::Fast);
                let fast = super::spell_twin(cx.data, &fast_key);
                cx.request_twin(fast_key);
                format!("{fast}({})", super::cx_args(&xs))
            }
            // `@FR-R-Version`: the fast twin where the flag holds, the twin as written elsewhere.
            Some(flag)
                if twin.has(Assumption::Inputs)
                    && !twin.has(Assumption::AppendBuf)
                    && fresh.is_none() =>
            {
                let fast_key = twin.with(Assumption::Fast);
                let fast = super::spell_twin(cx.data, &fast_key);
                cx.request_twin(fast_key);
                let xs = super::cx_args(&xs);
                if self.versions_hold.contains(flag) {
                    format!("{fast}({xs})")
                } else {
                    format!("({flag} ? {fast}({xs}) : {name}({xs}))")
                }
            }
            _ => format!("{name}({})", super::cx_args(&xs)),
        };
        if let Some((after, answered)) = spill {
            let e = self.spilled_call(&call, ret, &after, answered, ind)?;
            return match (vr_key, self.vr_forward_target(args, dropped)) {
                (Some(key), Some(buf)) => self.vr_forward(&e.code, key, buf, ind),
                _ => Ok(e),
            };
        }
        if let Some((w, x, size)) = fresh {
            let t = self.temp(CType::Ref);
            return Ok(E::new(
                format!(
                    "({w} = loft_win_of(cx, {x}, {size}), {t} = {call}, loft_win_sync(cx, {w}), {t})"
                ),
                K::Ref,
            ));
        }
        if let Some(key) = vr_key
            && let Some(buf) = self.vr_forward_target(args, dropped)
        {
            return self.vr_forward(&call, key, buf, ind);
        }
        if wr {
            return Ok(E::new(call, K::Void));
        }
        // `@FR-R-BufferReturn`: a callee that answers its caller's `&text` work buffer fills it
        // through its `__wr` twin, and the call's value is a view of that buffer — what the
        // interpreter's text return is — not a copy of it taken on the way out.
        if ret == CType::Text
            && twin.is_plain()
            && !tr_named
            && !native
            && !foreign
            && !crate::env_once!(std::env::var("LOFT_NO_BUFFER_RETURN").is_ok_and(|v| v != "0"))
            && let Some(p) = cx.answers_work(d, true)
            && xs.get(p).is_some_and(|x| plain_place(x))
            && let Some(wt) = cx.work_twin(d)
        {
            self.line(ind, &format!("{wt}({});", super::cx_args(&xs)));
            crate::rewrite_census::fired("R-BufferReturn", 1);
            if call_site_buffer(&args[p])
                && let Some(w) = xs[p].strip_prefix('&')
            {
                self.pending_work.push(w.to_string());
            }
            return Ok(E::new(format!("loft_view(cx, {})", xs[p]), K::View));
        }
        Ok(match ret {
            CType::Text => {
                let t = self.temp(CType::Text);
                self.line(ind, &format!("loft_text_free(cx, &{t});"));
                self.line(ind, &format!("{t} = {call};"));
                self.held(t, CType::Text)
            }
            c => E::new(call, kind_of(c)),
        })
    }

    /// `@FR-R-NonSentinelParam`'s twin clause: the parameter positions of `d` this call's
    /// arguments prove non-sentinel — under this function's own facts, a `__nn` twin's seed
    /// included — that the program-wide fact does not.  Only for a callee where the seed can
    /// buy a plain operator: one that divides or takes a remainder by a literal, itself or in a
    /// function it calls directly — of `d`'s own file in a split build, whose unit sees no other
    /// file's body (@PLN249 B8).  Empty under `LOFT_NO_NN_TWINS=1`.
    fn nn_twin_params(&mut self, d: u32, args: &[Value]) -> Vec<u16> {
        if crate::env_once!(std::env::var("LOFT_NO_NN_TWINS").is_ok_and(|v| v != "0")) {
            return Vec::new();
        }
        let data = self.cx.data;
        // A generator is written as its plain body alone: its frame has no twin to seed.
        if matches!(
            data.def(d).returned().base(),
            crate::data::Type::Iterator(..)
        ) {
            return Vec::new();
        }
        let Some(cand) = crate::opt::non_sentinel::candidate_params(data, d) else {
            return Vec::new();
        };
        let divides = |f: u32| {
            let mut hit = false;
            data.body(f).code().walk(&mut |v| {
                if let Value::Call(op, a) = v
                    && (*op as usize) < data.definitions.len()
                    && matches!(data.def(*op).name(), "OpRemInt" | "OpDivInt")
                    && matches!(a.get(1).map(Value::unspan), Some(Value::Int(_)))
                {
                    hit = true;
                }
            });
            hit
        };
        let cx = self.cx;
        let worth = divides(d) || {
            let mut hit = false;
            data.body(d).code().walk(&mut |v| {
                if !hit
                    && let Value::Call(f, _) = v
                    && (*f as usize) < data.definitions.len()
                    && matches!(data.body(*f).code(), Value::Block(_))
                    && cx.body_seen(d, *f)
                    && divides(*f)
                {
                    hit = true;
                }
            });
            hit
        };
        if !worth {
            return Vec::new();
        }
        let global = crate::opt::non_sentinel::proven_param_flags(data, d).unwrap_or_default();
        let facts = self.nn_facts();
        let mut proven = Vec::new();
        for (i, a) in args.iter().enumerate().take(NN_TWIN_PARAMS) {
            if cand.get(i).copied().unwrap_or(false)
                && !global.get(i).copied().unwrap_or(false)
                && crate::opt::non_sentinel::non_sentinel(data, &facts.0, a)
                && let Ok(idx) = u16::try_from(i)
            {
                proven.push(idx);
            }
        }
        if !proven.is_empty() {
            crate::rewrite_census::fired("R-NonSentinelParam/twin", 1);
        }
        proven
    }

    /// The grown header (with its base) an enclosing frame holds for the vector argument of
    /// `d`'s kept-twin position (`opt::apart::kept_growth_param`), when there is one.
    fn kept_header_arg(&self, d: u32, args: &[Value]) -> Option<String> {
        if self.grown_headers.is_empty() || self.gen_elem.is_some() {
            return None;
        }
        let k = crate::opt::apart::kept_growth_param(self.cx.data, d)?;
        let Value::Var(x) = args.get(k)?.unspan() else {
            return None;
        };
        self.headers
            .iter()
            .rev()
            .flat_map(|f| f.iter())
            .find(|(p, h, base)| {
                p.0 == *x && p.1.is_empty() && *base && self.grown_headers.contains(h)
            })
            .map(|(_, h, _)| h.clone())
    }

    /// The headers `d`'s `__inv` twin takes for a call with `args`, as native's
    /// `twin_call_inputs` keys them: each header input's path re-spelled over the argument —
    /// every one held by an enclosing frame, or `None`.  A header passed under growth carries
    /// a base derived at the call, valid while the callee runs, which grows no store.
    /// `@FR-R-Inputs` at a call: the arguments of `d`'s `__inv` twin — each record scalar it
    /// reads, then each header — or `None` where the plain call stays.  Every header must be one
    /// this body holds (the twin reads its vector through it); a scalar is the local this body
    /// holds it in, else its read spelled over the argument.  The twin is taken when at least
    /// one input is held, as rustc takes it (`any_held`): a twin fed only fresh reads would only
    /// move each read to the call.
    fn twin_inputs(
        &mut self,
        d: u32,
        args: &[Value],
        ind: usize,
    ) -> Result<Option<Vec<String>>, String> {
        if self.gen_elem.is_some()
            || (self.headers.iter().all(Vec::is_empty) && self.scalars.iter().all(Vec::is_empty))
        {
            return Ok(None);
        }
        let Some(fi) = self.cx.callee_inputs(d) else {
            return Ok(None);
        };
        let mut held_any = false;
        let mut scalar_args = Vec::new();
        for (p, fld, getter) in &fi.scalars {
            if super::twin_scalar_shape(self.cx, getter).is_none() {
                continue;
            }
            let Some(arg) = args.get(*p as usize) else {
                return Ok(None);
            };
            // A plain variable, or a sub-record path over one (`atlas.a_cv`), keyed on the root
            // and the field's summed offset — the key a loop holds it under, as rustc keys it
            // (`hoist::path_scalar`).  Any other argument is not a pure path: reading the
            // field over it would evaluate it again, so the plain call stays.
            let key = if let Value::Var(av) = arg.unspan() {
                (*av, *fld)
            } else if let Some((k, _)) =
                crate::opt::hoist::path_scalar(self.cx.data, self.vars, arg, *fld)
            {
                k
            } else {
                return Ok(None);
            };
            if let Some((local, _)) = self.held_scalar(&key) {
                held_any = true;
                scalar_args.push(local);
                continue;
            }
            // Not held as a value: read through the record's ADDRESS where this body holds it
            // (`@FR-R-RecPtr`, one load — the read below takes that path), else the plain call
            // stays, as rustc keeps it: a twin fed reads through the store would only move
            // each read to the call.
            if !self.rec_ptrs.iter().any(|(v, _, _)| *v == key.0) {
                return Ok(None);
            }
            held_any = true;
            // The read as the callee spells it, over the caller's pure argument path.
            let Value::Call(g, gargs) = getter.unspan() else {
                return Ok(None);
            };
            let mut over = gargs.clone();
            over[0] = arg.clone();
            let e = self.nested(|w| w.expr(&Value::Call(*g, over), ind))?;
            scalar_args.push(e.code);
        }
        let mut header_args = Vec::with_capacity(fi.headers.len());
        for (p, offs, _) in &fi.headers {
            let Some(arg) = args.get(*p as usize) else {
                return Ok(None);
            };
            let Some((c, mut key)) = crate::opt::writes::vector_path(self.cx.data, arg) else {
                return Ok(None);
            };
            key.extend_from_slice(offs);
            let Some(h) = self.held_path(&(c, key)) else {
                return Ok(None);
            };
            held_any = true;
            header_args.push(h);
        }
        if !held_any || (scalar_args.is_empty() && header_args.is_empty()) {
            return Ok(None);
        }
        scalar_args.extend(header_args);
        Ok(Some(scalar_args))
    }

    /// Evaluate the arguments at `values` into `xs`, in order; a function named where a
    /// function value is passed becomes that value.
    fn value_args(
        &mut self,
        args: &[Value],
        shapes: &[CType],
        values: &[usize],
        xs: &mut [String],
        order: ArgOrder,
        ind: usize,
    ) -> Result<(), String> {
        let mut rest = Vec::new();
        for &i in values {
            match args[i].unspan() {
                Value::Int(d) if shapes[i] == CType::Fn && self.cx.is_function(*d) => {
                    xs[i] = self.cx.fn_value(d.unsigned_abs());
                }
                // A bare null takes the parameter's shape.
                Value::Null if shapes[i] != CType::Void => {
                    xs[i] = match shapes[i] {
                        CType::Text => "loft_null_text(cx)".into(),
                        c => format!("(({}) {})", held(self.cx, c), self.cx.initial(c)),
                    };
                }
                _ => rest.push(i),
            }
        }
        let off = no_field_view();
        for (k, &i) in rest.iter().enumerate() {
            // `hoist_writers`: an argument that may write is evaluated here, in order, never
            // inside the call's own expression — tuple arguments are read after it.
            let later_writes = (order.hoist_writers && self.may_write(&args[i]))
                || rest[k + 1..].iter().any(|&j| self.may_write(&args[j]));
            let e = if order.reads {
                self.text_read(&args[i], later_writes, off, ind)?
            } else {
                self.arg_with(&args[i], later_writes, ind)?
            };
            xs[i] = as_shape(self.cx, e, shapes[i])?;
        }
        Ok(())
    }

    /// A call through function value `v`: its signature's dispatcher.  A text result's work
    /// buffers the IR appends after the visible arguments are the dispatcher's to make.
    #[expect(
        clippy::too_many_lines,
        reason = "one pass over the dispatcher's parameters: each one's mode, its `#break` flag, its hidden work buffer"
    )]
    fn call_ref(&mut self, v: u16, args: &[Value], ind: usize) -> Result<E, String> {
        let crate::data::Type::Function(params, ret, ..) = self.vars.tp(v).base().clone() else {
            return Err("a call through a value that is not a function".into());
        };
        let cx = self.cx;
        // A `&` parameter passes the address of the caller's variable, as a direct call does.
        let sig_params = params
            .iter()
            .map(|p| match p.base() {
                crate::data::Type::RefVar(inner) => cx
                    .ctype(inner)
                    .filter(|c| *c != CType::Void)
                    .map(|c| (c, true)),
                p => cx
                    .ctype(p)
                    .filter(|c| *c != CType::Void)
                    .map(|c| (c, false)),
            })
            .collect::<Option<Vec<_>>>()
            .ok_or("a function value with a parameter of no C shape")?;
        // `@FR-I-Break` — each parameter the type writes `#break` takes the caller's flag, a
        // `&boolean` the IR appends right after the visible arguments.
        let mut sig_params = sig_params;
        sig_params.extend(
            params
                .iter()
                .filter(|p| p.declares_break())
                .map(|_| (CType::Bool, true)),
        );
        let shapes: Vec<CType> = sig_params.iter().map(|(c, _)| *c).collect();
        debug_assert_eq!(shapes.len(), call_ref_kept(&params));
        if args.len() < shapes.len() {
            return Err("a call through a function value with arguments left out".into());
        }
        let mut xs = vec![String::new(); shapes.len()];
        let mut values = Vec::new();
        // Each parameter's mode: a value (0), a link to a variable (1), a store place (2) —
        // the last reaches each function through its place twin (`spell_twin`).
        let mut modes = Vec::with_capacity(shapes.len());
        let flag_tp = crate::data::Type::RefVar(Box::new(crate::data::Type::Boolean));
        for (i, (c, link)) in sig_params.iter().enumerate() {
            let param = params.get(i).unwrap_or(&flag_tp);
            if *link {
                if let Some(p) = self.place_arg(&args[i], param, ind)? {
                    xs[i] = p;
                    modes.push((*c, 2));
                } else {
                    xs[i] = self.link_arg(&args[i], *c, ind)?;
                    modes.push((*c, 1));
                }
            } else {
                values.push(i);
                // A closure handed over reaches each function's owning version (3).
                let handed = crate::variants::by_value::is_handed(&args[i]);
                modes.push((*c, if handed { 3 } else { 0 }));
            }
        }
        let ret = if let crate::data::Type::RefVar(inner) = ret.base()
            && self
                .vars
                .tp(v)
                .function_consts()
                .is_some_and(crate::data::ConstParams::ret_ref)
        {
            let cands = self
                .vars
                .tp(v)
                .base()
                .fn_return_deps_attrs()
                .unwrap_or_else(|| vec![0]);
            let p = cands.first().copied().unwrap_or(0);
            let is_store = match modes.get(p) {
                Some((_, 0 | 2)) => true,
                Some((_, 1)) => false,
                _ => true,
            };
            if is_store {
                CType::Ref
            } else {
                let ic = cx
                    .ctype(inner)
                    .ok_or_else(|| format!("a function value returning {}", type_word(&ret)))?;
                crate::c::LinkTarget::of(ic)
                    .map(CType::Ptr)
                    .ok_or_else(|| format!("a function value returning {}", type_word(&ret)))?
            }
        } else {
            cx.ctype(&ret)
                .ok_or_else(|| format!("a function value returning {}", type_word(&ret)))?
        };
        let sig = cx.fn_sig(modes, ret);
        let order = ArgOrder {
            reads: false,
            hoist_writers: false,
        };
        self.value_args(&args[..shapes.len()], &shapes, &values, &mut xs, order, ind)?;
        let mut list = vec![self.var(v)];
        list.extend(xs);
        // `@FR-R-FnRefBuffer`: a kept binding hands its own store to the target.
        let buf = self.callref_buf.take().filter(|_| ret == CType::Ref);
        let call = if let Some(b) = buf {
            cx.fn_sigs_buf.borrow_mut().insert(sig);
            list.push(b);
            format!("loft_call_{}b(cx, {})", cx.sig_code(sig), list.join(", "))
        } else {
            format!("loft_call_{}(cx, {})", cx.sig_code(sig), list.join(", "))
        };
        Ok(match ret {
            CType::Text => {
                let t = self.temp(CType::Text);
                self.line(ind, &format!("loft_text_free(cx, &{t});"));
                self.line(ind, &format!("{t} = {call};"));
                self.held(t, CType::Text)
            }
            c => E::new(call, kind_of(c)),
        })
    }

    /// The `&` arguments of a call to `d` into `xs`: the address of a variable, or the
    /// `loft_ref` of a store place — a field, an element, a store link the caller holds —
    /// which calls the callee's place twin, taking that parameter as a `loft_ref`.  Answers
    /// the positions of the value arguments and the twin's mask.
    fn link_args(
        &mut self,
        d: u32,
        args: &[Value],
        shapes: &[CType],
        xs: &mut [String],
        ind: usize,
    ) -> Result<(Vec<usize>, u64), String> {
        let def = self.cx.data.def(d);
        let def_body = self.cx.data.body(d);
        let callee_args = def_body.variables().arguments();
        let mut values = Vec::new();
        let mut places = 0u64;
        for (i, arg) in args.iter().enumerate() {
            let param = &def.attributes()[i].typedef;
            if !matches!(param.base(), crate::data::Type::RefVar(_)) {
                values.push(i);
                continue;
            }
            let Some(p) = self.place_arg(arg, param, ind)? else {
                xs[i] = self.link_arg(arg, shapes[i], ind)?;
                continue;
            };
            // A store instance takes the place as it is; a text place reaches no other
            // function (the IR retargets each such call to its instance).
            if !callee_args
                .get(i)
                .is_some_and(|&v| def_body.variables().is_store_text_link(v))
            {
                if matches!(param.peel_link().base(), crate::data::Type::Text(_)) {
                    return Err(format!("a text place handed to {}", def.original_name()));
                }
                places |= 1 << i;
            }
            xs[i] = p;
        }
        Ok((values, places))
    }

    /// The variables of a call of `d` that go to the parameters `mask` as store places
    /// (`Cx::spill`): `xs` names the places from here on.  Answers what follows the call, and the
    /// address of the variable the call answers a link to, where it is one of them.
    fn spill_args(
        &mut self,
        d: u32,
        mask: u64,
        shapes: &[CType],
        xs: &mut [String],
        ind: usize,
    ) -> Result<(Vec<String>, Option<(String, CType)>), String> {
        let def = self.cx.data.def(d);
        let mut vars = Vec::new();
        let mut answered = None;
        for (i, a) in def.attributes().iter().enumerate() {
            let crate::data::Type::RefVar(tp) = a.typedef.base() else {
                continue;
            };
            if i > 63 || mask & (1 << i) == 0 {
                continue;
            }
            let place = self.temp(CType::Ref);
            let address = std::mem::replace(&mut xs[i], place.clone());
            let named = if def.returned_ref_param == u16::MAX {
                0
            } else {
                usize::from(def.returned_ref_param)
            };
            if def.returned_ref && named == i {
                answered = Some((address.clone(), shapes[i]));
            }
            vars.push((super::place_form::Spilled { address, tp, place }, shapes[i]));
        }
        let rec = self.temp(CType::Ref);
        let spill = super::place_form::spill(&rec, &vars)?;
        for l in &spill.before {
            self.line(ind, l);
        }
        Ok((spill.after, answered))
    }

    /// `call` with what follows it (`spill_args`), and its value.
    fn spilled_call(
        &mut self,
        call: &str,
        ret: CType,
        after: &[String],
        answered: Option<(String, CType)>,
        ind: usize,
    ) -> Result<E, String> {
        let t = if ret == CType::Void || answered.is_some() {
            self.line(ind, &format!("{call};"));
            None
        } else {
            let t = self.temp(ret);
            if ret == CType::Text {
                self.line(ind, &format!("loft_text_free(cx, &{t});"));
            }
            self.line(ind, &format!("{t} = {call};"));
            Some(t)
        };
        for l in after {
            self.line(ind, l);
        }
        if let Some((address, c)) = answered {
            let to = crate::c::LinkTarget::of(c).ok_or("a stack link of no pointer shape")?;
            return Ok(E::new(address, K::Ptr(to)));
        }
        Ok(match t {
            None => E::new("(void) 0".to_string(), K::Void),
            Some(t) if ret == CType::Text => self.held(t, CType::Text),
            Some(t) => E::new(t, kind_of(ret)),
        })
    }

    /// A `&` argument that names a store place — a field (`OpGetField`), an element
    /// (`OpGetVector`), a store link the caller holds — as the `loft_ref` of the place, for a
    /// parameter of a kind a store link carries (`store_links`); `None` for a variable.
    fn place_arg(
        &mut self,
        a: &Value,
        param: &crate::data::Type,
        ind: usize,
    ) -> Result<Option<String>, String> {
        let crate::data::Type::RefVar(inner) = param.base() else {
            return Ok(None);
        };
        if !link_kind(inner) {
            return Ok(None);
        }
        match a.unspan() {
            Value::Var(v) if self.store_links[*v as usize] => {
                Ok(Some(var_name(self.cx, self.d, *v)))
            }
            Value::Call(op, xs)
                if self.cx.data.def(*op).name() == "OpCreateStack" && !self.rooms.is_empty() =>
            {
                Ok(xs.first().and_then(|x| self.room_place(x)))
            }
            Value::Call(op, call_args)
                if matches!(
                    self.cx.data.def(*op).name(),
                    "OpGetField" | "OpGetVector" | "OpVarRef"
                ) || call_returns_store_place_in(self.cx, *op, call_args, &self.in_store) =>
            {
                let e = self.expr(a, ind)?;
                let t = self.temp(CType::Ref);
                self.line(ind, &format!("{t} = {};", as_ref(e)?));
                Ok(Some(t))
            }
            _ => Ok(None),
        }
    }

    /// The address a `&` argument passes: the caller's own variable, or a link it holds.
    fn link_arg(&mut self, a: &Value, c: CType, ind: usize) -> Result<String, String> {
        let v = match a.unspan() {
            // A text result's buffer: `{ __work = ""; OpCreateStack(__work) }`.
            Value::Block(b) => {
                let Some((last, rest)) = b.operators.split_last() else {
                    return Err("a link block with no operators".into());
                };
                self.nested(|w| rest.iter().try_for_each(|o| w.stmt(o, ind)))?;
                return self.link_arg(last, c, ind);
            }
            Value::Call(op, xs) if self.cx.data.def(*op).name() == "OpCreateStack" => {
                match xs.as_slice() {
                    [x] => match x.unspan() {
                        Value::Var(v) => *v,
                        Value::TupleGet(tup, member) => {
                            let CType::Tuple(id) = self.shapes[*tup as usize] else {
                                return Err("a link to a member of no tuple".into());
                            };
                            if self.cx.tuple_shapes(id).get(*member as usize) != Some(&c) {
                                return Err("a link to a member of another shape".into());
                            }
                            return self
                                .stack_target(a)
                                .ok_or_else(|| "a link to a tuple member it cannot name".into());
                        }
                        _ => return Err("a link to a computed place".into()),
                    },
                    _ => return Err("OpCreateStack without one operand".into()),
                }
            }
            Value::Var(v) if self.links[*v as usize] => *v,
            Value::Call(op, _) => {
                return Err(format!("a link made by {}", self.cx.data.def(*op).name()));
            }
            other => return Err(format!("a link to {}", unsupported(other))),
        };
        if self.shapes[v as usize] != c || (c == CType::Text && !self.text_held(v)) {
            return Err("a link to a variable of another shape".into());
        }
        Ok(self.var_addr(v))
    }

    fn one<V: Borrow<Value>>(&mut self, name: &str, args: &[V], ind: usize) -> Result<E, String> {
        let es = self.args(args, ind)?;
        let [a] = <[E; 1]>::try_from(es).map_err(|_| format!("{name} without one operand"))?;
        Ok(a)
    }

    /// `two` for a text VALUE op: its text field operands read in place (`text_reads`).
    fn text_two<V: Borrow<Value>>(
        &mut self,
        name: &str,
        args: &[V],
        ind: usize,
    ) -> Result<(E, E), String> {
        let es = self.text_reads(args, ind)?;
        let [a, b] = <[E; 2]>::try_from(es).map_err(|_| format!("{name} without two operands"))?;
        Ok((a, b))
    }

    fn two<V: Borrow<Value>>(
        &mut self,
        name: &str,
        args: &[V],
        ind: usize,
    ) -> Result<(E, E), String> {
        let es = self.args(args, ind)?;
        let [a, b] = <[E; 2]>::try_from(es).map_err(|_| format!("{name} without two operands"))?;
        Ok((a, b))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "past the bar where the 32-bit arms met the value-record arms on a join; the split is release work (M-file-split)"
    )]
    fn operator(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        // The text writes through a `&` parameter: the C names the caller's text the same way.
        let name = match name {
            "OpAppendStackText" => "OpAppendText",
            "OpClearStackText" => "OpClearText",
            "OpFormatStackInt" => "OpFormatInt",
            "OpFormatStackFloat" => "OpFormatFloat",
            "OpFormatStackSingle" => "OpFormatSingle",
            "OpFormatStackText" => "OpFormatText",
            "OpFormatStackDatabase" => "OpFormatDatabase",
            n => n,
        };
        if self.tr.is_some()
            && let Some(e) = self.tr_operator(name, args, ind)?
        {
            return Ok(e);
        }
        if self.apw.is_some()
            && let Some(e) = self.apw_operator(name, args, ind)?
        {
            return Ok(e);
        }
        if self.ds.is_some()
            && let Some(e) = self.dest_scalar_set(name, args, ind)?
        {
            return Ok(e);
        }
        if let Some(e) = self.apr_operator(name, args, ind)? {
            return Ok(e);
        }
        if self.vr.is_some()
            && let Some(e) = self.vr_operator(name, args, ind)?
        {
            return Ok(e);
        }
        if !self.plain_chains.is_empty()
            && let Some(e) = self.chain_operator(name, args, ind)?
        {
            return Ok(e);
        }
        if (!self.headers.is_empty() || self.push_heads.iter().any(|f| !f.is_empty()))
            && let Some(e) = self.held_access(name, args, ind)?
        {
            return Ok(e);
        }
        if !self.windows.is_empty()
            && let Some(e) = self.windowed(name, args, ind)?
        {
            return Ok(e);
        }
        if self.push_heads.iter().any(|f| !f.is_empty())
            && let Some(e) = self.pushed_mint(name, args, ind)?
        {
            return Ok(e);
        }
        if self.scalars.iter().any(|f| !f.is_empty())
            && let Some(key) = crate::opt::hoist::scalar_read(name, args)
            && let Some((local, c)) = self.held_scalar(&key)
        {
            return Ok(E::new(local, kind_of(c)));
        }
        if !self.rec_ptrs.is_empty()
            && let Some(e) = self.rec_ptr_access(name, args, ind)?
        {
            return Ok(e);
        }
        if !self.lazy.is_empty()
            && let Some(e) = self.lazy_split_op(name, args)
        {
            return Ok(e);
        }
        if !self.split_tabs.is_empty()
            && let Some(e) = self.split_tab_op(name, args, ind)?
        {
            return Ok(e);
        }
        if let Some(e) = self.keyed_operator(name, args, ind)? {
            return Ok(e);
        }
        if let Some(e) = self.file_operator(name, args, ind)? {
            return Ok(e);
        }
        if let Some(e) = self.gen_operator(name, args, ind)? {
            return Ok(e);
        }
        if let Some(e) = self.range_operator(name, args, ind)? {
            return Ok(e);
        }
        if let Some(e) = self.probe_operator(name, args, ind)? {
            return Ok(e);
        }
        if name == "OpNarrow32"
            && let [x] = args
        {
            return self.narrow32(x, ind);
        }
        let arith = match name {
            // The `Nullable` forms answer the same values; only the overflow report differs.
            // `@FR-E-Report` — the undefended forms surface an overflow under
            // `--dev-soft-halt`; the `Nullable` forms, the operand of `??`, say nothing.
            "OpAddInt" | "OpAddLong" => Some("loft_add_r"),
            "OpMinInt" | "OpMinLong" => Some("loft_sub_r"),
            "OpMulInt" | "OpMulLong" => Some("loft_mul_r"),
            "OpAddIntNullable" => Some("loft_add"),
            "OpMinIntNullable" => Some("loft_sub"),
            "OpMulIntNullable" => Some("loft_mul"),
            // `@FR-E-Report` — the unguarded division reports a zero divisor; its `Nullable`
            // twin, the operand of `??`, says nothing.
            "OpDivInt" | "OpDivLong" => Some("loft_div_at"),
            "OpRemInt" | "OpRemLong" => Some("loft_rem_at"),
            "OpDivIntNullable" => Some("loft_div"),
            "OpRemIntNullable" => Some("loft_rem"),
            "OpLandInt" | "OpLandLong" => Some("loft_and"),
            "OpLorInt" | "OpLorLong" => Some("loft_or"),
            "OpEorInt" | "OpEorLong" => Some("loft_xor"),
            "OpSLeftInt" | "OpSLeftLong" => Some("loft_shl_at"),
            "OpSRightInt" | "OpSRightLong" => Some("loft_shr_at"),
            _ => None,
        };
        if let Some(f) = arith {
            let (a, b) = self.two(name, args, ind)?;
            let site = if f.ends_with("_at") {
                format!(", {}", self.site())
            } else {
                String::new()
            };
            return Ok(E::new(
                format!("{f}(cx, {}, {}{site})", as_int(a)?, as_int(b)?),
                K::Int,
            ));
        }
        let cmp = match name {
            "OpEqInt" | "OpEqLong" => Some("=="),
            "OpNeInt" | "OpNeLong" => Some("!="),
            "OpLtInt" | "OpLtLong" => Some("<"),
            "OpLeInt" | "OpLeLong" => Some("<="),
            _ => None,
        };
        // Which function a value names: the number is the whole program's, so it is written as a
        // function value is, by the name a unit compiled apart can use (`Cx::fn_number`).
        if let Some(op) = cmp
            && let [f, n] = args
            && let (Value::FnRefDnr(v), Value::Int(n)) = (f.unspan(), n.unspan())
            && self.cx.is_function(*n)
            && self.cx.split_units.get()
        {
            let number = self.cx.fn_number(n.unsigned_abs());
            return Ok(compare(&format!("{}.d", self.var(*v)), op, &number));
        }
        if let Some(op) = cmp {
            let (a, b) = self.two32(name, args, ind)?;
            // Two 32-bit operands compare as they are: the null is the lowest value in
            // either width, so the order is the 64-bit one.
            if a.kind == K::Int32 && b.kind == K::Int32 {
                return Ok(compare(&a.code, op, &b.code));
            }
            return Ok(compare(&as_int(a)?, op, &as_int(b)?));
        }
        self.text_operator(name, args, ind)
    }

    /// @PLN204 — the two operands of a binary integer operator, a literal that fits taken as a
    /// 32-bit one, so an operation on 32-bit values can be written in 32 bits.
    fn two32(&mut self, name: &str, args: &[Value], ind: usize) -> Result<(E, E), String> {
        let (a, b) = self.two(name, args, ind)?;
        let lit = |v: &Value, e: E| match v.unspan() {
            Value::Int(i) if *i != i32::MIN => E::new(format!("INT32_C({i})"), K::Int32),
            _ => e,
        };
        Ok((lit(&args[0], a), lit(&args[1], b)))
    }

    /// @PLN204 — `OpNarrow32(x)`, the 32-bit regime's arithmetic: `x` computed and narrowed to
    /// `int32_t`, a value that does not fit reading null.  An add, subtract, multiply, divide
    /// or remainder of two 32-bit operands is written in 32 bits (`loft_add32` …), which
    /// answers the same: the 64-bit operation of two `int32_t` values cannot overflow, so
    /// narrowing its result is exactly the 32-bit operation's overflow check.
    fn narrow32(&mut self, x: &Value, ind: usize) -> Result<E, String> {
        if let Value::Int(lit) = x.unspan()
            && *lit != i32::MIN
            && !super::no_c_int32()
        {
            return Ok(E::new(format!("INT32_C({lit})"), K::Int32));
        }
        // @PLN217 — a single cast to a 32-bit integer converts in single precision.
        if let Value::Call(op_nr, args) = x.unspan()
            && let [a] = args.as_slice()
            && self.cx.data.def(*op_nr).name() == "OpCastIntFromSingle"
            && !super::no_c_int32()
        {
            let a = self.expr(a, ind)?;
            return Ok(E::new(
                format!("loft_s2i32_at(cx, {}, {})", as_single(a)?, self.site()),
                K::Int32,
            ));
        }
        if let Value::Call(op_nr, args) = x.unspan()
            && args.len() == 2
            && is_operator(self.cx.data, *op_nr)
        {
            let name = self.cx.data.def(*op_nr).name();
            let op32 = match name {
                "OpAddInt" | "OpAddIntNullable" => Some("loft_add32"),
                "OpMinInt" | "OpMinIntNullable" => Some("loft_sub32"),
                "OpMulInt" | "OpMulIntNullable" => Some("loft_mul32"),
                "OpDivInt" | "OpDivIntNullable" => Some("loft_div32"),
                "OpRemInt" | "OpRemIntNullable" => Some("loft_rem32"),
                _ => None,
            };
            if let Some(op32) = op32
                && !super::no_c_int32()
            {
                let (a, b) = self.two32(name, args, ind)?;
                // `@FR-E-Report` — the unguarded division reports a zero divisor.
                let (at, site) = if matches!(name, "OpDivInt" | "OpRemInt") {
                    ("_at", format!(", {}", self.site()))
                } else {
                    ("", String::new())
                };
                if a.kind == K::Int32 && b.kind == K::Int32 {
                    return Ok(E::new(
                        format!("{op32}{at}(cx, {}, {}{site})", a.code, b.code),
                        K::Int32,
                    ));
                }
                let wide = &op32[..op32.len() - 2];
                return Ok(E::new(
                    format!(
                        "loft_n32(cx, {wide}{at}(cx, {}, {}{site}))",
                        as_int(a)?,
                        as_int(b)?
                    ),
                    K::Int32,
                ));
            }
        }
        let e = self.expr(x, ind)?;
        if super::no_c_int32() {
            return Ok(E::new(
                format!("loft_w64(cx, loft_n32(cx, {}))", as_int(e)?),
                K::Int,
            ));
        }
        Ok(E::new(as_int32(e)?, K::Int32))
    }

    /// `target = if cond { t } else { e }`, each arm assigning it; a not-null test's else opens
    /// with `LOFT_COLD_PATH()` (see [`Self::null_test`]).
    fn assign_if(
        &mut self,
        cond: &Value,
        t: &Value,
        e: &Value,
        target: &str,
        c: CType,
        ind: usize,
    ) -> Result<(), String> {
        if let Some(want) = self.version_decided(cond) {
            return self.assign(if want { t } else { e }, target, c, ind);
        }
        if let Some(select) = self.null_select(cond, t, e, ind)? {
            self.line(ind, &format!("{target} = {select};"));
            return Ok(());
        }
        let null_test = self.null_test(cond);
        let cond_v = cond;
        // Only the test is evaluated before the `if`; each arm's work — its call temporaries
        // included — is emitted inside that arm's braces, so it runs only when the arm does.
        // `a && b` and `a || b` arrive as such an `if`, which is what keeps the right operand
        // unevaluated when the left decides (`@FR-E-And`, `@FR-E-Or`).
        let cond = self.expr(cond, ind)?;
        let cond = as_cond(cond)?;
        self.line(ind, &format!("if ({}) {{", bare(&cond)));
        self.assign(t, target, c, ind + 1)?;
        self.line(ind, "} else {");
        if null_test && !self.int_literal_fallback_value(cond_v, e) {
            self.line(ind + 1, "LOFT_COLD_PATH();");
        }
        self.assign(e, target, c, ind + 1)?;
        self.line(ind, "}");
        Ok(())
    }

    /// `@FR-R-NullSelect`: in a STRAIGHT counted loop ([`Self::select_vars`]) a float's or a
    /// single's `x ?? d` — `if x != null { x } else { d }`, `d` a literal or a variable, `x` the
    /// element the turn reads at the loop's counter — is the mask select `loft_nn_or_float` /
    /// `loft_nn_or_f32`: no branch, so the loop is one the C compiler can vectorise.  Anywhere
    /// else the discharge stays the branch `LOFT_COLD_PATH()` keeps.
    /// `LOFT_NO_NULL_SELECT=1` keeps the branch everywhere.
    fn null_select(
        &mut self,
        cond: &Value,
        t: &Value,
        e: &Value,
        ind: usize,
    ) -> Result<Option<String>, String> {
        if crate::env_once!(std::env::var("LOFT_NO_NULL_SELECT").is_ok_and(|v| v != "0")) {
            return Ok(None);
        }
        let Some((x, single)) = null_default(self.cx.data, cond, t, e) else {
            return Ok(None);
        };
        if !self
            .straight_loops
            .last()
            .is_some_and(|vars| vars.contains(&x))
        {
            return Ok(None);
        }
        let d = self.expr(e, ind)?;
        crate::rewrite_census::fired("R-NullSelect", 1);
        Ok(Some(if single {
            format!("loft_nn_or_f32({}, {})", self.var(x), as_single(d)?)
        } else {
            format!("loft_nn_or_float({}, {})", self.var(x), as_float(d)?)
        }))
    }

    /// The variables whose `??` [`Self::null_select`] writes as a select in loop `b`: none unless
    /// `b` is a counted range whose body is STRAIGHT — after its iterator nothing but
    /// assignments and operators: no loop, no `break`, `continue`, `return` or `yield`, no call
    /// of a function or through a function value, and no `if` but a number's `??`
    /// ([`null_default`]) — and then each variable such a `??` tests that is set from the
    /// element the turn reads at the counter (`OpGet…(OpGetVector…(v, size, counter), field)`).
    /// A value the loop computes — a step of an iteration, a function's answer — keeps its
    /// branch: there a select lengthens the chain each turn waits on, and no vector loop gains.
    fn select_vars(&self, b: &Block) -> Vec<u16> {
        let data = self.cx.data;
        let Ok(rc) = crate::loop_shape::range_counters(b, data) else {
            return Vec::new();
        };
        let counters = [rc.index, rc.loop_var];
        let body = &b.operators[1..];
        let crooked = body.iter().any(|op| {
            op.any_node(&mut |n| match n {
                Value::Loop(_)
                | Value::Break(_)
                | Value::Continue(_)
                | Value::Return(_)
                | Value::Yield(_)
                | Value::CallRef(..) => true,
                Value::Call(d, _) => !data.def(*d).name().starts_with("Op"),
                Value::If(c, t, e) => null_default(data, c, t, e).is_none(),
                _ => false,
            })
        });
        if crooked {
            return Vec::new();
        }
        let mut tested = Vec::new();
        for op in body {
            op.walk(&mut |n| {
                if let Value::If(c, t, e) = n
                    && let Some((x, _)) = null_default(data, c, t, e)
                {
                    tested.push(x);
                }
            });
        }
        let mut read = Vec::new();
        for op in body {
            op.walk(&mut |n| {
                if let Value::Set(x, rhs) = n
                    && tested.contains(x)
                    && element_at_counter(data, rhs, &counters)
                {
                    read.push(*x);
                }
            });
        }
        read
    }

    /// An integer's `?? <literal>` — a not-null test of an integer whose else gives a literal —
    /// stays a plain branch: the compiler makes it a select, which is cheaper than the
    /// predicted jump `LOFT_COLD_PATH()` keeps (hex_form `boundary_loops` -36 % on clang, -9 %
    /// on gcc).  A float's discharge keeps the marker: without it bench 11 `par` ran 23–49 %
    /// slower.  `LOFT_COLD_INT_LITERAL=1` marks these too.
    fn int_literal_fallback_value(&self, c: &Value, e: &Value) -> bool {
        if crate::env_once!(std::env::var("LOFT_COLD_INT_LITERAL").is_ok_and(|v| v != "0")) {
            return false;
        }
        matches!(c.unspan(), Value::Call(d, a) if a.len() == 1
            && matches!(self.cx.data.def(*d).name(), "OpConvBoolFromInt" | "OpConvBoolFromLong"))
            && matches!(e.unspan(), Value::Int(_) | Value::Long(_))
    }

    /// [`Self::int_literal_fallback_value`] for a statement `if`: its else assigns the literal.
    fn int_literal_fallback(&self, c: &Value, else_arm: &Value) -> bool {
        let one = match else_arm.unspan() {
            Value::Block(b) => {
                let ops: Vec<&Value> = b
                    .operators
                    .iter()
                    .filter(|o| !matches!(o.unspan(), Value::Line(_)))
                    .collect();
                match ops.as_slice() {
                    [one] => *one,
                    _ => return false,
                }
            }
            other => other,
        };
        matches!(one.unspan(), Value::Set(_, x) if self.int_literal_fallback_value(c, x))
    }

    /// Is `c` a not-null test (`x != null` of a number)?  Its else is the null's path, which
    /// `LOFT_COLD_PATH()` keeps a branch: a discharge is then a predicted jump, not a select in
    /// the dependency chain of the code around it.
    fn null_test(&self, c: &Value) -> bool {
        matches!(c.unspan(), Value::Call(d, a) if a.len() == 1
            && matches!(self.cx.data.def(*d).name(),
                "OpConvBoolFromFloat" | "OpConvBoolFromSingle"
                | "OpConvBoolFromInt" | "OpConvBoolFromLong"))
    }

    /// `@FR-R-Range`, as native writes it: an integer operator whose result the range proof
    /// (`opt::range::op_range`, over this function's facts) shows fits the type cannot fault,
    /// so it is the plain C operator — the exact value, the processor's instruction, and a
    /// signed operation the compiler may reason about (a counted loop's step is one: its
    /// wrapping or checked forms keep GCC from counting the loop).  Both lanes; a division
    /// only where the range excludes a zero divisor.  `LOFT_NO_RANGE_ARITH=1` keeps every
    /// operator checked, as on native.
    fn range_operator(
        &mut self,
        name: &str,
        args: &[Value],
        ind: usize,
    ) -> Result<Option<E>, String> {
        let Some(form) = crate::opt::range::plain_form(name, args.len()) else {
            return Ok(None);
        };
        if crate::env_once!(std::env::var("LOFT_NO_RANGE_ARITH").is_ok_and(|v| v != "0")) {
            return Ok(None);
        }
        let facts = self.nn_facts();
        let over = self.range_override.last().cloned();
        let ranges = over.as_deref().unwrap_or(&facts.1);
        if crate::opt::range::op_range_at_site(self.cx.data, &facts.0, ranges, name, args).is_none()
        {
            return Ok(None);
        }
        self.range_plain(form, name, args, ind)
    }

    /// Does `(R-Range)` prove the integer operator `name` over `args` cannot fault — the test
    /// [`Self::range_operator`] writes the plain operator on?
    pub(super) fn range_proves(&mut self, name: &str, args: &[Value]) -> bool {
        if crate::opt::range::plain_form(name, args.len()).is_none()
            || crate::env_once!(std::env::var("LOFT_NO_RANGE_ARITH").is_ok_and(|v| v != "0"))
        {
            return false;
        }
        let facts = self.nn_facts();
        let over = self.range_override.last().cloned();
        let ranges = over.as_deref().unwrap_or(&facts.1);
        crate::opt::range::op_range_at_site(self.cx.data, &facts.0, ranges, name, args).is_some()
    }

    /// `LOFT_TRACE_FACTS=1` — the non-sentinel and range facts a plain function's operators
    /// are written under, as they were derived: two lines on standard error,
    /// `[nn]<TAB>function<TAB>number=0|1 …` and `[ranges]<TAB>function<TAB>number=lo..hi …`,
    /// each sorted by variable number.  A twin's seeded facts are its caller's and print no
    /// line.  Layers of the loft-written generator's comparison (12-c-generator.md § The
    /// layers beside the unit); a function whose body asks no fact prints none.
    fn trace_facts(
        &self,
        nn: &std::collections::HashMap<u16, bool>,
        rv: &crate::opt::range::Ranges,
    ) {
        if !crate::env_once!(std::env::var("LOFT_TRACE_FACTS").is_ok_and(|v| v != "0"))
            || !self.nn_seed.is_empty()
            || !self.rg_seed.vars.is_empty()
            || !self.rg_seed.fields.is_empty()
        {
            return;
        }
        let name = self.cx.data.def(self.d).name();
        let mut held: Vec<(u16, bool)> = nn.iter().map(|(v, b)| (*v, *b)).collect();
        held.sort_unstable();
        let row: Vec<String> = held
            .iter()
            .map(|(v, b)| format!("{v}={}", u8::from(*b)))
            .collect();
        eprintln!("[nn]\t{name}\t{}", row.join(" "));
        let mut ranged: Vec<(u16, crate::opt::range::Range)> =
            rv.vars.iter().map(|(v, r)| (*v, *r)).collect();
        ranged.sort_unstable();
        let row: Vec<String> = ranged
            .iter()
            .map(|(v, (lo, hi))| format!("{v}={lo}..{hi}"))
            .collect();
        eprintln!("[ranges]\t{name}\t{}", row.join(" "));
    }

    /// This function's non-sentinel and range facts (`non_sentinel_vars`, `range_vars`), a
    /// `__nn` twin's seeded parameters included; computed once.
    fn nn_facts(
        &mut self,
    ) -> std::rc::Rc<(
        std::collections::HashMap<u16, bool>,
        crate::opt::range::Ranges,
    )> {
        if let Some(f) = &self.range_facts {
            f.clone()
        } else {
            {
                let data = self.cx.data;
                let def_body = data.body(self.d);
                let nn = crate::opt::non_sentinel::non_sentinel_vars_seeded(
                    data,
                    def_body.variables(),
                    def_body.code(),
                    &self.nn_seed,
                );
                let rv = crate::opt::range::range_vars(
                    data,
                    def_body.variables(),
                    def_body.code(),
                    &nn,
                    &self.char_walks,
                    &self.rg_seed,
                );
                self.trace_facts(&nn, &rv);
                let f = std::rc::Rc::new((nn, rv));
                self.range_facts = Some(f.clone());
                f
            }
        }
    }

    /// `@FR-R-RangedCall` — may this call of `d` take its `__rg` twin: the rule is on, `d` is a
    /// loft function whose ranged variant gains (`opt::ranged_call::variant_gains`), and every
    /// integer argument is proven within `[-L, L]` under this body's facts.  A generator's body
    /// keeps every call plain, as native's coroutine bodies do.
    fn ranged_call(&mut self, d: u32, args: &[Value], inv: bool) -> bool {
        let data = self.cx.data;
        // A twin is named by a mask beside the arguments, and a call of more than 63 arguments
        // has no twin name (the call site refuses one), so the ranged twin, an optimisation,
        // is not chosen there: the plain call is emitted instead of a refusal (a function of
        // 300 parameters, `tests/limits_full/the-counts-within-the-limit-compile.loft`).
        if !crate::opt::range::ranged_calls_enabled()
            || args.len() > 63
            || crate::env_once!(std::env::var("LOFT_NO_RANGE_ARITH").is_ok_and(|v| v != "0"))
            || self.gen_elem.is_some()
            || (d as usize) >= data.definitions.len()
            || !data.def(d).is_loft_defined(data.body(d))
            || !self.cx.body_seen(self.d, d)
            || !crate::opt::ranged_call::variant_gains(
                data,
                d,
                0,
                &mut self.cx.rg_gains.borrow_mut(),
            )
        {
            return false;
        }
        let facts = self.nn_facts();
        let over = self.range_override.last().cloned();
        let ranges = over.as_deref().unwrap_or(&facts.1);
        if !crate::opt::ranged_call::args_ranged(data, d, args, ranges, &facts.0) {
            return false;
        }
        // An `__inv` twin's scalar inputs are seeded too, so each must be proven here.
        if inv {
            let Some(inputs) = self.cx.callee_inputs(d) else {
                return false;
            };
            if crate::opt::ranged_call::scalar_inputs_ranged(
                data,
                self.vars,
                args,
                &inputs.scalars,
                ranges,
            )
            .is_err()
            {
                return false;
            }
        }
        crate::rewrite_census::fired("R-RangedCall", 1);
        true
    }

    /// The plain C operator for `name` over `args`, which `op_range` proved fault-free.
    fn range_plain(
        &mut self,
        form: &str,
        name: &str,
        args: &[Value],
        ind: usize,
    ) -> Result<Option<E>, String> {
        crate::rewrite_census::fired("R-Range", 1);
        // The proof's site, which `-DLOFT_VERIFY` names when the claim is false (`loft_cc.h`).
        let site = format!("\"R-Range:{}\"", self.cx.data.def(self.d).name());
        if form == "wrapping_neg" {
            let a = self.one(name, args, ind)?;
            return Ok(Some(E::new(
                format!("LOFT_PLAIN_NEG({}, {site})", as_int(a)?),
                K::Int,
            )));
        }
        let mac = match form {
            "wrapping_add" => "LOFT_PLAIN_ADD",
            "wrapping_sub" => "LOFT_PLAIN_SUB",
            "wrapping_mul" => "LOFT_PLAIN_MUL",
            "/" => "LOFT_PLAIN_DIV",
            "%" => "LOFT_PLAIN_REM",
            other => return Err(format!("range_plain: no C form for `{other}`")),
        };
        let (a, b) = self.two(name, args, ind)?;
        Ok(Some(E::new(
            format!("{mac}({}, {}, {site})", as_int(a)?, as_int(b)?),
            K::Int,
        )))
    }

    /// `LOFT_RELEASE_PASS_PROBE=1` (generation time): the release-pass probe's form of an
    /// integer operator or a float compare — the processor's wrapping arithmetic, each wrap defined
    /// (`loft_wrap_*` in `loft_rt.h`) — for the operators that are fault sites
    /// (`opt::ledger_sites::SiteOps`).  The `Nullable` forms and the null test keep their
    /// checks: they are the language's null semantics, not fault protection.  A MEASUREMENT
    /// instrument (@C129), never a build anyone ships.
    fn probe_operator(
        &mut self,
        name: &str,
        args: &[Value],
        ind: usize,
    ) -> Result<Option<E>, String> {
        if !crate::env_once!(std::env::var("LOFT_RELEASE_PASS_PROBE").is_ok_and(|v| v != "0")) {
            return Ok(None);
        }
        // A float compare is the plain C operator, as native's `FloatCompareEmitter` writes it
        // under the probe (`non_sentinel::plain_float_compare` names the operators).
        if let Some(op) = crate::opt::non_sentinel::plain_float_compare(name)
            && args.len() == 2
        {
            let (a, b) = self.two(name, args, ind)?;
            let (a, b) = if name.ends_with("Single") {
                (as_single(a)?, as_single(b)?)
            } else {
                (as_float(a)?, as_float(b)?)
            };
            return Ok(Some(E::new(format!("(({a}) {op} ({b}))"), K::Cond)));
        }
        let shift_k =
            || matches!(args.get(1).map(Value::unspan), Some(Value::Int(k)) if (0..64).contains(k));
        // A `Nullable` `+ - *` whose operands the non-sentinel proof holds never meets its
        // null: it is the plain operator, and wraps as the plain one does.
        let proven = matches!(
            name,
            "OpAddIntNullable" | "OpMinIntNullable" | "OpMulIntNullable"
        ) && {
            let nn = self.nn_facts();
            args.iter()
                .all(|a| crate::opt::non_sentinel::non_sentinel(self.cx.data, &nn.0, a))
        };
        let form = match (name, args.len()) {
            ("OpAddInt", 2) => "loft_wrap_add",
            ("OpMinInt", 2) => "loft_wrap_sub",
            ("OpMulInt", 2) => "loft_wrap_mul",
            ("OpAddIntNullable", 2) if proven => "loft_wrap_add",
            ("OpMinIntNullable", 2) if proven => "loft_wrap_sub",
            ("OpMulIntNullable", 2) if proven => "loft_wrap_mul",
            ("OpDivInt", 2) => "loft_wrap_div",
            ("OpRemInt", 2) => "loft_wrap_rem",
            ("OpLandInt", 2) => "&",
            ("OpLorInt", 2) => "|",
            ("OpEorInt", 2) => "^",
            ("OpSRightInt", 2) if shift_k() => ">>",
            ("OpMinSingleInt", 1) => {
                let a = self.one(name, args, ind)?;
                return Ok(Some(E::new(
                    format!("loft_wrap_neg(cx, {})", as_int(a)?),
                    K::Int,
                )));
            }
            _ => return Ok(None),
        };
        let (a, b) = self.two(name, args, ind)?;
        let (a, b) = (as_int(a)?, as_int(b)?);
        let text = if form.starts_with("loft_") {
            format!("{form}(cx, {a}, {b})")
        } else {
            format!("(({a}) {form} ({b}))")
        };
        Ok(Some(E::new(text, K::Int)))
    }

    /// The boolean and text operators, and printing.
    #[expect(clippy::too_many_lines, reason = "one arm per operator")]
    fn text_operator(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        match name {
            "OpEqBool" | "OpNeBool" => {
                let (a, b) = self.two(name, args, ind)?;
                let op = if name == "OpEqBool" { "==" } else { "!=" };
                Ok(compare(&as_bool(a)?, op, &as_bool(b)?))
            }
            "OpNot" => {
                let es = self.args(args, ind)?;
                let [a] =
                    <[E; 1]>::try_from(es).map_err(|_| "OpNot without one operand".to_string())?;
                Ok(E::new(format!("(!{})", as_cond(a)?), K::Cond))
            }
            "OpEqText" | "OpNeText" => {
                let (a, b) = self.text_two(name, args, ind)?;
                let neg = if name == "OpNeText" { "!" } else { "" };
                Ok(E::new(
                    format!("{neg}loft_str_eq(cx, {}, {})", as_view(a)?, as_view(b)?),
                    K::Cond,
                ))
            }
            "OpLtText" | "OpLeText" => {
                let (a, b) = self.text_two(name, args, ind)?;
                let f = if name == "OpLtText" {
                    "loft_text_lt"
                } else {
                    "loft_text_le"
                };
                Ok(E::new(
                    format!("{f}(cx, {}, {})", as_view(a)?, as_view(b)?),
                    K::Cond,
                ))
            }
            "OpAppendText" => {
                let [dest, val] = args else {
                    return Err("OpAppendText without two operands".into());
                };
                if let Some(e) = self.format_into_dest(dest, val, ind)? {
                    return Ok(e);
                }
                let dest = self.text_dest(dest)?;
                // A formatted value — `{ __work = ""; …; __work }` — is appended from its work
                // buffer itself, as native's `append_text(&mut big, &__work)` borrows it: the
                // append reads it at once and nothing writes the buffer in between, where the
                // block as an expression would copy it into a temporary first.
                if let Value::Block(b) = val.unspan()
                    && let Some((last, rest)) = b.operators.split_last()
                    && let Value::Var(w) = last.unspan()
                    && self.shapes[*w as usize] == CType::Text
                    && self.var(*w) != dest
                {
                    let w = *w;
                    self.nested(|wr| rest.iter().try_for_each(|o| wr.stmt(o, ind)))?;
                    let val = self.expr(&Value::Var(w), ind)?;
                    return Ok(E::new(
                        format!("loft_text_concat(cx, &{dest}, {})", as_view(val)?),
                        K::Void,
                    ));
                }
                let [val] = <[E; 1]>::try_from(self.text_reads(std::slice::from_ref(val), ind)?)
                    .map_err(|_| "OpAppendText without its value".to_string())?;
                Ok(E::new(
                    format!("loft_text_concat(cx, &{dest}, {})", as_view(val)?),
                    K::Void,
                ))
            }
            "OpFormatInt" | "OpFormatLong" => self.format_long(name, args, ind),
            "OpFormatText" => {
                let [dest, val, width, dir, token] = args else {
                    return Err("OpFormatText with an unexpected operand list".into());
                };
                let dest = self.text_dest(dest)?;
                let (Value::Int(dir), Value::Int(token)) = (dir.unspan(), token.unspan()) else {
                    return Err("OpFormatText with a computed format".into());
                };
                let (val, width) = self.text_two(name, &[val, width], ind)?;
                Ok(E::new(
                    format!(
                        "loft_format_text(cx, &{dest}, {}, {}, {dir}, {token})",
                        as_view(val)?,
                        as_int(width)?
                    ),
                    K::Void,
                ))
            }
            "OpFormatDatabase" => self.format_database(args, ind),
            "OpFreeText" => {
                let [dest] = args else {
                    return Err("OpFreeText without one operand".into());
                };
                // A member that is itself a tuple frees each text it holds, at any depth, as the
                // bytecode's `emit_tuple_text_free` does.
                if let Value::TupleGet(var, i) = dest.unspan()
                    && let CType::Tuple(id) = self.shapes[*var as usize]
                    && let Some(CType::Tuple(inner)) = self.cx.tuple_shapes(id).get(*i as usize)
                {
                    let mut frees = Vec::new();
                    self.tuple_text_leaves(&format!("{}.f{i}", self.var(*var)), *inner, &mut frees);
                    let code = frees
                        .iter()
                        .map(|t| format!("loft_text_free(cx, &{t})"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Ok(E::new(
                        if code.is_empty() {
                            "((void) 0)".into()
                        } else {
                            format!("({code})")
                        },
                        K::Void,
                    ));
                }
                // A borrowed walk variable views the element: its release frees nothing — but a
                // tested borrow's own text, which its copying path filled.
                if let Value::Var(v) = dest.unspan()
                    && self.borrowed[*v as usize]
                {
                    if self.tested.contains_key(v) {
                        return Ok(E::new(format!("loft_text_free(cx, &loft_own{v})"), K::Void));
                    }
                    return Ok(E::new("((void) 0)", K::Void));
                }
                let dest = self.text_dest(dest)?;
                Ok(E::new(format!("loft_text_free(cx, &{dest})"), K::Void))
            }
            "OpPrint" => {
                let es = self.text_reads(args, ind)?;
                let [a] = <[E; 1]>::try_from(es)
                    .map_err(|_| "OpPrint without one operand".to_string())?;
                Ok(E::new(format!("loft_print(cx, {})", as_view(a)?), K::Void))
            }
            _ => self.scalar_operator(name, args, ind),
        }
    }

    /// An integer into a format string: `ops::format_long`.
    fn format_long(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        let [dest, val, radix, width, token, plus, note, dir] = args else {
            return Err(format!("{name} with an unexpected operand list"));
        };
        let dest = self.text_dest(dest)?;
        let (
            Value::Int(radix),
            Value::Int(token),
            Value::Boolean(plus),
            Value::Boolean(note),
            Value::Int(dir),
        ) = (
            radix.unspan(),
            token.unspan(),
            plus.unspan(),
            note.unspan(),
            dir.unspan(),
        )
        else {
            return Err(format!("{name} with a computed format"));
        };
        let (val, width) = self.two(name, &[val, width], ind)?;
        // @PLN217 — a value held in 32 bits is formatted in 32 bits (`loft_format_int32`).
        let (f, val) = if val.kind == K::Int32 {
            ("loft_format_int32", val.code)
        } else {
            ("loft_format_long", as_int(val)?)
        };
        Ok(E::new(
            format!(
                "{f}(cx, &{dest}, {}, {radix}, {}, {token}, {}, {}, {dir})",
                val,
                as_int(width)?,
                u8::from(*plus),
                u8::from(*note)
            ),
            K::Void,
        ))
    }

    /// `T.to_json()` / `T.to_json_pretty()` of a record (`Stores::show_json`): its type's
    /// render function in the JSON form; `T.parse(JsonValue)`, the walk over the tree; `None`
    /// for another native.
    fn struct_json_native(
        &mut self,
        name: &str,
        args: &[Value],
        ind: usize,
    ) -> Result<Option<E>, String> {
        let pretty = match name {
            "n_struct_to_json" => 0,
            "n_struct_to_json_pretty" => 1,
            // `T.parse(JsonValue)`: the struct walk over the tree (`loft_parse.h`).
            "n_struct_from_jsonvalue" => {
                let [val, tp] = args else {
                    return Err(format!("{name} with an unexpected operand list"));
                };
                let tp =
                    u16::try_from(Self::literal(tp, "type")?).map_err(|_| "a type out of range")?;
                self.cx.parse_type(tp)?;
                let val = self.expr(val, ind)?;
                return Ok(Some(E::new(
                    format!(
                        "loft_struct_from_jsonvalue(cx, loft_ptypes, {}, {tp_c})",
                        as_ref(val)?,
                        tp_c = self.cx.parse_number(tp)
                    ),
                    K::Ref,
                )));
            }
            // The same two reads where the program computes a default: the drain around the call
            // fills it, and the cast takes the record.
            "n_store_parse_ahead_json" => {
                let [val, tp] = args else {
                    return Err(format!("{name} with an unexpected operand list"));
                };
                let tp =
                    u16::try_from(Self::literal(tp, "type")?).map_err(|_| "a type out of range")?;
                self.cx.parse_type(tp)?;
                let val = self.expr(val, ind)?;
                return Ok(Some(E::new(
                    format!(
                        "loft_store_parse_ahead_json(cx, loft_ptypes, {}, {tp_c})",
                        as_ref(val)?,
                        tp_c = self.cx.parse_number(tp)
                    ),
                    K::Bool,
                )));
            }
            "n_store_parse_ahead" => {
                let [val, tp, checked] = args else {
                    return Err(format!("{name} with an unexpected operand list"));
                };
                let tp =
                    u16::try_from(Self::literal(tp, "type")?).map_err(|_| "a type out of range")?;
                self.cx.parse_type(tp)?;
                let checked = matches!(checked.unspan(), Value::Boolean(true));
                let val = self.expr(val, ind)?;
                return Ok(Some(E::new(
                    format!(
                        "loft_store_parse_ahead(cx, loft_ptypes, {}, {tp_c}, {})",
                        as_view(val)?,
                        u8::from(checked),
                        tp_c = self.cx.parse_number(tp)
                    ),
                    K::Bool,
                )));
            }
            _ => return Ok(None),
        };
        let [val, tp] = args else {
            return Err(format!("{name} with an unexpected operand list"));
        };
        let tp = u16::try_from(Self::literal(tp, "type")?).map_err(|_| "a type out of range")?;
        self.cx.show_type(tp)?;
        let val = self.expr(val, ind)?;
        let t = self.temp(CType::Text);
        self.line(ind, &format!("loft_text_free(cx, &{t});"));
        let call = self.cx.show_top_call(
            tp,
            &format!("&{t}"),
            &as_ref(val)?,
            &(2 | pretty).to_string(),
        );
        self.line(ind, &format!("{call};"));
        Ok(Some(self.held(t, CType::Text)))
    }

    /// `{v}` of a record or a vector: the type's render function (`show.rs`).
    fn format_database(&mut self, args: &[Value], ind: usize) -> Result<E, String> {
        let [dest, val, tp, fmt] = args else {
            return Err("OpFormatDatabase with an unexpected operand list".into());
        };
        let dest = self.text_dest(dest)?;
        let tp = u16::try_from(Self::literal(tp, "type")?).map_err(|_| "a type out of range")?;
        let fmt = Self::literal(fmt, "format")?;
        self.cx.show_type(tp)?;
        let val = self.expr(val, ind)?;
        Ok(E::new(
            self.cx
                .show_top_call(tp, &format!("&{dest}"), &as_ref(val)?, &fmt.to_string()),
            K::Void,
        ))
    }

    /// The conversions and the text measures.
    fn scalar_operator(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        match name {
            "OpLengthText" | "OpSizeText" => {
                let es = self.args(args, ind)?;
                let [a] =
                    <[E; 1]>::try_from(es).map_err(|_| format!("{name} without one operand"))?;
                let f = if name == "OpLengthText" {
                    "loft_text_length"
                } else {
                    "loft_text_size"
                };
                // @PLN217 — a text's length and size are counts: the build's integer.
                Ok(E::new(format!("{f}(cx, {})", as_view(a)?), wint()))
            }
            "OpRangeDefault" => {
                let [v, lo, hi, dflt] = args else {
                    return Err("OpRangeDefault with an unexpected operand list".into());
                };
                let lo = Self::literal(lo, "range bound")?;
                let hi = Self::literal(hi, "range bound")?;
                let dflt = Self::literal(dflt, "range default")?;
                let v = self.expr(v, ind)?;
                Ok(E::new(
                    format!(
                        "loft_range_default_at(cx, {}, {}, {}, {}, {})",
                        as_int(v)?,
                        c_long(lo),
                        c_long(hi),
                        c_long(dflt),
                        self.site()
                    ),
                    K::Int,
                ))
            }
            "OpMinSingleInt" | "OpMinSingleLong" => {
                let es = self.args(args, ind)?;
                let [a] =
                    <[E; 1]>::try_from(es).map_err(|_| format!("{name} without one operand"))?;
                Ok(E::new(format!("loft_neg(cx, {})", as_int(a)?), K::Int))
            }
            "OpConvBoolFromInt" | "OpConvBoolFromLong" => {
                let es = self.args(args, ind)?;
                let [a] =
                    <[E; 1]>::try_from(es).map_err(|_| format!("{name} without one operand"))?;
                Ok(E::new(format!("({} != LOFT_NULL)", as_int(a)?), K::Cond))
            }
            "OpConvIntFromNull" | "OpConvLongFromNull" => Ok(E::new("LOFT_NULL", K::Int)),
            "OpConvEnumFromNull" => Ok(E::new("(uint8_t) 255", K::Enum)),
            "OpConstEnum" => self.expr(args.first().ok_or("OpConstEnum without a value")?, ind),
            "OpConvIntFromEnum" => {
                let a = self.one(name, args, ind)?;
                let a = as_enum(a)?;
                Ok(E::new(
                    format!("({a} == 255 ? LOFT_NULL : (int64_t) {a})"),
                    K::Int,
                ))
            }
            "OpCastEnumFromInt" => {
                let a = self.one(name, args, ind)?;
                let a = as_int(a)?;
                Ok(E::new(
                    format!("({a} == LOFT_NULL ? (uint8_t) 255 : (uint8_t) {a})"),
                    K::Enum,
                ))
            }
            "OpConvBoolFromEnum" => {
                let a = self.one(name, args, ind)?;
                let a = as_enum(a)?;
                Ok(E::new(format!("({a} != 255 && {a} != 0)"), K::Cond))
            }
            "OpCastTextFromEnum" => {
                let [v, tp] = args else {
                    return Err("OpCastTextFromEnum with an unexpected operand list".into());
                };
                let tp = u16::try_from(Self::literal(tp, "type")?)
                    .map_err(|_| "a type out of range".to_string())?;
                // A byte past the last variant (one read from a file or an image) has no name:
                // it renders as null, as the interpreter's `enum_val` answers.
                let names = self.cx.enum_names(tp);
                let v = self.expr(v, ind)?;
                let t = self.temp(CType::Enum);
                self.line(ind, &format!("{t} = {};", as_enum(v)?));
                Ok(E::new(
                    format!(
                        "({t} == 0 || {t} >= sizeof {names} / sizeof *{names} ? loft_null_text(cx) : loft_lit(cx, {names}[{t}], strlen({names}[{t}])))"
                    ),
                    K::View,
                ))
            }
            "OpCastVectorFromText" | "OpCastEnumFromText" => self.cast_from_text(name, args, ind),
            _ => self.float_operator(name, args, ind),
        }
    }

    /// A value read from a text: a type's whole record (`Stores::record_from_text`) or a plain
    /// enum's value by its name (`Stores::to_enum`).
    fn cast_from_text(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        match name {
            // `Stores::record_from_text`: a new store holding the type the text describes.
            "OpCastVectorFromText" => {
                let [v, tp, checked] = args else {
                    return Err("OpCastVectorFromText with an unexpected operand list".into());
                };
                let tp = u16::try_from(Self::literal(tp, "type")?)
                    .map_err(|_| "a type out of range".to_string())?;
                self.cx.parse_type(tp)?;
                let checked = Self::literal(checked, "checked")?;
                let v = self.expr(v, ind)?;
                if checked & 2 != 0 {
                    return Ok(E::new(
                        format!("((void) ({}), loft_take_parsed(cx))", as_view(v)?),
                        K::Ref,
                    ));
                }
                Ok(E::new(
                    format!(
                        "loft_record_from_text(cx, loft_ptypes, {}, {tp_c}, {checked})",
                        as_view(v)?,
                        tp_c = self.cx.parse_number(tp)
                    ),
                    K::Ref,
                ))
            }
            // `Stores::to_enum`: the value whose name the text is, 0 for none.
            "OpCastEnumFromText" => {
                let [v, tp] = args else {
                    return Err("OpCastEnumFromText with an unexpected operand list".into());
                };
                let tp = u16::try_from(Self::literal(tp, "type")?)
                    .map_err(|_| "a type out of range".to_string())?;
                let names = self.cx.enum_names(tp);
                let v = self.expr(v, ind)?;
                Ok(E::new(
                    format!(
                        "loft_enum_of_text(cx, {names}, sizeof {names} / sizeof *{names}, {})",
                        as_view(v)?
                    ),
                    K::Enum,
                ))
            }
            _ => Err(format!("operator {name}")),
        }
    }

    /// The float and single operators: `Float` names a double, `Single` a float.
    fn float_operator(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        /// `(operator, single?, C spelling)` for the binary arithmetic.
        const INFIX: &[(&str, bool, &str)] = &[
            ("OpAddFloat", false, "+"),
            ("OpMinFloat", false, "-"),
            ("OpMulFloat", false, "*"),
            ("OpDivFloatNullable", false, "/"),
            ("OpAddSingle", true, "+"),
            ("OpMinSingle", true, "-"),
            ("OpMulSingle", true, "*"),
            ("OpDivSingleNullable", true, "/"),
        ];
        /// `(operator, single?, C function)` for the calls of two operands.
        const CALL2: &[(&str, bool, &str)] = &[
            ("OpRemFloatNullable", false, "fmod"),
            ("OpPowFloat", false, "pow"),
            ("OpRemSingleNullable", true, "fmodf"),
            ("OpPowSingle", true, "powf"),
        ];
        /// `(operator, single?, C comparison, negated?)`.
        const CMP: &[(&str, bool, &str, bool)] = &[
            ("OpEqFloat", false, "loft_feq", false),
            ("OpNeFloat", false, "loft_feq", true),
            ("OpLtFloat", false, "loft_flt", false),
            ("OpLeFloat", false, "loft_fle", false),
            // @PLN217 — two singles compare in single precision (`loft_feq32` …): the double
            // forms would widen both first, a library call each on a single-precision FPU.
            ("OpEqSingle", true, "loft_feq32", false),
            ("OpNeSingle", true, "loft_feq32", true),
            ("OpLtSingle", true, "loft_flt32", false),
            ("OpLeSingle", true, "loft_fle32", false),
        ];
        let shape = |single: bool| -> (K, fn(E) -> Result<String, String>) {
            if single {
                (K::Single, as_single)
            } else {
                (K::Float, as_float)
            }
        };
        // `@FR-E-Report` — the unguarded float division and remainder report a zero divisor.
        let div = match name {
            "OpDivFloat" => Some((false, "loft_fdiv_at")),
            "OpRemFloat" => Some((false, "loft_frem_at")),
            "OpDivSingle" => Some((true, "loft_sdiv_at")),
            "OpRemSingle" => Some((true, "loft_srem_at")),
            _ => None,
        };
        if let Some((single, f)) = div {
            let (k, conv) = shape(single);
            let (a, b) = self.two(name, args, ind)?;
            let site = self.site();
            return Ok(E::new(
                format!("{f}(cx, {}, {}, {site})", conv(a)?, conv(b)?),
                k,
            ));
        }
        if let Some((_, single, op)) = INFIX.iter().find(|(n, _, _)| *n == name) {
            let (k, conv) = shape(*single);
            let (a, b) = self.two(name, args, ind)?;
            return Ok(E::new(format!("({} {op} {})", conv(a)?, conv(b)?), k));
        }
        if let Some((_, single, f)) = CALL2.iter().find(|(n, _, _)| *n == name) {
            let (k, conv) = shape(*single);
            let (a, b) = self.two(name, args, ind)?;
            return Ok(E::new(super::call_c(f, &[conv(a)?, conv(b)?]), k));
        }
        if let Some((_, single, f, neg)) = CMP.iter().find(|(n, _, _, _)| *n == name) {
            let (_, conv) = shape(*single);
            let (a, b) = self.two(name, args, ind)?;
            let neg = if *neg { "!" } else { "" };
            return Ok(E::new(
                format!("{neg}{}", super::call_c(f, &[conv(a)?, conv(b)?])),
                K::Cond,
            ));
        }
        let unary = match name {
            "OpMinSingleFloat" => Some((false, "-")),
            "OpMinSingleSingle" => Some((true, "-")),
            "OpAbsFloat" => Some((false, "fabs")),
            "OpAbsSingle" => Some((true, "fabsf")),
            _ => None,
        };
        if let Some((single, f)) = unary {
            let (k, conv) = shape(single);
            let a = self.one(name, args, ind)?;
            return Ok(E::new(format!("({})", super::call_c(f, &[conv(a)?])), k));
        }
        self.float_conversion(name, args, ind)
    }

    /// `f.bits()` / `float_from_bits(v)` and the `single` pair: the IEEE-754 pattern moved, not
    /// converted (`loft_f2bits` and its siblings); `None` for any other operator.
    fn float_bits(&mut self, name: &str, args: &[Value], ind: usize) -> Option<Result<E, String>> {
        let (f, k) = match name {
            "OpFloatBits" => ("loft_f2bits", K::Int),
            "OpFloatFromBits" => ("loft_bits2f", K::Float),
            "OpSingleBits" => ("loft_s2bits", K::Int),
            "OpSingleFromBits" => ("loft_bits2s", K::Single),
            _ => return None,
        };
        Some((|| {
            let a = self.one(name, args, ind)?;
            let a = match name {
                "OpFloatBits" => as_float(a)?,
                "OpSingleBits" => as_single(a)?,
                _ => as_int(a)?,
            };
            Ok(E::new(format!("{f}(cx, {a})"), k))
        })())
    }

    /// The conversions to and from floats, their math functions and their fields.
    #[expect(
        clippy::too_many_lines,
        reason = "a routing table, one row per float native"
    )]
    fn float_conversion(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        if let Some(e) = self.float_bits(name, args, ind) {
            return e;
        }
        match (name, args) {
            ("OpConvFloatFromNull", []) => Ok(E::new("(double) NAN", K::Float)),
            ("OpConvSingleFromNull", []) => Ok(E::new("(float) NAN", K::Single)),
            ("OpConvFloatFromInt" | "OpConvFloatFromLong", [_]) => {
                let a = self.one(name, args, ind)?;
                Ok(E::new(format!("loft_i2f(cx, {})", as_int(a)?), K::Float))
            }
            ("OpConvSingleFromInt", [_]) => {
                let a = self.one(name, args, ind)?;
                // @PLN217 — an integer held in 32 bits converts in 32 bits.
                if a.kind == K::Int32 {
                    return Ok(E::new(format!("loft_i2s32(cx, {})", a.code), K::Single));
                }
                Ok(E::new(format!("loft_i2s(cx, {})", as_int(a)?), K::Single))
            }
            ("OpCastIntFromFloat", [_]) => {
                let a = self.one(name, args, ind)?;
                Ok(E::new(
                    format!("loft_f2i_at(cx, {}, {})", as_float(a)?, self.site()),
                    K::Int,
                ))
            }
            ("OpCastIntFromSingle", [_]) => {
                let a = self.one(name, args, ind)?;
                Ok(E::new(
                    format!(
                        "loft_f2i_at(cx, (double) {}, {})",
                        as_single(a)?,
                        self.site()
                    ),
                    K::Int,
                ))
            }
            ("OpConvBoolFromFloat", [_]) => {
                let a = self.one(name, args, ind)?;
                Ok(E::new(format!("(!isnan({}))", as_float(a)?), K::Cond))
            }
            ("OpConvBoolFromSingle", [_]) => {
                let a = self.one(name, args, ind)?;
                Ok(E::new(format!("(!isnan({}))", as_single(a)?), K::Cond))
            }
            ("OpCastSingleFromFloat", [_]) => {
                let a = self.one(name, args, ind)?;
                Ok(E::new(format!("((float) {})", as_float(a)?), K::Single))
            }
            ("OpConvFloatFromSingle", [_]) => {
                let a = self.one(name, args, ind)?;
                Ok(E::new(format!("((double) {})", as_single(a)?), K::Float))
            }
            // The constants as the shortest literals that round-trip to Rust's own: `M_PI` and
            // `M_E` are POSIX, and `-std=c11` does not declare them.
            ("OpMathPiFloat", []) => Ok(E::new(format!("{:?}", std::f64::consts::PI), K::Float)),
            ("OpMathEFloat", []) => Ok(E::new(format!("{:?}", std::f64::consts::E), K::Float)),
            ("OpMathFuncFloat" | "OpMathFuncSingle", [id, v]) => {
                let id = Self::literal(id, "math function")?;
                let a = self.expr(v, ind)?;
                Ok(if name.ends_with("Single") {
                    E::new(
                        format!("loft_math1s(cx, {id}, {})", as_single(a)?),
                        K::Single,
                    )
                } else {
                    E::new(format!("loft_math1(cx, {id}, {})", as_float(a)?), K::Float)
                })
            }
            ("OpMathFunc2Float" | "OpMathFunc2Single", [id, a, b]) => {
                let id = Self::literal(id, "math function")?;
                let (a, b) = self.two(name, &[a, b], ind)?;
                Ok(if name.ends_with("Single") {
                    E::new(
                        format!(
                            "loft_math2s(cx, {id}, {}, {})",
                            as_single(a)?,
                            as_single(b)?
                        ),
                        K::Single,
                    )
                } else {
                    E::new(
                        format!("loft_math2(cx, {id}, {}, {})", as_float(a)?, as_float(b)?),
                        K::Float,
                    )
                })
            }
            ("OpFormatFloat" | "OpFormatSingle", [dest, val, width, prec, token, plus, dir]) => {
                let dest = self.text_dest(dest)?;
                let (Value::Int(token), Value::Boolean(plus)) = (token.unspan(), plus.unspan())
                else {
                    return Err(format!("{name} with a computed format"));
                };
                let es = self.args(&[val, width, prec, dir], ind)?;
                let [val, width, prec, dir] =
                    <[E; 4]>::try_from(es).map_err(|_| "format operands".to_string())?;
                let (val, single) = if name == "OpFormatSingle" {
                    (format!("(double) {}", as_single(val)?), 1)
                } else {
                    (as_float(val)?, 0)
                };
                Ok(E::new(
                    format!(
                        "loft_format_float(cx, &{dest}, {val}, {}, {}, {token}, {}, (int) {}, {single})",
                        as_int(width)?,
                        as_int(prec)?,
                        u8::from(*plus),
                        as_int(dir)?
                    ),
                    K::Void,
                ))
            }
            _ => self.store_operator(name, args, ind),
        }
    }

    /// An integer literal operand of an operator: a field offset, a size, a type number.
    fn literal(v: &Value, what: &str) -> Result<i64, String> {
        match v.unspan() {
            Value::Int(i) => Ok(i64::from(*i)),
            Value::Long(l) => Ok(*l),
            _ => Err(format!("a computed {what}")),
        }
    }

    /// The operators over stores: records and their fields, vectors.
    /// The frees of a store, or `None` for another operator.
    fn free_operator(
        &mut self,
        name: &str,
        args: &[Value],
        ind: usize,
    ) -> Result<Option<E>, String> {
        let e = match (name, args) {
            // A function variable's scope-exit free releases its closure record, as native's
            // does (`var_f.1`): a closure handed back by its defining function has no other
            // release.  One built here is also freed through its own record variable first,
            // and a store already free stays as it is (`loft_free_ref`).
            ("OpFreeRef", [Value::Var(v)]) if self.shapes[*v as usize] == CType::Fn => Ok(E::new(
                format!("loft_free_var(cx, &{}.clos)", self.var(*v)),
                K::Void,
            )),
            // A variable's free resets it to the sentinel, as native's does: the next pass's
            // pre-build free of it is then a no-op instead of a release of a reused slot.
            ("OpFreeRef", [Value::Var(v)]) if self.shapes[*v as usize] == CType::Ref => Ok(E::new(
                format!("loft_free_var(cx, &{})", self.var(*v)),
                K::Void,
            )),
            ("OpFreeRef", [r]) => {
                let r = self.expr(r, ind)?;
                Ok(E::new(
                    format!("loft_free_ref(cx, {})", as_ref(r)?),
                    K::Void,
                ))
            }
            // `@FR-H-FreeNull` — the kept free (`OpFreeRefIfDistinct(v, OpNullRefSentinel())`,
            // see the interpreter's `generate_call`): the plain free of a variable and its reset,
            // with no identity or protection test (@PLN239 P1 S1).
            ("OpFreeRefIfDistinct", [Value::Var(v), w])
                if self.shapes[*v as usize] == CType::Ref
                    && matches!(w.unspan(), Value::Call(n, a) if a.is_empty()
                        && self.cx.data.def(*n).name() == "OpNullRefSentinel")
                    && !crate::keys::env_set("LOFT_NO_KEPT_FREE") =>
            {
                Ok(E::new(
                    format!("loft_free_var(cx, &{})", self.var(*v)),
                    K::Void,
                ))
            }
            ("OpFreeRefIfDistinct", [Value::Var(v), w])
                if self.shapes[*v as usize] == CType::Ref =>
            {
                let w = self.expr(w, ind)?;
                Ok(E::new(
                    format!(
                        "loft_free_var_distinct(cx, &{}, {})",
                        self.var(*v),
                        as_ref(w)?
                    ),
                    K::Void,
                ))
            }
            ("OpFreeRefIfDistinct", [_, _]) => {
                let (p, w) = self.two(name, args, ind)?;
                Ok(E::new(
                    format!("loft_free_displaced(cx, {}, {})", as_ref(p)?, as_ref(w)?),
                    K::Void,
                ))
            }
            _ => return Ok(None),
        };
        e.map(Some)
    }

    /// `@FR-R-AppendTwin` — in a twin the buffer is the caller's vector: its length reset is
    /// skipped and it is minted only where the caller handed none.
    fn append_twin_buffer_op(
        &mut self,
        name: &str,
        args: &[Value],
        ind: usize,
    ) -> Result<Option<E>, String> {
        let Some(buf) = self.ap_buf else {
            return Ok(None);
        };
        match (name, args) {
            ("OpSetInt4", [Value::Var(w), ..]) if *w == buf => {
                Ok(Some(E::new("((void) 0)", K::Void)))
            }
            ("OpDatabase", [Value::Var(w), _]) if *w == buf => {
                let b = self.var(*w);
                self.ap_buf = None;
                let mint = self.store_operator(name, args, ind);
                self.ap_buf = Some(buf);
                crate::rewrite_census::fired("R-AppendTwin/mint", 1);
                Ok(Some(E::new(
                    format!("if ({b}.store_nr == 0xFFFF) {{ {}; }}", mint?.code),
                    K::Void,
                )))
            }
            _ => Ok(None),
        }
    }

    /// `@FR-R-SliceArg`: a slice handed to a `const` parameter is copied into a pooled carrier,
    /// which keeps its vector record — so the zeroing of the fresh wrapper's field that follows
    /// the mint is no part of it.
    fn slice_carrier_operator(&mut self, name: &str, args: &[Value]) -> Result<Option<E>, String> {
        if self.slice_carriers.is_empty() {
            return Ok(None);
        }
        match (name, args) {
            ("OpDatabase", [Value::Var(var), tp]) if self.slice_carriers.contains(var) => {
                let tp = u16::try_from(Self::literal(tp, "type")?)
                    .map_err(|_| "a type number out of range".to_string())?;
                let size = self.cx.stores.enum_parent_size(tp);
                self.cx.describe_type(tp);
                self.cx.copy_type(tp)?;
                crate::rewrite_census::fired("R-SliceArg", 1);
                Ok(Some(E::new(
                    format!(
                        "loft_slice_take(cx, loft_types, &{}, {size}, {tp_c})",
                        self.var(*var),
                        tp_c = self.cx.type_number(tp)
                    ),
                    K::Void,
                )))
            }
            ("OpSetInt4", [Value::Var(var), Value::Int(0), Value::Int(0)])
                if self.slice_carriers.contains(var) =>
            {
                Ok(Some(E::new("((void) 0)", K::Void)))
            }
            _ => Ok(None),
        }
    }

    /// `OpDatabase(v, tp)`: a record of `tp` minted into `v`'s store; a vector wrapper through
    /// its descriptor, keeping a reused buffer's room (`@FR-H-KeepRoom`).
    fn database_operator(&mut self, v: u16, tp: &Value) -> Result<E, String> {
        let tp = Self::literal(tp, "type")?;
        let tp = u16::try_from(tp).map_err(|_| "a type number out of range".to_string())?;
        let size = self.cx.stores.enum_parent_size(tp);
        self.cx.describe_type(tp);
        let var = self.var(v);
        if self.cx.stores.is_vector_wrapper(tp) {
            // A place's old collection is released through the wrapper's descriptor; a
            // reused buffer keeps the room its vector reached (`@FR-H-KeepRoom`).
            self.cx.copy_type(tp)?;
            self.cx.name_types();
            self.room_minted.insert(v, tp);
            return Ok(E::new(
                format!(
                    "loft_database_room(cx, loft_types, loft_ntypes, &{var}, {size}, {})",
                    self.cx.type_number(tp)
                ),
                K::Void,
            ));
        }
        Ok(E::new(
            format!(
                "loft_database_typed(cx, &{var}, {size}, {})",
                self.cx.type_number(tp)
            ),
            K::Void,
        ))
    }

    /// `@FR-R-AppendTwin`'s window clause — a text's bytes or a scalar vector's elements appended
    /// to one of the twin's window paths go through the caller's window.
    fn apw_operator(
        &mut self,
        name: &str,
        args: &[Value],
        ind: usize,
    ) -> Result<Option<E>, String> {
        let Some(size) = self.apw else {
            return Ok(None);
        };
        let Some(Value::Var(x)) = args.first().map(Value::unspan) else {
            return Ok(None);
        };
        if !self.ap_views.contains(x) {
            return Ok(None);
        }
        let pv = self.var(*x);
        match (name, args) {
            ("OpAppendTextBytes", [_, t, lo, hi]) => {
                let es = self.args(&[t, lo, hi], ind)?;
                let [t, lo, hi] = <[E; 3]>::try_from(es)
                    .map_err(|_| "a byte append without its operands".to_string())?;
                Ok(Some(E::new(
                    format!(
                        "loft_win_text(cx, &(*loft_apw), {pv}, {}, {}, {})",
                        as_view(t)?,
                        as_int(lo)?,
                        as_int(hi)?
                    ),
                    K::Void,
                )))
            }
            ("OpAppendVector", [_, src, _]) => {
                let e = self.expr(src, ind)?;
                Ok(Some(E::new(
                    format!(
                        "loft_win_vec(cx, &(*loft_apw), {pv}, {}, {size})",
                        as_ref(e)?
                    ),
                    K::Void,
                )))
            }
            // The self-replace a buffer's own view delivers: nothing changes.
            ("OpReplaceVector", [_, Value::Var(o), _]) if self.ap_views.contains(o) => {
                Ok(Some(E::new("((void) 0)", K::Void)))
            }
            ("OpSliceVector", [_, src, lo, hi, _]) => {
                let es = self.args(&[src, lo, hi], ind)?;
                let [src, lo, hi] = <[E; 3]>::try_from(es)
                    .map_err(|_| "a slice without its operands".to_string())?;
                Ok(Some(E::new(
                    format!(
                        "loft_win_slice(cx, &(*loft_apw), {pv}, {}, {}, {}, {size})",
                        as_ref(src)?,
                        as_int(lo)?,
                        as_int(hi)?
                    ),
                    K::Void,
                )))
            }
            _ => Ok(None),
        }
    }

    /// `@FR-H-KeepRoom` — the zero of a wrapper's vector field right after its mint is not
    /// written: the mint left the vector empty, with the room it had reached.
    fn keep_room_operator(&mut self, name: &str, args: &[Value]) -> Option<E> {
        let ("OpSetInt4", [Value::Var(w), Value::Int(off), Value::Int(0)]) = (name, args) else {
            return None;
        };
        let tp = *self.room_minted.get(w)?;
        if self.cx.stores.wrapper_field_pos(tp) != Some(*off) {
            return None;
        }
        self.room_minted.remove(w);
        Some(E::new("((void) 0)", K::Void))
    }

    /// `OpSetInt` / `OpSetInt4`: an integer written into a record field of 8 or 4 bytes.
    fn set_int_operator(
        &mut self,
        name: &str,
        r: &Value,
        fld: &Value,
        val: &Value,
        ind: usize,
    ) -> Result<E, String> {
        let fld = Self::literal(fld, "field")?;
        let (r, val) = self.two(name, &[r, val], ind)?;
        // @PLN217 — a 4-byte field takes a value held in 32 bits as it stands.
        if name == "OpSetInt4" && val.kind == K::Int32 {
            return Ok(self.set_at(
                "loft_set_int4_32_at",
                &[as_ref(r)?, fld.to_string(), val.code],
            ));
        }
        let f = if name == "OpSetInt" {
            "loft_set_int_at"
        } else {
            "loft_set_int4_at"
        };
        Ok(self.set_at(f, &[as_ref(r)?, fld.to_string(), as_int(val)?]))
    }

    fn store_operator(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        if let Some(e) = self.free_operator(name, args, ind)? {
            return Ok(e);
        }
        if let Some(e) = self.slice_carrier_operator(name, args)? {
            return Ok(e);
        }
        if let Some(e) = self.append_twin_buffer_op(name, args, ind)? {
            return Ok(e);
        }
        if let Some(e) = self.keep_room_operator(name, args) {
            return Ok(e);
        }
        match (name, args) {
            // `@FR-R-RetAdopt` — the adopted local's witness is never minted, so neither is
            // its store nor the zero its vector field would have been given.
            ("OpDatabase" | "OpSetInt4", [Value::Var(w), ..])
                if self.adopt.is_some_and(|a| a.vdb == *w) =>
            {
                Ok(E::new("((void) 0)", K::Void))
            }
            // The C's local mint writes no defaults, so the no-prefill twin is the same mint.
            ("OpDatabase" | "OpDatabaseNP", [Value::Var(v), tp]) => self.database_operator(*v, tp),
            ("OpRefIsNull", [r]) => {
                let r = self.expr(r, ind)?;
                Ok(E::new(
                    format!("({}.store_nr == 0xFFFF)", as_ref(r)?),
                    K::Cond,
                ))
            }
            ("OpNullRefSentinel", []) => Ok(E::new("loft_ref_null(cx)", K::Ref)),
            ("OpConvBoolFromRef", [r]) => {
                let r = self.expr(r, ind)?;
                Ok(E::new(format!("({}.rec != 0)", as_ref(r)?), K::Cond))
            }
            ("OpRefAlias", [r]) => self.expr(r, ind),
            ("OpGetInt", [r, fld]) => {
                let fld = Self::literal(fld, "field")?;
                let r = self.expr(r, ind)?;
                Ok(E::new(
                    format!("loft_get_int(cx, {}, {fld})", as_ref(r)?),
                    K::Int,
                ))
            }
            ("OpSetInt" | "OpSetInt4", [r, fld, val]) => {
                self.set_int_operator(name, r, fld, val, ind)
            }
            ("OpCopyRecord", [src, dst, tp]) => {
                let raw = Self::literal(tp, "type")?;
                let raw =
                    u16::try_from(raw).map_err(|_| "a type number out of range".to_string())?;
                let tp = self.copyable(raw & crate::keys::COPY_TP_MASK)?;
                let free = u8::from(raw & crate::keys::COPY_FREE_SOURCE != 0)
                    | (u8::from(self.cx.swap_safe(tp)) << 1)
                    | (u8::from(raw & crate::keys::COPY_FRESH_DEST != 0) << 2);
                // `@FR-R-FlatCopy`: a type that owns no heap, its source kept, is its bytes.
                let flat = crate::opt::hoist::flat_copy(self.cx.stores, name, args);
                let (src, dst) = self.two(name, &[src, dst], ind)?;
                let (src, dst) = (as_ref(src)?, as_ref(dst)?);
                // The general site reports a write dropped into a null destination
                // (`loft_copy_record_at`); a fresh field's destination is never null.
                let at_site = self.site();
                let tp_c = self.cx.type_number(tp);
                let call = |s: &str, d: &str, at: bool| match flat {
                    Some(size) => {
                        crate::rewrite_census::fired("R-FlatCopy", 1);
                        format!(
                            "loft_copy_flat(cx, loft_types, {tp_c}, {s}, {d}, {free}, {size}, {at_site})"
                        )
                    }
                    None if at => format!(
                        "loft_copy_record_at(cx, loft_types, {tp_c}, {s}, {d}, {free}, {at_site})"
                    ),
                    None => format!("loft_copy_record(cx, loft_types, {tp_c}, {s}, {d}, {free})"),
                };
                // A copy into a field of an element being built, or into a fresh struct whose
                // default is not zero bytes: its null arm is the default.
                if self.fresh_default_tp(args).is_some() {
                    let (s, d) = (self.temp(CType::Ref), self.temp(CType::Ref));
                    let null_arm = self
                        .fresh_null_arm(args, &d)
                        .ok_or("a fresh field without its type")?;
                    self.line(ind, &format!("{s} = {src};"));
                    self.line(ind, &format!("{d} = {dst};"));
                    let copy = call(&s, &d, false);
                    self.line(
                        ind,
                        &format!("if ({s}.store_nr == 0xFFFF) {{ {null_arm} }} else {{ {copy}; }}"),
                    );
                    return Ok(E::new("((void) 0)", K::Void));
                }
                Ok(E::new(call(&src, &dst, true), K::Void))
            }
            ("OpMoveRecord" | "OpMoveField", [src, dst, tp]) => {
                self.move_op(name, src, dst, tp, ind)
            }
            ("OpGetField", [r, fld, _] | [r, fld]) => {
                let fld = Self::literal(fld, "field")?;
                let r = self.expr(r, ind)?;
                Ok(E::new(
                    format!("loft_field(cx, {}, {fld})", as_ref(r)?),
                    K::Ref,
                ))
            }
            _ => self.ref_operator(name, args, ind),
        }
    }

    /// `OpEvacuate(holder, fld, home, tp)` (`Stores::evacuate`, `@FR-H-RefHome`): the copy is
    /// placed in the holder's store as `OpPlaceRecord` places one.
    fn evacuate(
        &mut self,
        holder: &Value,
        fld: &Value,
        home: &Value,
        tp: &Value,
        ind: usize,
    ) -> Result<E, String> {
        let name = "OpEvacuate";
        let fld = Self::literal(fld, "field")?;
        let tp = u16::try_from(Self::literal(tp, "type")?).map_err(|_| "a type out of range")?;
        let tp = self.copyable(tp)?;
        let size = self.cx.stores.enum_parent_size(tp);
        let (image, n) = self.cx.default_image(tp);
        // The copy is placed in the holder's store as `OpPlaceRecord` places one.
        let foreign = self
            .value_type(holder)
            .and_then(|t| self.cx.root_type(&t, self.cx.data.def(self.d).source()))
            .and_then(|kt| self.cx.stores.root_vector_element_of(kt))
            .is_some_and(|elem| elem != tp);
        let (holder, home) = self.two(name, &[holder, home], ind)?;
        Ok(E::new(
            format!(
                "loft_evacuate(cx, loft_types, {tp_c}, {}, {fld}, {}, {size}, {image}, {n}, {})",
                as_ref(holder)?,
                as_ref(home)?,
                u8::from(foreign),
                tp_c = self.cx.type_number(tp),
            ),
            K::Void,
        ))
    }

    /// `OpMoveRecord` (`Stores::move_record_out`, `@FR-R-MoveLast`) and `OpMoveField`: a record
    /// moved into the field `dst` names.
    fn move_op(
        &mut self,
        name: &str,
        src: &Value,
        dst: &Value,
        tp: &Value,
        ind: usize,
    ) -> Result<E, String> {
        let tp = Self::literal(tp, "type")?;
        let tp = u16::try_from(tp).map_err(|_| "a type number out of range".to_string())?;
        let tp = self.copyable(tp)?;
        let (src, dst) = self.two(name, &[src, dst], ind)?;
        let f = if name == "OpMoveRecord" {
            "loft_move_record_out"
        } else {
            "loft_move_field"
        };
        Ok(E::new(
            format!(
                "{f}(cx, loft_types, {tp_c}, {}, {})",
                as_ref(src)?,
                as_ref(dst)?,
                tp_c = self.cx.type_number(tp),
            ),
            K::Void,
        ))
    }

    /// `OpAppendVector(v, other, tp)` (`Stores::vector_add`, a linked element type's records by
    /// `vector_add_array`) and `OpPrependVector` (`Stores::prepend_vector`), `tp` the element.
    /// A slice value appended to a place reaches here as `OpSliceVector` already
    /// (`@FR-R-SliceInto`, `crate::slice_into`).
    fn append_vector_op(
        &mut self,
        name: &str,
        v: &Value,
        other: &Value,
        tp: &Value,
        ind: usize,
    ) -> Result<E, String> {
        let tp = u16::try_from(Self::literal(tp, "element type")?)
            .map_err(|_| "an element type out of range")?;
        let linked = self.cx.stores.is_linked(tp);
        self.cx.copy_type(tp)?;
        let (v, other) = self.two(name, &[v, other], ind)?;
        let (v, other) = (as_ref(v)?, as_ref(other)?);
        Ok(if name == "OpPrependVector" {
            E::new(
                format!(
                    "loft_vec_prepend(cx, loft_types, {tp_c}, {v}, {other}, {})",
                    i32::from(linked),
                    tp_c = self.cx.type_number(tp),
                ),
                K::Bool,
            )
        } else if linked {
            E::new(
                format!(
                    "loft_vec_add_array(cx, loft_types, {tp_c}, {v}, {other})",
                    tp_c = self.cx.type_number(tp),
                ),
                K::Void,
            )
        } else {
            E::new(
                format!(
                    "loft_vec_add(cx, loft_types, {tp_c}, {v}, {other})",
                    tp_c = self.cx.type_number(tp),
                ),
                K::Void,
            )
        })
    }

    /// References as values: constants, whole references in fields, raw rebinds.
    /// `@FR-H-DropOnce` — `OpDropEnter(r, tp)` / `OpDropLeave(r, tp)`, the bracket of the
    /// outermost release of a droppable `tp`: the runtime's `loft_drop_enter` / `loft_drop_leave`.
    fn drop_bracket(&mut self, name: &str, r: &Value, tp: &Value, ind: usize) -> Result<E, String> {
        let tp = u16::try_from(Self::literal(tp, "type")?).map_err(|_| "a type out of range")?;
        let r = self.expr(r, ind)?;
        let f = if name == "OpDropEnter" {
            "loft_drop_enter"
        } else {
            "loft_drop_leave"
        };
        let tp_c = self.cx.type_number(tp);
        Ok(E::new(format!("{f}(cx, {}, {tp_c})", as_ref(r)?), K::Void))
    }

    fn ref_operator(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        match (name, args) {
            ("OpConstRef", [d]) => {
                let d = u32::try_from(Self::literal(d, "constant")?)
                    .map_err(|_| "a constant out of range")?;
                Ok(E::new(self.cx.const_ref(d)?, K::Ref))
            }
            ("OpGetDbRef" | "OpGetRef", [r, fld]) => {
                let (fld, r) = (Self::literal(fld, "field")?, as_ref(self.expr(r, ind)?)?);
                let h = if name == "OpGetRef" { "ref" } else { "dbref" };
                Ok(E::new(format!("loft_get_{h}(cx, {r}, {fld})"), K::Ref))
            }
            ("OpSetDbRef", [r, fld, x]) => {
                let fld = Self::literal(fld, "field")?;
                let (r, x) = self.two(name, &[r, x], ind)?;
                Ok(self.set_at(
                    "loft_set_dbref_at",
                    &[as_ref(r)?, fld.to_string(), as_ref(x)?],
                ))
            }
            // The closure record releases what it captured, running the captured values'
            // drop hooks (`State::drop_fn_ref`).
            ("OpDropFnRef", [Value::Var(f)]) if self.shapes[*f as usize] == CType::Fn => Ok(
                E::new(format!("loft_drop_closure(cx, {})", self.var(*f)), K::Void),
            ),
            ("OpPutRef", [Value::Var(v), x]) => {
                let x = self.expr(x, ind)?;
                Ok(E::new(
                    format!("{} = {}", self.var(*v), as_ref(x)?),
                    K::Void,
                ))
            }
            // A reference equality: two absent references are equal, an absent one equals no
            // present one, two present ones when they name the same place.
            ("OpEqContent" | "OpNeContent", [_, _, tp]) => {
                let tp =
                    u16::try_from(Self::literal(tp, "type")?).map_err(|_| "a type out of range")?;
                self.cx.eq_type(tp)?;
                let (a, b) = self.two(name, &args[..2], ind)?;
                let neg = if name == "OpNeContent" { "!" } else { "" };
                Ok(E::new(
                    format!(
                        "{neg}loft_eq_content(cx, {}, {}, {})",
                        self.cx.eq_fn(tp),
                        as_ref(a)?,
                        as_ref(b)?
                    ),
                    K::Cond,
                ))
            }
            ("OpPlaceRecord", [host, tp]) => {
                let tp =
                    u16::try_from(Self::literal(tp, "type")?).map_err(|_| "a type out of range")?;
                let size = self.cx.stores.enum_parent_size(tp);
                let (image, n) = self.cx.default_image(tp);
                // `@FR-H-RootExtent`: a record that is not an element of the host store's root
                // vector is noted, so a clear does not reset the store under it.  The host's
                // store is minted as the host value's type, so the Rust store answers here.
                let foreign = self
                    .value_type(host)
                    .and_then(|t| self.cx.root_type(&t, self.cx.data.def(self.d).source()))
                    .and_then(|kt| self.cx.stores.root_vector_element_of(kt))
                    .is_some_and(|elem| elem != tp);
                let host = self.expr(host, ind)?;
                Ok(E::new(
                    format!(
                        "loft_place_record(cx, {}, {tp_c}, {size}, {image}, {n}, {})",
                        as_ref(host)?,
                        u8::from(foreign),
                        tp_c = self.cx.type_number(tp)
                    ),
                    K::Ref,
                ))
            }
            ("OpEvacuate", [holder, fld, home, tp]) => self.evacuate(holder, fld, home, tp, ind),
            ("OpFreeRecordIn", [r, tp]) => {
                let tp =
                    u16::try_from(Self::literal(tp, "type")?).map_err(|_| "a type out of range")?;
                self.cx.copy_type(tp)?;
                let r = self.expr(r, ind)?;
                Ok(E::new(
                    format!(
                        "loft_free_record_in(cx, loft_types, {tp_c}, {})",
                        as_ref(r)?,
                        tp_c = self.cx.type_number(tp),
                    ),
                    K::Void,
                ))
            }
            ("OpDropEnter" | "OpDropLeave", [r, tp]) => self.drop_bracket(name, r, tp, ind),
            ("OpStoreLive", [r]) => {
                let r = self.expr(r, ind)?;
                Ok(E::new(
                    format!("loft_store_live(cx, {})", as_ref(r)?),
                    K::Cond,
                ))
            }
            ("OpDistinctStore", [_, _]) => {
                let (a, b) = self.two(name, args, ind)?;
                Ok(E::new(
                    format!("LOFT_DISTINCT_STORE({}, {})", as_ref(a)?, as_ref(b)?),
                    K::Cond,
                ))
            }
            _ => self.field_operator(name, args, ind),
        }
    }

    /// The enum and float fields of a record.
    fn field_operator(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        match (name, args) {
            ("OpGetEnum", [r, fld]) => {
                let fld = Self::literal(fld, "field")?;
                let r = self.expr(r, ind)?;
                Ok(E::new(
                    format!("loft_get_enum(cx, {}, {fld})", as_ref(r)?),
                    K::Enum,
                ))
            }
            ("OpSetEnum", [r, fld, val]) => {
                let fld = Self::literal(fld, "field")?;
                let (r, val) = self.two(name, &[r, val], ind)?;
                Ok(self.set_at(
                    "loft_set_byte_at",
                    &[as_ref(r)?, fld.to_string(), as_enum(val)?],
                ))
            }
            ("OpGetFloat" | "OpGetSingle", [r, fld]) => {
                let fld = Self::literal(fld, "field")?;
                let r = self.expr(r, ind)?;
                let (f, k) = if name == "OpGetFloat" {
                    ("loft_get_float", K::Float)
                } else {
                    ("loft_get_single", K::Single)
                };
                Ok(E::new(format!("{f}(cx, {}, {fld})", as_ref(r)?), k))
            }
            ("OpSetFloat" | "OpSetSingle", [r, fld, val]) => {
                let fld = Self::literal(fld, "field")?;
                let (r, val) = self.two(name, &[r, val], ind)?;
                let (f, v) = if name == "OpSetFloat" {
                    ("loft_set_float_at", as_float(val)?)
                } else {
                    ("loft_set_single_at", as_single(val)?)
                };
                Ok(self.set_at(f, &[as_ref(r)?, fld.to_string(), v]))
            }
            ("OpPushBoolean", [v, val]) => {
                let (v, val) = self.two(name, &[v, val], ind)?;
                Ok(E::new(
                    format!("loft_vec_push_byte(cx, {}, {})", as_ref(v)?, as_bool(val)?),
                    K::Void,
                ))
            }
            ("OpPushFloat" | "OpPushSingle", [v, val]) => {
                let (v, val) = self.two(name, &[v, val], ind)?;
                let (f, x) = if name == "OpPushFloat" {
                    ("loft_vec_push_float", as_float(val)?)
                } else {
                    ("loft_vec_push_single", as_single(val)?)
                };
                Ok(E::new(format!("{f}(cx, {}, {x})", as_ref(v)?), K::Void))
            }
            _ => self.text_field_operator(name, args, ind),
        }
    }

    /// The text fields of a record: read, replaced and appended to.
    fn text_field_operator(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        match (name, args) {
            ("OpGetText", [r, fld]) => {
                let fld = Self::literal(fld, "field")?;
                let view = std::mem::take(&mut self.field_view);
                let r = self.expr(r, ind)?;
                if view {
                    // The record is named before the read: a call computing it runs here, in
                    // program order, and the view itself reads nothing but the store.
                    let code = as_ref(r)?;
                    let at = if code.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                        code
                    } else {
                        let t = self.temp(CType::Ref);
                        self.line(ind, &format!("{t} = {code};"));
                        t
                    };
                    return Ok(E::new(format!("loft_get_text(cx, {at}, {fld})"), K::View));
                }
                let t = self.temp(CType::Text);
                self.line(ind, &format!("loft_text_free(cx, &{t});"));
                self.line(
                    ind,
                    &format!(
                        "{t} = loft_text_own(cx, loft_get_text(cx, {}, {fld}));",
                        as_ref(r)?
                    ),
                );
                Ok(self.held(t, CType::Text))
            }
            ("OpSetText" | "OpSetTextReplace", [r, fld, val]) => {
                let fld = Self::literal(fld, "field")?;
                let (r, val) = self.two(name, &[r, val], ind)?;
                let f = if name == "OpSetText" {
                    "loft_set_text_at"
                } else {
                    "loft_refill_text_at"
                };
                Ok(self.set_at(f, &[as_ref(r)?, fld.to_string(), as_view(val)?]))
            }
            ("OpSetTextAppend", [r, fld, val, release]) => {
                let fld = Self::literal(fld, "field")?;
                let release = matches!(release.unspan(), Value::Boolean(true));
                let (r, val) = self.two(name, &[r, val], ind)?;
                Ok(self.set_at(
                    "loft_append_text_at",
                    &[
                        as_ref(r)?,
                        fld.to_string(),
                        as_view(val)?,
                        release.to_string(),
                    ],
                ))
            }
            _ => self.narrow_operator(name, args, ind),
        }
    }

    /// The narrow integer fields: bytes, shorts and 4-byte integers, each in its encoding.
    fn narrow_operator(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        match (name, args) {
            (
                "OpGetByte" | "OpGetByteNullable" | "OpGetShort" | "OpGetShortRaw"
                | "OpGetShortFull",
                [r, fld, min],
            ) => {
                let fld = Self::literal(fld, "field")?;
                let min = Self::literal(min, "minimum")?;
                let f = match name {
                    "OpGetByte" => "loft_get_byte",
                    "OpGetByteNullable" => "loft_get_byte_nullable",
                    "OpGetShort" => "loft_get_short",
                    _ => "loft_get_short_raw",
                };
                let r = self.expr(r, ind)?;
                Ok(E::new(
                    format!("{f}(cx, {}, {fld}, {})", as_ref(r)?, c_long(min)),
                    K::Int,
                ))
            }
            (
                "OpSetByte" | "OpSetByteNullable" | "OpSetShort" | "OpSetShortRaw",
                [r, fld, min, val],
            ) => {
                let fld = Self::literal(fld, "field")?;
                let min = Self::literal(min, "minimum")?;
                let f = match name {
                    "OpSetByte" => "loft_set_byte_v_at",
                    "OpSetByteNullable" => "loft_set_byte_nullable_at",
                    "OpSetShort" => "loft_set_short_at",
                    _ => "loft_set_short_raw_at",
                };
                let (r, val) = self.two(name, &[r, val], ind)?;
                Ok(self.set_at(f, &[as_ref(r)?, fld.to_string(), c_long(min), as_int(val)?]))
            }
            ("OpGetInt4" | "OpGetInt4Raw" | "OpGetInt4Full", [r, fld]) => {
                let fld = Self::literal(fld, "field")?;
                let r = self.expr(r, ind)?;
                let (f, k) = match name {
                    "OpGetInt4" if super::width32_c() => ("loft_get_int4_32", K::Int32),
                    "OpGetInt4" => ("loft_get_int4", K::Int),
                    "OpGetInt4Raw" => ("loft_get_int4_raw", K::Int),
                    _ => ("loft_get_int4_full", K::Int),
                };
                Ok(E::new(format!("{f}(cx, {}, {fld})", as_ref(r)?), k))
            }
            ("OpSetInt4Raw", [r, fld, val]) => {
                let fld = Self::literal(fld, "field")?;
                let (r, val) = self.two(name, &[r, val], ind)?;
                Ok(self.set_at(
                    "loft_set_int4_raw_at",
                    &[as_ref(r)?, fld.to_string(), as_int(val)?],
                ))
            }
            ("OpPushInt4", [v, val]) => {
                let (v, val) = self.two(name, &[v, val], ind)?;
                // @PLN217 — a 4-byte element takes a value held in 32 bits as it stands.
                let (f, val) = if val.kind == K::Int32 {
                    ("loft_vec_push_int4_32", val.code)
                } else {
                    ("loft_vec_push_int4", as_int(val)?)
                };
                Ok(E::new(format!("{f}(cx, {}, {val})", as_ref(v)?), K::Void))
            }
            ("OpSizeVector", [v, stride]) => {
                let stride = Self::literal(stride, "stride")?;
                let v = self.expr(v, ind)?;
                // @PLN217 — the length is the build's integer; the size in bytes is taken in 64
                // bits, which a 32-bit length times its stride needs.
                let wide = if crate::keys::width32_all() {
                    "(int64_t) "
                } else {
                    ""
                };
                Ok(E::new(
                    format!("({wide}loft_vec_len(cx, {}) * {stride})", as_ref(v)?),
                    K::Int,
                ))
            }
            ("OpFnRefClosure", [Value::Var(f)]) if self.shapes[*f as usize] == CType::Fn => {
                Ok(E::new(format!("{}.clos", self.var(*f)), K::Ref))
            }
            ("OpInitRefSentinel", [Value::Var(v)]) if self.shapes[*v as usize] == CType::Ref => Ok(
                E::new(format!("{} = loft_ref_null(cx)", self.var(*v)), K::Void),
            ),
            _ => self.vector_operator(name, args, ind),
        }
    }

    /// The collection `OpNewRecord`/`OpFinishRecord` add to and its element type: the parent
    /// itself when `fld` is `u16::MAX`, else the parent's field.  A vector, any record
    /// collection `Cx::keyed` names, or a member of a linked group (`@FR-Col-Group`), whose
    /// record enters every member; any other collection is refused.
    pub(super) fn record_collection(
        &mut self,
        data: &Value,
        ptp: &Value,
        fld: &Value,
        ind: usize,
    ) -> Result<(String, u16, Coll), String> {
        use crate::database::Parts;
        let stores = self.cx.stores;
        let ptp = u16::try_from(Self::literal(ptp, "type")?)
            .map_err(|_| "a type out of range".to_string())?;
        let fld = u16::try_from(Self::literal(fld, "field")?)
            .map_err(|_| "a field out of range".to_string())?;
        let data = self.expr(data, ind)?;
        let data = as_ref(data)?;
        if fld == u16::MAX {
            if let Parts::Vector(c) = stores.types[ptp as usize].parts {
                return Ok((data, c, Coll::Vector));
            }
            let Some((_, c)) = self.cx.keyed(ptp) else {
                return Err("a new record in a collection other than a vector".into());
            };
            return Ok((data, c, Coll::Keyed(ptp)));
        }
        let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
            &stores.types[ptp as usize].parts
        else {
            return Err("a new record in a field of a non-struct".into());
        };
        let vtp = stores.field_type(ptp, fld);
        let pos = stores.field_position(ptp, fld);
        let others: Vec<u16> = fields
            .get(fld as usize)
            .map(|f| {
                f.other_indexes()
                    .iter()
                    .copied()
                    .filter(|m| *m != u16::MAX)
                    .collect()
            })
            .unwrap_or_default();
        if !others.is_empty() {
            // The parent is named twice — the primary's place and every sibling's — so it is
            // read once.
            let parent = self.temp(CType::Ref);
            self.line(ind, &format!("{parent} = {data};"));
            let mut members = vec![(pos, vtp)];
            for m in others {
                members.push((stores.field_position(ptp, m), stores.field_type(ptp, m)));
            }
            let Some((_, c)) = self.cx.keyed(vtp) else {
                return Err(
                    "a new record in a linked group member that is not a collection".into(),
                );
            };
            return Ok((
                format!("loft_field(cx, {parent}, {pos})"),
                c,
                Coll::Group(parent, members),
            ));
        }
        let place = format!("loft_field(cx, {data}, {pos})");
        if let Some(Parts::Vector(c)) = stores.types.get(vtp as usize).map(|t| &t.parts) {
            return Ok((place, *c, Coll::Vector));
        }
        let Some((_, c)) = self.cx.keyed(vtp) else {
            return Err("a new record in a field that is not a vector".into());
        };
        Ok((place, c, Coll::Keyed(vtp)))
    }

    /// The operators over vectors.
    fn vector_operator(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        match (name, args) {
            ("OpNewRecord" | "OpNewRecordNP", [data, ptp, fld]) => {
                let (v, elem, coll) = self.record_collection(data, ptp, fld, ind)?;
                match coll {
                    Coll::Keyed(tp) => return self.keyed_new(&v, tp, ind),
                    Coll::Group(_, members) => return self.keyed_new(&v, members[0].1, ind),
                    Coll::Vector => {}
                }
                let size = self.cx.stores.size(elem);
                let t = self.temp(CType::Ref);
                self.line(ind, &format!("{t} = loft_vec_append(cx, {v}, {size});"));
                // `@FR-R-FieldAppend`: the plain vector's own append, its field resolved here;
                // a field number of `u16::MAX` is the bare clause (`v += [x]`).
                let bare =
                    matches!(fld.unspan(), Value::Int(f) if u16::try_from(*f) == Ok(u16::MAX));
                crate::rewrite_census::fired(
                    if bare {
                        "R-FieldAppend/bare"
                    } else {
                        "R-FieldAppend"
                    },
                    1,
                );
                let ptp = u16::try_from(Self::literal(ptp, "type")?)
                    .map_err(|_| "a type number out of range")?;
                if !(name == "OpNewRecordNP" || self.mint_complete(ptp)) {
                    let (image, n) = self.cx.default_image(elem);
                    self.line(ind, &format!("loft_fill(cx, {t}, {image}, {n});"));
                }
                Ok(E::new(t, K::Ref))
            }
            ("OpFinishRecord", [data, rec, ptp, fld]) => {
                self.finish_record(data, rec, ptp, fld, ind)
            }
            ("OpClearVector", [v]) if self.in_delivery > 0 && self.adopted_buffer(v) => {
                Ok(E::new("((void) 0)", K::Void))
            }
            // `@FR-R-AppendTwin` — in a twin a clear of the buffer, or of a view of it, would
            // empty the caller's elements: eligibility admitted it only before the body's first
            // write, where it clears nothing the twin's own result needs.
            ("OpClearVector", [Value::Var(x)]) if self.ap_views.contains(x) => {
                Ok(E::new("((void) 0)", K::Void))
            }
            ("OpClearVector", [v]) if self.clear_releases_nothing(v) => {
                let v = self.expr(v, ind)?;
                crate::rewrite_census::fired("H-ClearRelease/plain", 1);
                Ok(E::new(
                    format!("loft_vec_clear(cx, {})", as_ref(v)?),
                    K::Void,
                ))
            }
            ("OpClearVector", [v]) => {
                self.cx.name_types();
                let v = self.expr(v, ind)?;
                Ok(E::new(
                    format!(
                        "loft_vec_clear_release(cx, loft_types, loft_ntypes, {})",
                        as_ref(v)?
                    ),
                    K::Void,
                ))
            }
            ("OpLengthVector", [v]) => {
                let v = self.expr(v, ind)?;
                Ok(E::new(format!("loft_vec_len(cx, {})", as_ref(v)?), wint()))
            }
            ("OpPreAllocVector", [v, count, size]) => {
                let count = Self::literal(count, "count")?;
                let size = Self::literal(size, "element size")?;
                let v = self.expr(v, ind)?;
                Ok(E::new(
                    format!("loft_vec_prealloc(cx, {}, {count}, {size})", as_ref(v)?),
                    K::Void,
                ))
            }
            ("OpPushEnum", [v, val]) => {
                let (v, val) = self.two(name, &[v, val], ind)?;
                Ok(E::new(
                    format!("loft_vec_push_byte(cx, {}, {})", as_ref(v)?, as_enum(val)?),
                    K::Void,
                ))
            }
            ("OpPushInt", [v, val]) => {
                let (v, val) = self.two(name, &[v, val], ind)?;
                Ok(E::new(
                    format!("loft_vec_push_int(cx, {}, {})", as_ref(v)?, as_int(val)?),
                    K::Void,
                ))
            }
            ("OpGetVector" | "OpGetVectorNullable", [v, size, idx]) => {
                self.vec_get(name, v, size, idx, ind)
            }
            _ => self.collection_operator(name, args, ind),
        }
    }

    /// `OpFinishRecord(data, rec, ptp, fld)`: `rec` filed into its collection — a keyed one
    /// through the place's table handle where `(R-TableHandle)` admitted it, a group into each
    /// member, a plain vector closed.
    fn finish_record(
        &mut self,
        data: &Value,
        rec: &Value,
        ptp: &Value,
        fld: &Value,
        ind: usize,
    ) -> Result<E, String> {
        let (v, _, coll) = self.record_collection(data, ptp, fld, ind)?;
        match coll {
            Coll::Keyed(tp) => {
                let rec = self.expr(rec, ind)?;
                let rec = as_ref(rec)?;
                let hh = match (Self::literal(ptp, "type"), Self::literal(fld, "field")) {
                    (Ok(p), Ok(f)) => u16::try_from(p)
                        .ok()
                        .zip(u16::try_from(f).ok())
                        .and_then(|(p, f)| table_handle::finish_place(self.cx, data, p, f))
                        .and_then(|path| self.table_handle_at(path)),
                    _ => None,
                };
                return self.keyed_finish(&v, &rec, tp, hh.as_deref());
            }
            Coll::Group(parent, members) => {
                let rec = self.expr(rec, ind)?;
                let rec = as_ref(rec)?;
                return self.group_finish(&parent, &rec, &members);
            }
            Coll::Vector => {}
        }
        Ok(E::new(format!("loft_vec_finish(cx, {v})"), K::Void))
    }

    /// `v[i]`: the element's reference, an unguarded read (`OpGetVector`) reporting an index
    /// that names no element (`@FR-E-Report`).
    fn vec_get(
        &mut self,
        name: &str,
        v: &Value,
        size: &Value,
        idx: &Value,
        ind: usize,
    ) -> Result<E, String> {
        let size = Self::literal(size, "element size")?;
        let (v, idx) = self.two(name, &[v, idx], ind)?;
        let (at, t) = self.fault_at(name == "OpGetVector");
        // @PLN217 — an index held in 32 bits is wrapped and tested in 32 bits.
        let (f, idx) = if idx.kind == K::Int32 {
            ("loft_vec_get32", idx.code)
        } else {
            ("loft_vec_get", as_int(idx)?)
        };
        let c = format!("{f}{at}(cx, {}, {size}, {idx}{t})", as_ref(v)?);
        Ok(E::new(c, K::Ref))
    }

    /// The character operators: a code point, 0 the null character.
    fn char_operator(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        match (name, args) {
            ("OpConvCharacterFromInt", [v]) => {
                let v = self.expr(v, ind)?;
                Ok(E::new(
                    format!("loft_char_of_at(cx, {}, {})", as_int(v)?, self.site()),
                    K::Char,
                ))
            }
            ("OpConvIntFromCharacter", [c]) => {
                let c = self.expr(c, ind)?;
                Ok(E::new(
                    format!("loft_char_int(cx, {})", as_char(c)?),
                    K::Int,
                ))
            }
            ("OpConvBoolFromCharacter", [c]) => {
                let c = self.expr(c, ind)?;
                Ok(E::new(format!("({} != 0)", as_char(c)?), K::Cond))
            }
            ("OpLengthCharacter", [c]) => {
                let c = self.expr(c, ind)?;
                Ok(E::new(
                    format!("loft_char_len(cx, {})", as_char(c)?),
                    K::Int,
                ))
            }
            ("OpTextCharacter" | "OpTextCharacterNullable", [_, _]) => {
                let (t, i) = self.two(name, args, ind)?;
                // `@FR-E-Report` — the unguarded index reports a byte it does not name.
                let (at, site) = if name == "OpTextCharacter" {
                    ("_at", format!(", {}", self.site()))
                } else {
                    ("", String::new())
                };
                Ok(E::new(
                    format!(
                        "loft_text_char{at}(cx, {}, {}{site})",
                        as_view(t)?,
                        as_int(i)?
                    ),
                    K::Char,
                ))
            }
            ("OpAppendCharacter" | "OpAppendStackCharacter", [dest, c]) => {
                // `@FR-R-PushFill`'s text clause: a push into a text a loop holds a window for.
                if let Value::Var(x) = dest.unspan()
                    && let Some((_, place, w)) =
                        self.text_windows.iter().find(|(v, _, _)| v == x).cloned()
                {
                    let c = self.expr(c, ind)?;
                    return Ok(E::new(
                        format!("loft_tw_push(cx, &{w}, &{place}, {})", as_char(c)?),
                        K::Void,
                    ));
                }
                let dest = self.text_dest(dest)?;
                let c = self.expr(c, ind)?;
                Ok(E::new(
                    format!("loft_push_code(cx, &{dest}, {})", as_char(c)?),
                    K::Void,
                ))
            }
            ("OpGetCharacter", [r, fld]) => {
                let fld = Self::literal(fld, "field")?;
                let r = self.expr(r, ind)?;
                Ok(E::new(
                    format!("loft_get_char(cx, {}, {fld})", as_ref(r)?),
                    K::Char,
                ))
            }
            ("OpSetCharacter", [r, fld, c]) => {
                let fld = Self::literal(fld, "field")?;
                let (r, c) = self.two(name, &[r, c], ind)?;
                Ok(self.set_at(
                    "loft_set_char_at",
                    &[as_ref(r)?, fld.to_string(), as_char(c)?],
                ))
            }
            ("OpPushCharacter", [v, c]) => {
                let (v, c) = self.two(name, &[v, c], ind)?;
                Ok(E::new(
                    format!("loft_vec_push_char(cx, {}, {})", as_ref(v)?, as_char(c)?),
                    K::Void,
                ))
            }
            _ => self.misc_operator(name, args, ind),
        }
    }

    /// `r += src[lo..hi]` of scalar elements: `OpSliceVector` through `loft_vec_slice`, and
    /// `OpSliceView` through `loft_vec_slice_view`, which views a foreign source instead.
    fn vec_slice(&mut self, args: &[Value], ind: usize, func: &str) -> Result<E, String> {
        let [v, src, lo, hi, tp] = args else {
            return Err("a slice with an unexpected operand list".into());
        };
        let tp = u16::try_from(Self::literal(tp, "element type")?)
            .map_err(|_| "an element type out of range")?;
        // The parser emits these for the elements `crate::data::is_scalar` names — a plain
        // enum among them, one byte with no record (`@FR-Slice-Value`); anything else is
        // refused.
        let parts = self.cx.stores.types.get(tp as usize).map(|t| &t.parts);
        let scalar = (tp <= 6 && tp != 5)
            || matches!(
                parts,
                Some(
                    crate::database::Parts::Byte(..)
                        | crate::database::Parts::Short(..)
                        | crate::database::Parts::ShortRaw(..)
                        | crate::database::Parts::Int(..)
                        | crate::database::Parts::IntRaw(..)
                )
            )
            || (matches!(parts, Some(crate::database::Parts::Enum(_)))
                && !self.cx.stores.is_struct_enum(tp));
        if !scalar {
            return Err("a slice of elements that are not scalars".into());
        }
        let size = self.cx.stores.size(tp);
        let es = self.args(&[v, src, lo, hi], ind)?;
        let [v, src, lo, hi] =
            <[E; 4]>::try_from(es).map_err(|_| "a slice without four operands".to_string())?;
        Ok(E::new(
            format!(
                "{func}(cx, {}, {}, {}, {}, {size})",
                as_ref(v)?,
                as_ref(src)?,
                as_int(lo)?,
                as_int(hi)?
            ),
            K::Void,
        ))
    }

    /// `OpRemoveVector` of a linked element type: the slot unlinked, the record released.
    fn remove_linked(&mut self, tp: u16, v: &Value, idx: &Value, ind: usize) -> Result<E, String> {
        self.cx.name_types();
        self.cx.describe_type(tp);
        let (v, idx) = self.two("OpRemoveVector", &[v, idx], ind)?;
        Ok(E::new(
            format!(
                "loft_vec_remove_linked(cx, loft_types, {tp_c}, {}, {})",
                as_ref(v)?,
                as_int(idx)?,
                tp_c = self.cx.type_number(tp),
            ),
            K::Cond,
        ))
    }

    /// The whole-vector operators: append, replace, remove, repeat — each with the deep
    /// copies its store method makes.
    /// OpAdoptVector (`Stores::vector_adopt`): a local takes a native call's vector answer.
    fn adopt_vector(
        &mut self,
        v: &Value,
        other: &Value,
        tp: &Value,
        ind: usize,
    ) -> Result<E, String> {
        let name = "OpAdoptVector";
        let tp = u16::try_from(Self::literal(tp, "element type")?)
            .map_err(|_| "an element type out of range")?;
        if self.cx.stores.is_linked(tp) {
            return Err("an adopted vector of linked records".into());
        }
        self.cx.copy_type(tp)?;
        let (v, other) = self.two(name, &[v, other], ind)?;
        Ok(E::new(
            format!(
                "loft_vec_adopt(cx, loft_types, {tp_c}, {}, {})",
                as_ref(v)?,
                as_ref(other)?,
                tp_c = self.cx.type_number(tp),
            ),
            K::Void,
        ))
    }

    fn collection_operator(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        match (name, args) {
            ("OpAdoptVector", [v, other, tp]) => self.adopt_vector(v, other, tp, ind),
            ("OpAppendVector", [v, ..]) if self.in_delivery > 0 && self.adopted_buffer(v) => {
                Ok(E::new("((void) 0)", K::Void))
            }
            ("OpPrependVector" | "OpAppendVector", [v, other, tp]) => {
                self.append_vector_op(name, v, other, tp, ind)
            }
            ("OpReplaceVector", [v, other, tp]) => {
                let tp = u16::try_from(Self::literal(tp, "element type")?)
                    .map_err(|_| "an element type out of range")?;
                let f = if self.cx.stores.is_linked(tp) {
                    "loft_vec_replace_array"
                } else {
                    "loft_vec_replace"
                };
                self.cx.copy_type(tp)?;
                let (v, other) = self.two(name, &[v, other], ind)?;
                // The plain vector's clear releases through the type table (`loft_ntypes`).
                let nt = if f == "loft_vec_replace" {
                    "loft_ntypes, "
                } else {
                    ""
                };
                Ok(E::new(
                    format!(
                        "{f}(cx, loft_types, {nt}{tp_c}, {}, {})",
                        as_ref(v)?,
                        as_ref(other)?,
                        tp_c = self.cx.type_number(tp),
                    ),
                    K::Void,
                ))
            }
            ("OpSliceVector", [_, _, _, _, _]) => self.vec_slice(args, ind, "loft_vec_slice"),
            ("OpSliceView", [_, _, _, _, _]) => self.vec_slice(args, ind, "loft_vec_slice_view"),
            ("OpRemoveVector", [v, tp, idx]) => {
                let tp = u16::try_from(Self::literal(tp, "element type")?)
                    .map_err(|_| "an element type out of range")?;
                if self.cx.stores.is_linked(tp) {
                    return self.remove_linked(tp, v, idx, ind);
                }
                let size = self.cx.stores.size(tp);
                let (v, idx) = self.two(name, &[v, idx], ind)?;
                // An element owning heap releases it first, as `remove_vector_at` does.
                if self.cx.stores.type_owns_heap(tp) {
                    self.cx.name_types();
                    self.cx.describe_type(tp);
                    return Ok(E::new(
                        format!(
                            "loft_vec_remove_at(cx, loft_types, {tp_c}, {}, {})",
                            as_ref(v)?,
                            as_int(idx)?,
                            tp_c = self.cx.type_number(tp),
                        ),
                        K::Cond,
                    ));
                }
                Ok(E::new(
                    format!(
                        "loft_vec_remove(cx, {}, {size}, {})",
                        as_ref(v)?,
                        as_int(idx)?
                    ),
                    K::Cond,
                ))
            }
            ("OpAppendCopy", [v, count, tp]) => {
                let tp = u16::try_from(Self::literal(tp, "vector type")?)
                    .map_err(|_| "a vector type out of range")?;
                let ctp = self.cx.stores.content(tp);
                self.cx.copy_type(ctp)?;
                let (v, count) = self.two(name, &[v, count], ind)?;
                Ok(E::new(
                    format!(
                        "loft_vec_append_copy(cx, loft_types, {ctp_c}, {}, {})",
                        as_ref(v)?,
                        as_int(count)?,
                        ctp_c = self.cx.type_number(ctp),
                    ),
                    K::Void,
                ))
            }
            _ => self.vector_move_operator(name, args, ind),
        }
    }

    /// A local vector given up to a field, and a vector cut to a range.
    fn vector_move_operator(
        &mut self,
        name: &str,
        args: &[Value],
        ind: usize,
    ) -> Result<E, String> {
        match (name, args) {
            ("OpMoveVector", [dst, src, tp]) => {
                let tp = u16::try_from(Self::literal(tp, "element type")?)
                    .map_err(|_| "an element type out of range")?;
                let f = if self.cx.stores.is_linked(tp) {
                    "loft_move_vector_array"
                } else {
                    "loft_move_vector"
                };
                self.cx.copy_type(tp)?;
                let (dst, src) = self.two(name, &[dst, src], ind)?;
                Ok(E::new(
                    format!(
                        "{f}(cx, loft_types, {tp_c}, {}, {})",
                        as_ref(dst)?,
                        as_ref(src)?,
                        tp_c = self.cx.type_number(tp),
                    ),
                    K::Void,
                ))
            }
            ("OpKeepVectorRange", [v, tp, lo, hi]) => {
                let tp = u16::try_from(Self::literal(tp, "element type")?)
                    .map_err(|_| "an element type out of range")?;
                // A linked element's slot is its record number, its record removed when dropped.
                let size = if self.cx.stores.is_linked(tp) {
                    0
                } else {
                    self.cx.stores.size(tp)
                };
                // What a dropped element owns is released through its type's descriptor.
                self.cx.copy_type(tp)?;
                // `@FR-R-Refresh`'s keep-range clause: a push header on the path takes the
                // clamped length (and the record the copy form may give it) at the op's own site.
                let held = crate::opt::writes::vector_path(self.cx.data, v)
                    .and_then(|p| self.push_head(&p));
                let es = self.args(&[v, lo, hi], ind)?;
                let [v, lo, hi] = <[E; 3]>::try_from(es)
                    .map_err(|_| "a range without three operands".to_string())?;
                let keep = format!(
                    "loft_keep_vector_range(cx, loft_types, {tp_c}, {}, {size}, {}, {})",
                    as_ref(v)?,
                    as_int(lo)?,
                    as_int(hi)?,
                    tp_c = self.cx.type_number(tp),
                );
                Ok(E::new(
                    match held {
                        Some((h, hs)) => {
                            format!("((void) ({keep}, {h} = loft_ph_of(cx, {h}.v, {hs})))")
                        }
                        None => keep,
                    },
                    K::Void,
                ))
            }
            _ => self.slot_operator(name, args, ind),
        }
    }

    /// Booleans and bytes in records and vectors, absent vectors, store identity, text
    /// clears and the text null.
    /// `OpClear(r, tp)` (`Stores::remove_claims`): the value's claims released, or with
    /// `@FR-R-Reuse`'s reset flag its pooled store reset where `reset_pool_root` allows.
    fn clear_op(&mut self, r: &Value, tp: &Value, ind: usize) -> Result<E, String> {
        let raw = u16::try_from(Self::literal(tp, "type")?).map_err(|_| "a type out of range")?;
        let tp = raw & crate::keys::POOL_TP_MASK;
        self.cx.copy_type(tp)?;
        let r = self.expr(r, ind)?;
        let r = as_ref(r)?;
        let walk = format!(
            "loft_remove_claims(cx, loft_types, {tp_c}, {r})",
            tp_c = self.cx.type_number(tp),
        );
        if raw & crate::keys::POOL_RESET == 0 {
            return Ok(E::new(walk, K::Void));
        }
        let size = self.cx.stores.enum_parent_size(tp);
        let (image, n) = self.cx.default_image(tp);
        Ok(E::new(
            format!(
                "if (!loft_reset_pool_root(cx, {r}, {tp_c}, {size}, {image}, {n})) {walk}",
                tp_c = self.cx.type_number(tp)
            ),
            K::Void,
        ))
    }

    #[expect(clippy::too_many_lines, reason = "one arm per slot operator")]
    fn slot_operator(&mut self, name: &str, args: &[Value], ind: usize) -> Result<E, String> {
        match (name, args) {
            ("OpGetBoolean", [r, fld]) => {
                let fld = Self::literal(fld, "field")?;
                let r = self.expr(r, ind)?;
                Ok(E::new(
                    format!("loft_get_bool(cx, {}, {fld})", as_ref(r)?),
                    K::Bool,
                ))
            }
            ("OpSetBoolean", [r, fld, val]) => {
                let fld = Self::literal(fld, "field")?;
                let (r, val) = self.two(name, &[r, val], ind)?;
                Ok(self.set_at(
                    "loft_set_byte_at",
                    &[as_ref(r)?, fld.to_string(), as_bool(val)?],
                ))
            }
            ("OpPushByte", [v, min, val]) => {
                let min = Self::literal(min, "byte minimum")?;
                let (v, val) = self.two(name, &[v, val], ind)?;
                Ok(E::new(
                    format!(
                        "loft_vec_push_byte(cx, {}, loft_byte_raw(cx, {min}, {}))",
                        as_ref(v)?,
                        as_int(val)?
                    ),
                    K::Void,
                ))
            }
            ("OpVectorIsNull", [v]) => {
                let v = self.expr(v, ind)?;
                Ok(E::new(
                    format!("loft_vec_absent(cx, {})", as_ref(v)?),
                    K::Cond,
                ))
            }
            ("OpLengthSorted", [v]) => {
                let v = self.expr(v, ind)?;
                Ok(E::new(format!("loft_vec_len(cx, {})", as_ref(v)?), wint()))
            }
            ("OpEqRef" | "OpNeRef", [_, _]) => {
                let (a, b) = self.two(name, args, ind)?;
                let neg = if name == "OpNeRef" { "!" } else { "" };
                Ok(E::new(
                    format!("{neg}loft_ref_eq(cx, {}, {})", as_ref(a)?, as_ref(b)?),
                    K::Cond,
                ))
            }
            ("OpClear", [r, tp]) => self.clear_op(r, tp, ind),
            ("OpClearText", [dest]) => {
                let dest = self.text_dest(dest)?;
                Ok(E::new(format!("loft_text_clear(cx, &{dest})"), K::Void))
            }
            ("OpConvTextFromNull", []) => Ok(E::new("loft_null_text(cx)", K::View)),
            ("OpConvBoolFromNull", []) => Ok(E::new("LOFT_BOOL_NULL", K::Bool)),
            ("OpCastIntFromText" | "OpCastLongFromText", [t]) => {
                let t = self.expr(t, ind)?;
                Ok(E::new(
                    format!("loft_int_of_text_at(cx, {}, {})", as_view(t)?, self.site()),
                    K::Int,
                ))
            }
            ("OpGetTextSub", [_, _, _]) => {
                let es = self.args(args, ind)?;
                let [t, from, till] = <[E; 3]>::try_from(es)
                    .map_err(|_| "OpGetTextSub without three operands".to_string())?;
                Ok(E::new(
                    format!(
                        "loft_text_sub(cx, {}, {}, {})",
                        as_view(t)?,
                        as_int(from)?,
                        as_int(till)?
                    ),
                    K::View,
                ))
            }
            ("OpTextSliceStart" | "OpTextSliceEnd", [_, _, _]) => {
                let es = self.args(args, ind)?;
                let [t, from, till] =
                    <[E; 3]>::try_from(es).map_err(|_| format!("{name} without three operands"))?;
                let fn_name = if name == "OpTextSliceStart" {
                    "loft_text_slice_start"
                } else {
                    "loft_text_slice_end"
                };
                Ok(E::new(
                    format!(
                        "{fn_name}(cx, {}, (loft_int) ({}), (loft_int) ({}))",
                        as_view(t)?,
                        as_int(from)?,
                        as_int(till)?
                    ),
                    K::Int,
                ))
            }
            ("OpConvCharacterFromNull", []) => Ok(E::new("((uint32_t) 0)", K::Char)),
            _ if name.contains("Character") => self.char_operator(name, args, ind),
            ("OpCastTextFromBool", [b]) => {
                let b = self.expr(b, ind)?;
                Ok(E::new(
                    format!("loft_bool_text(cx, {})", as_bool(b)?),
                    K::View,
                ))
            }
            ("OpConvBoolFromText", [t]) => {
                let t = self.expr(t, ind)?;
                Ok(E::new(
                    format!("(!loft_str_is_null(cx, {}))", as_view(t)?),
                    K::Cond,
                ))
            }
            // The chain ends in `misc_operator`, which holds the last operators and the refusal.
            _ => self.misc_operator(name, args, ind),
        }
    }
}

/// `a op b` for two integers or booleans.  A variable compared with itself has a fixed answer
/// (a null equals itself, as in loft), and C compilers reject the tautology under `-Werror`.
fn compare(a: &str, op: &str, b: &str) -> E {
    if a == b && a.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        let same = matches!(op, "==" | "<=" | ">=");
        return E::new(if same { "1" } else { "0" }, K::Cond);
    }
    E::new(format!("({a} {op} {b})"), K::Cond)
}

/// `n` as a C `int64_t` constant: the null as `LOFT_NULL`, since `INT64_C` cannot spell it.
pub(crate) fn c_long(n: i64) -> String {
    if n == i64::MIN {
        "LOFT_NULL".into()
    } else {
        format!("INT64_C({n})")
    }
}

fn as_int(e: E) -> Result<String, String> {
    match e.kind {
        K::Int => Ok(e.code),
        // @PLN204 — a 32-bit integer read as a 64-bit one: its null stays null.
        K::Int32 => Ok(format!("loft_w64(cx, {})", e.code)),
        // The slot the bytecode writes is the integer's: a character's code point, a
        // boolean's byte, a function value's definition number (`FnRefDnr`).
        K::Char | K::Bool => Ok(format!("((int64_t) ({}))", e.code)),
        K::Fn => Ok(format!("(({}).d)", e.code)),
        k => Err(format!("an integer expected, a {k:?} found")),
    }
}

fn as_cond(e: E) -> Result<String, String> {
    match e.kind {
        K::Cond => Ok(e.code),
        K::Bool => Ok(format!("({} == 1)", e.code)),
        k => Err(format!("a condition expected, a {k:?} found")),
    }
}

fn as_bool(e: E) -> Result<String, String> {
    match e.kind {
        K::Bool => Ok(e.code),
        K::Cond => Ok(format!("(uint8_t) ({})", bare(&e.code))),
        k => Err(format!("a boolean expected, a {k:?} found")),
    }
}

fn as_ref(e: E) -> Result<String, String> {
    match e.kind {
        K::Ref => Ok(e.code),
        k => Err(format!("a reference expected, a {k:?} found")),
    }
}

fn as_tuple(cx: &Cx, e: E, id: u32) -> Result<String, String> {
    match e.kind {
        K::Tup(i) if i == id => Ok(e.code),
        K::Tup(i) if let Some(cast) = cx.tuple_cast(i, id) => Ok(format!("{cast}(cx, {})", e.code)),
        k => Err(format!("a tuple expected, a {k:?} found")),
    }
}

fn as_enum(e: E) -> Result<String, String> {
    match e.kind {
        K::Enum => Ok(e.code),
        k => Err(format!("an enum value expected, a {k:?} found")),
    }
}

fn as_float(e: E) -> Result<String, String> {
    match e.kind {
        K::Float => Ok(e.code),
        k => Err(format!("a float expected, a {k:?} found")),
    }
}

fn as_single(e: E) -> Result<String, String> {
    match e.kind {
        K::Single => Ok(e.code),
        k => Err(format!("a single expected, a {k:?} found")),
    }
}

fn as_char(e: E) -> Result<String, String> {
    match e.kind {
        K::Char => Ok(e.code),
        // An integer written as a character: its low 32 bits, as the store keeps them (an
        // integer null is the character null, 0).
        K::Int => Ok(format!("((uint32_t) ({}))", e.code)),
        // `INT32_MIN`, the 32-bit null, is the character null too: 0.
        K::Int32 => Ok(format!("((uint32_t) loft_w64(cx, {}))", e.code)),
        k => Err(format!("a character expected, a {k:?} found")),
    }
}

fn as_fn(e: E) -> Result<String, String> {
    match e.kind {
        K::Fn => Ok(e.code),
        k => Err(format!("a function value expected, a {k:?} found")),
    }
}

/// Is `v` the null text — `OpConvTextFromNull()`, what `return null` is in a text function?
pub(crate) fn is_null_text(data: &crate::data::Data, v: &Value) -> bool {
    matches!(v.unspan(), Value::Call(op, a)
        if a.is_empty()
            && (*op as usize) < data.definitions.len()
            && data.def(*op).name() == "OpConvTextFromNull")
}

/// Is `arg` a work buffer made for this one call — the IR's default reference
/// `{ w = ""; ref(w) }` — rather than a buffer the caller was handed or reads again?
fn call_site_buffer(arg: &Value) -> bool {
    let Value::Block(b) = arg.unspan() else {
        return false;
    };
    matches!(
        b.operators.as_slice(),
        [Value::Set(w, x), Value::Call(_, r)]
            if matches!(x.unspan(), Value::Text(t) if t.is_empty())
                && matches!(r.as_slice(), [Value::Var(v)] if v == w)
    )
}

/// Is `x` a C place that reads the same twice and does nothing else — `name`, `&name`,
/// `(*name)` — so a call may take it and the caller name it again after?  Anything longer
/// may compute or write, and is not repeated.
fn plain_place(x: &str) -> bool {
    let inner = x
        .strip_prefix("&(*")
        .and_then(|r| r.strip_suffix(')'))
        .or_else(|| x.strip_prefix('&'))
        .unwrap_or(x);
    !inner.is_empty()
        && inner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn as_view(e: E) -> Result<String, String> {
    match e.kind {
        K::View => Ok(e.code),
        k => Err(format!("a text expected, a {k:?} found")),
    }
}

/// The value of `e` converted to shape `c`, for a parameter or a store.
/// @PLN204 — `e` as a 32-bit integer: a 64-bit value that does not fit reads null, as the
/// interpreter's `OpNarrow32` answers it.
fn as_int32(e: E) -> Result<String, String> {
    match e.kind {
        K::Int32 => Ok(e.code),
        _ => Ok(format!("loft_n32(cx, {})", as_int(e)?)),
    }
}

/// @PLN217 — `e` as the BUILD's integer, `loft_int` (`loft_width.h`): what a runtime function
/// takes where the value is a loft `integer` — a length, an index, a count.  `int32_t` in a
/// 32-bit build (`--width 32`), where a 64-bit value outside it reads null, and `int64_t`
/// otherwise.  Keyed on the build and not on how this unit holds its locals
/// (`LOFT_NO_C_INT32`), because the runtime's width is the build's.
/// The four bytes a 4-byte integer element holds: a value held in 32 bits as it stands (its
/// null is the element's own bit pattern, @PLN217), a 64-bit one through `loft_i4_bits`.
fn i4_bits(e: E) -> Result<String, String> {
    if e.kind == K::Int32 {
        Ok(format!("(uint32_t) {}", e.code))
    } else {
        Ok(format!("loft_i4_bits(cx, {})", as_int(e)?))
    }
}

fn as_wint(e: E) -> Result<String, String> {
    if crate::keys::width32_all() {
        as_int32(e)
    } else {
        as_int(e)
    }
}

/// @PLN217 — the kind of a runtime answer typed `loft_int`: see [`as_wint`].
fn wint() -> K {
    if crate::keys::width32_all() {
        K::Int32
    } else {
        K::Int
    }
}

fn as_shape(cx: &Cx, e: E, c: CType) -> Result<String, String> {
    match c {
        CType::Int => as_int(e),
        CType::Int32 => as_int32(e),
        CType::Bool => as_bool(e),
        CType::Text => as_view(e),
        CType::Ref => as_ref(e),
        CType::Tuple(id) => as_tuple(cx, e, id),
        CType::Enum => as_enum(e),
        CType::Float => as_float(e),
        CType::Single => as_single(e),
        CType::Char => as_char(e),
        CType::Fn => as_fn(e),
        CType::Ptr(lt) => match e.kind {
            K::Ptr(got) if got == lt => Ok(e.code),
            _ if e.code == "loft_ref_null(cx)" => Ok("0".into()),
            _ => Err(format!("expected pointer, got {:?}", e.kind)),
        },
        CType::Tr(_) | CType::TrVec => Err("a transient value outside its mapping".into()),
        CType::Void => Err("a void value".into()),
    }
}

/// The operators of each C shape, for the operators this backend writes.
/// A function epilogue's place in the body while it is being emitted (`Body::epilogue`): a line
/// no C statement can be, replaced by the frees when the function is assembled.
const EPILOGUE_MARK: &str = "\u{1}loft-epilogue\u{1}";

const OP_INT: &[&str] = &[
    "OpAddInt",
    "OpAddLong",
    "OpMinInt",
    "OpMinLong",
    "OpMulInt",
    "OpMulLong",
    "OpDivInt",
    "OpDivLong",
    "OpRemInt",
    "OpRemLong",
    "OpGetInt",
    "OpLengthVector",
    "OpLengthText",
    "OpSizeText",
    "OpTextSliceStart",
    "OpTextSliceEnd",
    "OpMinSingleInt",
    "OpBitNotSingleInt",
    "OpSizeStruct",
    "OpSizeHash",
    "OpLengthHash",
    "OpLengthIndex",
    "OpLengthSpatial",
    "OpLengthTrie",
    "OpSizeIndex",
    "OpSizeSpatial",
    "OpSizeTrie",
    "OpSizeVector",
    "OpMinSingleLong",
    "OpConvIntFromNull",
    "OpConvLongFromNull",
    "OpConvIntFromEnum",
    "OpLengthSorted",
    "OpRangeDefault",
    "OpGetByte",
    "OpGetByteNullable",
    "OpGetShort",
    "OpGetShortRaw",
    "OpGetShortFull",
    "OpGetInt4",
    // The unsigned and the raw 4-byte readers are `int64_t` too (`narrow_operator`'s
    // `loft_get_int4_full` / `_raw`): a hoisted `u32` field read asks its local's shape here.
    "OpGetInt4Raw",
    "OpGetInt4Full",
    "OpLandInt",
    "OpLandLong",
    "OpLorInt",
    "OpLorLong",
    "OpEorInt",
    "OpEorLong",
    "OpSLeftInt",
    "OpSLeftLong",
    "OpSRightInt",
    "OpSRightLong",
    "OpConvIntFromCharacter",
    "OpLengthCharacter",
    "OpAddIntNullable",
    "OpMinIntNullable",
    "OpMulIntNullable",
    "OpDivIntNullable",
    "OpRemIntNullable",
    "OpCastIntFromText",
    "OpCastLongFromText",
    "OpWalkBegin",
    "OpWalkStep",
    "OpWalkItemAt",
];
const OP_BOOL: &[&str] = &[
    "OpEqInt",
    "OpEqLong",
    "OpNeInt",
    "OpNeLong",
    "OpLtInt",
    "OpLtLong",
    "OpLeInt",
    "OpLeLong",
    "OpEqBool",
    "OpNeBool",
    "OpNot",
    "OpEqText",
    "OpNeText",
    "OpRefIsNull",
    "OpConvBoolFromInt",
    "OpConvBoolFromLong",
    "OpConvBoolFromEnum",
    "OpConvBoolFromRef",
    "OpGetBoolean",
    "OpVectorIsNull",
    "OpDistinctStore",
    "OpConvBoolFromText",
    "OpConvBoolFromCharacter",
    "OpConvBoolFromNull",
    "OpRemoveVector",
    "OpStoreLive",
    "OpEqContent",
    "OpNeContent",
    "OpEqRef",
    "OpNeRef",
    "OpWalkIsLast",
];
const OP_REF: &[&str] = &[
    "OpPlaceRecord",
    "OpConstRef",
    "OpGetDbRef",
    "OpGetRef",
    "OpGetField",
    "OpGetVector",
    "OpGetVectorNullable",
    "OpNullRefSentinel",
    "OpInsertVector",
    "OpRefFromChildRec",
    "OpSlotTag",
    "OpGetStackRef",
    "OpStoreBuf",
    "OpStoreBufOnly",
    "OpChildRecInPlace",
    "OpChildRec",
    "OpCoroutineRetain",
    "OpCoroutineAdopt",
    "OpWalkVec",
];
const OP_ENUM: &[&str] = &[
    "OpGetEnum",
    "OpCastEnumFromInt",
    "OpConvEnumFromNull",
    "OpConstEnum",
];
const OP_TEXT: &[&str] = &[
    "OpGetText",
    "OpCastTextFromEnum",
    "OpCastEnumFromText",
    "OpCastVectorFromText",
    "OpConvTextFromNull",
    "OpCastTextFromBool",
    "OpGetTextSub",
];
const OP_FLOAT: &[&str] = &[
    "OpFloatFromBits",
    "OpAddFloat",
    "OpMinFloat",
    "OpMulFloat",
    "OpDivFloat",
    "OpDivFloatNullable",
    "OpRemFloat",
    "OpRemFloatNullable",
    "OpPowFloat",
    "OpMinSingleFloat",
    "OpAbsFloat",
    "OpConvFloatFromNull",
    "OpConvFloatFromInt",
    "OpConvFloatFromLong",
    "OpConvFloatFromSingle",
    "OpMathPiFloat",
    "OpMathEFloat",
    "OpMathFuncFloat",
    "OpMathFunc2Float",
    "OpGetFloat",
];
const OP_SINGLE: &[&str] = &[
    "OpSingleFromBits",
    "OpAddSingle",
    "OpMinSingle",
    "OpMulSingle",
    "OpDivSingle",
    "OpDivSingleNullable",
    "OpRemSingle",
    "OpRemSingleNullable",
    "OpPowSingle",
    "OpMinSingleSingle",
    "OpAbsSingle",
    "OpConvSingleFromNull",
    "OpConvSingleFromInt",
    "OpCastSingleFromFloat",
    "OpMathFuncSingle",
    "OpMathFunc2Single",
    "OpGetSingle",
];
const OP_FCMP: &[&str] = &[
    "OpEqFloat",
    "OpNeFloat",
    "OpLtFloat",
    "OpLeFloat",
    "OpEqSingle",
    "OpNeSingle",
    "OpLtSingle",
    "OpLeSingle",
    "OpConvBoolFromFloat",
    "OpConvBoolFromSingle",
];
const OP_FINT: &[&str] = &[
    "OpCastIntFromFloat",
    "OpCastIntFromSingle",
    "OpFloatBits",
    "OpSingleBits",
];
const OP_CHAR: &[&str] = &[
    "OpConvCharacterFromInt",
    "OpConvCharacterFromNull",
    "OpTextCharacter",
    "OpTextCharacterNullable",
    "OpGetCharacter",
];

/// The C shape an operator's value is held in, for the operators this backend writes.
fn op_shape(name: &str) -> Option<CType> {
    // @PLN204 — `OpNarrow32` answers an `int32_t` (`FnWriter::narrow32`).
    if name == "OpNarrow32" {
        return Some(if super::no_c_int32() {
            CType::Int
        } else {
            CType::Int32
        });
    }
    let shapes = [
        (OP_INT, CType::Int),
        (OP_BOOL, CType::Bool),
        (OP_REF, CType::Ref),
        (OP_ENUM, CType::Enum),
        (OP_TEXT, CType::Text),
        (OP_FLOAT, CType::Float),
        (OP_SINGLE, CType::Single),
        (OP_FCMP, CType::Bool),
        (OP_FINT, CType::Int),
        (OP_CHAR, CType::Char),
    ];
    shapes
        .iter()
        .find(|(names, _)| names.contains(&name))
        .map(|(_, c)| *c)
}

/// `s` as a C string literal: printable ASCII as itself, every other byte as an octal escape
/// (three digits, so the next character can never extend it), `?` escaped against trigraphs.
/// `@FR-E-Report` — the position of the innermost located span `v` is wrapped in (a span
/// around a span: an inlined statement's line around the fault-prone operator's own), or
/// `None` when `v` carries none with a line.
fn innermost_span(mut v: &Value) -> Option<crate::lexer::Position> {
    let mut at = None;
    while let Value::Span(b) = v {
        if b.0.line != 0 {
            at = Some(b.0);
        }
        v = &b.1;
    }
    at
}

pub(crate) fn c_string(s: &str) -> String {
    let mut out = String::from("\"");
    for b in s.bytes() {
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'?' => out.push_str("\\?"),
            0x20..=0x7e => out.push(b as char),
            _ => {
                let _ = write!(out, "\\{b:03o}");
            }
        }
    }
    out.push('"');
    out
}

/// `c` without one pair of outer parentheses that enclose all of it: `if ((a == b))` is a
/// warning in every C compiler that reads it as a mistyped assignment.
fn bare(c: &str) -> &str {
    let Some(inner) = c.strip_prefix('(').and_then(|s| s.strip_suffix(')')) else {
        return c;
    };
    let mut depth = 0i32;
    for ch in inner.chars() {
        depth += match ch {
            '(' => 1,
            ')' => -1,
            _ => 0,
        };
        if depth < 0 {
            return c;
        }
    }
    if depth == 0 { inner } else { c }
}

fn unsupported(v: &Value) -> String {
    let kind = format!("{v:?}");
    let kind = kind.split(['(', ' ', '{']).next().unwrap_or("value");
    format!("the construct {kind}")
}

/// A kind a store link carries: the place's own get and set read and write it
/// (`FnWriter::link_access`).
fn link_kind(tp: &crate::data::Type) -> bool {
    use crate::data::Type;
    matches!(
        tp.base(),
        Type::Integer(_)
            | Type::Character
            | Type::Single
            | Type::Float
            | Type::Boolean
            | Type::Enum(_, false, _)
            | Type::Text(_)
    )
}

/// The `&` locals of `def` that link a store place: every bind (`link_set_repoints`) names an
/// element or a field, or another store link (`OpVarRef`), none a variable (`OpCreateStack`),
/// and the kind has a field operator.  A link to a link follows it, so the answer is the
/// fixpoint over the binds.
fn store_links(cx: &Cx, def_body: &crate::data::Body, seed: &[u16]) -> Vec<bool> {
    use crate::data::Type;
    let vars = def_body.variables();
    let n = vars.count() as usize;
    let args = vars.arguments();
    let mut binds: Vec<Vec<&Value>> = vec![Vec::new(); n];
    def_body.code().walk(&mut |node| {
        if let Value::Set(v, x) = node
            && !args.contains(v)
            && matches!(vars.tp(*v).base(), Type::RefVar(_))
            && crate::scopes::link_set_repoints(cx.data, vars, *v, x)
        {
            binds[*v as usize].push(x);
        }
    });
    let kind_ok = |v: usize| {
        let Type::RefVar(tp) = vars.tp(v as u16).base() else {
            return false;
        };
        link_kind(tp)
    };
    let mut store = vec![false; n];
    for &a in seed {
        store[a as usize] = true;
    }
    loop {
        let mut changed = false;
        for v in 0..n {
            if store[v] || binds[v].is_empty() || !kind_ok(v) {
                continue;
            }
            let all_places = binds[v].iter().all(|x| match x.unspan() {
                Value::Call(d, xs) => match cx.data.def(*d).name() {
                    "OpCreateStack" => names_a_room(xs, &store),
                    "OpVarRef" => matches!(xs.as_slice(), [Value::Var(a)] if store[*a as usize]),
                    "OpGetField" | "OpGetVector" | "OpVectorRef" => true,
                    _ => call_returns_store_place_in(cx, *d, xs, &store),
                },
                Value::CallRef(fv, xs) => call_ref_returns_store_place_in(vars, *fv, xs, &store),
                _ => true,
            });
            if all_places {
                store[v] = true;
                changed = true;
            }
        }
        if !changed {
            return store;
        }
    }
}

/// Does `v`'s single-dep chain reach one of `bufs`?  As native's `grows_buffer` follows a
/// mover's root.
fn chain_reaches(vars: &crate::variables::Function, v: u16, bufs: &[u16]) -> bool {
    let mut cur = v;
    for _ in 0..vars.var_count() {
        if bufs.contains(&cur) {
            return true;
        }
        match vars.tp(cur).depend().as_slice() {
            [d] if *d != cur => cur = *d,
            _ => return false,
        }
    }
    false
}

/// The member of `params` that `v`'s dep chain ends at, through single-dep views (sixteen
/// steps at most), as native's `param_root`.
fn param_root(vars: &crate::variables::Function, v: u16, params: &[u16]) -> Option<u16> {
    let mut cur = v;
    for _ in 0..16 {
        if params.contains(&cur) {
            return Some(cur);
        }
        let [d] = vars.tp(cur).depend()[..] else {
            return None;
        };
        cur = d;
    }
    None
}

/// The C shape that holds a value of kind `k`, for a value staged into a temporary; `None` for
/// a view or a condition-less kind no temporary can hold whole.
fn shape_of_kind(k: K) -> Option<CType> {
    Some(match k {
        K::Int => CType::Int,
        K::Int32 => CType::Int32,
        K::Cond | K::Bool => CType::Bool,
        K::Ref => CType::Ref,
        K::Enum => CType::Enum,
        K::Float => CType::Float,
        K::Single => CType::Single,
        K::Char => CType::Char,
        K::Fn => CType::Fn,
        K::Tup(id) => CType::Tuple(id),
        K::Ptr(lt) => CType::Ptr(lt),
        K::View | K::Void => return None,
    })
}

/// `@FR-B-RefType-Return` — does a `-> &scalar` / `-> &text` call `d(xs)` return a store `loft_ref`
/// rather than a stack pointer?
fn call_returns_store_place_in(cx: &Cx, d: u32, xs: &[Value], store: &[bool]) -> bool {
    let def = cx.data.def(d);
    let def_body = cx.data.body(d);
    if !def.returned_ref || !matches!(def.returned().base(), crate::data::Type::RefVar(_)) {
        return false;
    }
    let p = if def.returned_ref_param == u16::MAX {
        0
    } else {
        def.returned_ref_param as usize
    };
    if let Some(attr) = def.attributes().get(p)
        && let crate::data::Type::RefVar(p_inner) = attr.typedef.base()
        && (crate::data::is_scalar(p_inner.base())
            || matches!(
                p_inner.base(),
                crate::data::Type::Text(_) | crate::data::Type::Tuple(_)
            ))
    {
        if def_body
            .variables()
            .arguments()
            .get(p)
            .is_some_and(|&v| def_body.variables().is_store_text_link(v))
        {
            return true;
        }
        return xs
            .get(p)
            .is_some_and(|a| arg_is_store_place_in(cx, a, store));
    }
    true
}

fn call_ref_returns_store_place_in(
    vars: &crate::variables::Function,
    fv: u16,
    xs: &[Value],
    store: &[bool],
) -> bool {
    let tp = vars.tp(fv).base();
    let crate::data::Type::Function(params, ret, ..) = tp.base() else {
        return false;
    };
    if !matches!(ret.base(), crate::data::Type::RefVar(_)) {
        return false;
    }
    let cands = tp.fn_return_deps_attrs().unwrap_or_else(|| vec![0]);
    let p = cands.first().copied().unwrap_or(0);
    if let Some(pt) = params.get(p)
        && let crate::data::Type::RefVar(p_inner) = pt.base()
        && (crate::data::is_scalar(p_inner.base())
            || matches!(
                p_inner.base(),
                crate::data::Type::Text(_) | crate::data::Type::Tuple(_)
            ))
    {
        return xs.get(p).is_some_and(|a| match a.unspan() {
            Value::Var(v) => store.get(*v as usize).copied().unwrap_or(false),
            Value::Call(..) => true,
            _ => false,
        });
    }
    true
}

/// Does `OpCreateStack(xs)` name a variable, or a member of a tuple, that lies in a store?
fn names_a_room(xs: &[Value], store: &[bool]) -> bool {
    matches!(xs, [Value::Var(v) | Value::TupleGet(v, _)] if store.get(*v as usize) == Some(&true))
}

fn arg_is_store_place_in(cx: &Cx, a: &Value, store: &[bool]) -> bool {
    match a.unspan() {
        Value::Var(v) => store.get(*v as usize).copied().unwrap_or(false),
        Value::Call(op, args) => match cx.data.def(*op).name() {
            "OpCreateStack" => names_a_room(args, store),
            "OpVarRef" => {
                matches!(args.as_slice(), [Value::Var(v)] if store.get(*v as usize).copied().unwrap_or(false))
            }
            "OpGetField" | "OpGetVector" | "OpVectorRef" => true,
            _ => call_returns_store_place_in(cx, *op, args, store),
        },
        _ => false,
    }
}

/// `@FR-R-SliceArg`: the wrapper variable of a slice VALUE — the block a slice used as a value is
/// lowered to, `{ OpDatabase(w, tp); it = OpGetField(w, 0, …); OpSetInt4(w, 0, 0); <bounds>;
/// OpSliceView(it, src, lo, hi, row); it }` — when `arg` is exactly that; `None` for every other
/// argument.
fn slice_carrier(data: &crate::data::Data, arg: &Value) -> Option<u16> {
    let Value::Block(block) = arg.unspan() else {
        return None;
    };
    let call = |node: &Value| match node.unspan() {
        Value::Call(def, operands) if (*def as usize) < data.definitions.len() => {
            Some((data.def(*def).name(), operands.clone()))
        }
        _ => None,
    };
    let names = |node: Option<&Value>, var: u16| matches!(node.map(Value::unspan), Some(Value::Var(found)) if *found == var);
    let ops: Vec<&Value> = block
        .operators
        .iter()
        .filter(|op| !matches!(op.unspan(), Value::Line(_)))
        .collect();
    let (first, last) = (ops.first()?, ops.last()?);
    let (mint, mint_ops) = call(first)?;
    let wrapper = match (mint, mint_ops.as_slice()) {
        ("OpDatabase", [Value::Var(wrapper), _]) => *wrapper,
        _ => return None,
    };
    let Value::Var(iter) = last.unspan() else {
        return None;
    };
    let iter = *iter;
    let mut bound = false;
    let mut sliced = false;
    for op in &ops[1..ops.len() - 1] {
        match op.unspan() {
            Value::Set(var, value) if *var == iter => {
                bound = matches!(call(value), Some((get, operands))
                    if get == "OpGetField" && names(operands.first(), wrapper));
            }
            other => {
                if let Some((slice, operands)) = call(other)
                    && slice == "OpSliceView"
                    && names(operands.first(), iter)
                {
                    sliced = true;
                }
            }
        }
    }
    (bound && sliced).then_some(wrapper)
}

/// The statements of a loop body, nested blocks, arms and inner loops included, and whether
/// any of them leaves the loop other than by its end: a `return`, or a `break` or `continue`
/// past the loop (`depth` counts the loops nested inside it).
fn loop_statements<'v>(v: &'v Value, depth: u16, out: &mut Vec<&'v Value>, leaves: &mut bool) {
    out.push(v);
    match v.unspan() {
        Value::Return(_) => *leaves = true,
        Value::Break(n) | Value::Continue(n) if *n > depth => *leaves = true,
        Value::Block(bl) => {
            for o in &bl.operators {
                loop_statements(o, depth, out, leaves);
            }
        }
        Value::Loop(bl) => {
            for o in &bl.operators {
                loop_statements(o, depth + 1, out, leaves);
            }
        }
        Value::If(c, t, e) => {
            loop_statements(c, depth, out, leaves);
            loop_statements(t, depth, out, leaves);
            loop_statements(e, depth, out, leaves);
        }
        other => other.for_each_child(&mut |c: &'v Value| {
            loop_statements(c, depth, out, leaves);
        }),
    }
}

/// Does `v` name a variable of `reach` outside the append sites in `sites`?
fn mentions_outside(
    v: &Value,
    reach: &std::collections::HashSet<u16>,
    sites: &std::collections::HashSet<*const Value>,
    found: &mut bool,
) {
    if *found || sites.contains(&std::ptr::from_ref(v)) {
        return;
    }
    // Every spelling that names a variable: a read, a rebind, a tuple's part, a fn-ref call
    // through it, an iteration over it.
    let named = match v {
        Value::Var(x)
        | Value::Set(x, _)
        | Value::TupleGet(x, _)
        | Value::TuplePut(x, _, _)
        | Value::CallRef(x, _)
        | Value::Iter(x, _, _, _) => Some(*x),
        _ => None,
    };
    if named.is_some_and(|x| reach.contains(&x)) {
        *found = true;
        return;
    }
    v.for_each_child(&mut |c: &Value| mentions_outside(c, reach, sites, found));
}

/// `@FR-R-Invariant`'s hoist clause: is `v` a chain of the operators that report nothing — `+ -
/// *` and negation (null on overflow), `& | ^` — over variables and literals?
fn silent_chain(v: &Value, data: &crate::data::Data) -> bool {
    match v.unspan() {
        Value::Var(_) | Value::Int(_) | Value::Long(_) => true,
        Value::Call(d, args) => {
            matches!(
                data.def(*d).name(),
                "OpAddInt"
                    | "OpMinInt"
                    | "OpMulInt"
                    | "OpMinSingleInt"
                    | "OpLandInt"
                    | "OpLorInt"
                    | "OpEorInt"
            ) && args.iter().all(|a| silent_chain(a, data))
        }
        _ => false,
    }
}
