//! USE-analysis (first version) — derive a per-binding copy-vs-borrow VERDICT from
//\! @I60 — Scope & dependency/lifetime tracker (deps)
//! how a variable is *used*, not from the shape of its right-hand side.
//!
//! This is the dependable layer the copy-vs-borrow elision builds on; the original
//! design is `doc/claude/plans/25-nullable-sequences/use-analysis-prework-design.md`
//! and `materialization-algorithm-design.md`. Its outputs are consumed by
//! **default-on codegen**: the `Verdict` drives an `ElidePlan` (borrow-inline, wired
//! into `scopes::elide_borrows`) and a `MovePlan` (last-use move, wired into
//! `scopes::move_elide`); the dumps (`LOFT_MATERIALIZE_DUMP`, `--report-copies`,
//! `LOFT_WARN_COPIES`) are opt-in views on the same verdicts.
//!
//! By the time this runs (post-parse, in `scopes::check`), a `v = src.f` vector copy
//! has already been lowered to the **copy idiom**: a fresh `OpDatabase` buffer `vdb`,
//! `v = OpGetField(vdb, …)`, and one `OpAppendVector(v, src.f)` filling it. So the
//! analysis recognises that idiom (exactly what the elision rewrite consumes) and
//! decides whether the copy could instead be a borrow.
//!
//! Soundness is by **conservative default**: a binding is `Borrow` ONLY when proven
//! safe at the Tier-0 envelope — single def, the source `src` is a parameter, and
//! neither `v` nor `src` ever appears outside a known-reader argument position (so `v`
//! is read-only and non-escaping — ¬D1/¬D3 — and `src` is unmutated — ¬D2; the param
//! lifetime gives the rest of ¬D3). Anything not proven is `Copy`. An unrecognised use
//! can only *lose* an elision, never produce a wrong borrow.

use crate::data::{Data, DefType, Type, Value};
use crate::lexer::Position;
use crate::op_sets::is_first_arg_write_name;
use crate::variables::Function;
// The Fx tables (`crate::fxhash`): this pass hashes definition and variable numbers on
// every node it visits, and SipHash was a quarter of its cost (@PLN166 B4).
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};

/// The materialization decision for one binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Proven safe to alias the source store instead of deep-copying (Tier 0).
    Borrow,
    /// The conservative default — deep-copy into an independent store.
    Copy,
}

/// @PLN90 — the WARNING bucket for a copy (which `COPY_DIAGNOSTICS.md` drives). The verdict
/// says *whether* a copy happens; this says *what to do about it*.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyClass {
    /// A `Borrow` — already eliminated, not a copy. No warning.
    Eliminated,
    /// Bucket 2 — a borrow WOULD be sound; the copy is only analysis/codegen weakness. The
    /// north-star elimination worklist. WARN (the actionable "you didn't have to copy").
    Avoidable,
    /// Inherent to the ownership model — constructing an owning structure (`S { f: src }`)
    /// or assigning into an owning slot (`v[i] = e`) *owns* its data. This is exactly what
    /// the programmer asked for, not a surprise. SILENT (no warning).
    Implicit,
    /// Forced by circumstance (a short-lived source, a later mutation) — required as
    /// written, but the user could restructure. Indicated (informational), never silent.
    Forced,
    /// @PLN90 (item 1) — an UNBOUND copy whose SOURCE is a compiler-generated temporary
    /// (`_`-prefixed: `__ref_N`, `___par_mat_e_N`, `_comp_N`, …; `is_compiler_generated`).
    /// A real copy and a candidate for US to eliminate (the developer worklist), but NOT
    /// user-actionable — the user never wrote the source, so the user-facing report must
    /// exclude it. Distinct from `Implicit` (genuinely no unbound copy) and from
    /// `Avoidable`/`Forced` (which name a source the user can act on).
    Internal,
}

/// One row of the analysis result: the verdict for a single vector-copy binding.
#[derive(Clone, Debug)]
pub struct VerdictRow {
    pub var_nr: u16,
    pub var_name: String,
    /// The source variable of the copied `src` / `src.f` (`u16::MAX` if not a var).
    pub source: u16,
    pub verdict: Verdict,
    /// Human-readable justification (for the dump and test diagnostics).
    pub reason: &'static str,
    /// @PLN90 — the warning bucket: `Eliminated` (Borrow) · `Avoidable` (warn — the
    /// worklist) · `Implicit` (model-inherent ownership — silent) · `Forced` (informational).
    /// See [`CopyClass`] and COPY_DIAGNOSTICS.md.
    pub class: CopyClass,
    /// @PLN90 item 2 — the copy site's source location (`file:line:pos`), when the emitting
    /// op carries a span. Makes a `<record>` element-set copy (no named target var)
    /// actionable in the report. `None` when the op is unspanned.
    pub loc: Option<Position>,
    /// @PLN131 Q6.1 — where `source` is used AGAIN after the copy site, when that use carries
    /// a position. This is the fact a conditional suggestion has to state: the copy exists
    /// *because* of this use, so it is the one the author decides about. `None` when the
    /// source is not a variable or the surviving use is unspanned.
    pub source_last_use: Option<Position>,
    /// @PLN90 Step 5 — true for a SURVIVAL-SPLIT row (a construction / record copy classified by
    /// its source's fate — "you duplicated a live value"). The user-facing `report_copies` shows
    /// only these; the var-buffer / return-buffer copies (a separate elision/`__retbuf` class,
    /// which is where the stdlib's copies land) stay in the developer dump.
    pub survival: bool,
    /// The copied value is a FIELD of `source` (`src.f`), not `source` itself.  Its fate
    /// cannot decide the copy: ending `source`'s life moves nothing out of it, so such a copy
    /// is forced as written, and the type it copies is not `source`'s.
    pub projection: bool,
    /// The address of the copy's node in the function body, for a survival-split row: the
    /// site a path-aware question about the source is asked at ([`crate::lease::Frame::read_after_addr`]).
    /// `0` for a row that has no single copy node.
    pub site: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Ctx {
    /// The node sits in a known-reader op's argument position (a pure read).
    ReaderArg,
    /// Any other position — conservatively a mutation / escape / unknown use.
    Other,
}

/// The base variable of a `src` / `src.f` expression, if any.
/// Is `node` a projection of a variable (`v.f`), as opposed to the variable itself?  The
/// counterpart of [`base_var`], which answers the same base for both.
fn is_projection_of_var(node: &Value) -> bool {
    !matches!(node.unspan(), Value::Var(_))
}

fn base_var(node: &Value, get_field: u32) -> Option<u16> {
    match node.unspan() {
        Value::Var(s) => Some(*s),
        Value::Call(d, args) if *d == get_field => match args.first().map(Value::unspan) {
            Some(Value::Var(s)) => Some(*s),
            _ => None,
        },
        _ => None,
    }
}

/// Does this call RELEASE its first argument: a free ([`OpSets::frees`]), or a drop hook or cascade
/// ([`Data::is_drop_function`])?
///
/// A release is neither a read of the value nor a write into it.  The lints that count uses read
/// the IR after `scopes::check`, which places a release for every value it owns; counted as a use,
/// that release hides the very fact a lint asks about — a copy nothing reads, or a member two
/// owners release.
pub(crate) fn releases_first_arg(data: &Data, op: u32) -> bool {
    data.op_sets().frees.contains(&op) || data.is_drop_function(op)
}

/// @PLN107 S1 — per-variable ACCESS classification for the dead-store lint. Returns, indexed
/// by `var_nr`, `(reads, write_targets)`: how many times each local is READ (its value
/// observed) versus used only as the WRITE-TARGET base of an element/field/keyed setter
/// (`d[i]=x`, `d.f=x`).
///
/// Deliberately DECOUPLED from `Function::uses` (which drives codegen last-use elision and
/// MUST NOT change): a `Var(d)` at arg 0 of an `OpSet*` bumps `uses` but is a write-target,
/// not a read. WRITES are restricted to the `OpSet*` family on purpose — the copy-fill
/// `OpAppendVector` that lowers `d = s.f` is a DEFINITION, not a user mutation, and counting
/// it would misread an unused copy as a dead store. Projection handling mirrors
/// [`projection_ops`]: `d.f[i]=x` → `OpSetInt(OpGetField(Var(d),f), i, v)` descends to the
/// root var `d`, and the projection's INDEX args are ordinary reads.
pub(crate) fn dead_store_accesses(body: &Value, func: &Function, data: &Data) -> Vec<(u16, u16)> {
    let mut acc = vec![(0u16, 0u16); func.var_count()];
    let cx = AccessCx::new(data, func);
    classify_access(body, &cx, &mut acc);
    // loft#1840 — the program's own `+=` is the mutation an append-family op cannot show: the
    // ops it lowers to are the ones a copy's fill is made of, so the parser marked the local.
    // Only into a COPY (`(B-Copy)`): an append into a fresh collection is how it is built, and
    // a built collection nothing reads is not a write that a source lost.
    for (v, slot) in acc.iter_mut().enumerate() {
        if cx.appended_copy(v as u16) {
            slot.1 = slot.1.saturating_add(1);
        }
    }
    acc
}

impl<'a> AccessCx<'a> {
    fn new(data: &'a Data, func: &'a Function) -> Self {
        let ops = data.op_sets();
        AccessCx {
            data,
            func,
            fill_dests: [
                data.def_nr("OpPreAllocVector"),
                data.def_nr("OpFinishRecord"),
                data.def_nr("OpAppendText"),
                data.def_nr("OpAppendCharacter"),
            ],
            copy_fills: [
                (data.def_nr("OpReplaceVector"), 0),
                (data.def_nr("OpReplaceKeyed"), 1),
            ],
            projs: std::sync::Arc::clone(&ops.projections),
            writes: std::sync::Arc::clone(&ops.write_first_arg),
            lens: std::sync::Arc::clone(&ops.lengths),
            copy_record: data.def_nr("OpCopyRecord"),
            database: data.def_nr("OpDatabase"),
            value_struct_copies: (0..func.count())
                .filter_map(|v| func.label(v).strip_prefix("__vs_src_")?.parse::<u16>().ok())
                .chain((0..func.count()).filter(|&v| func.param_copy_of(v, data).is_some()))
                .collect(),
        }
    }
}

/// Shared read-only context for the access walk (op-name sets computed once).
struct AccessCx<'a> {
    data: &'a Data,
    /// The locals' marks — which the program's own `+=` wrote into and which a bind copied
    /// ([`Self::appended_copy`]).
    func: &'a Function,
    /// The ops a `+=` lowers to that write into their first argument and observe nothing of
    /// its content: `OpPreAllocVector` (a capacity hint), `OpFinishRecord` (installs a built
    /// record into its collection), a text's `OpAppendText` / `OpAppendCharacter`, and every
    /// `OpFormat*` ([`Self::is_fill_dest`]).  For a copy the program appended to, that
    /// argument is a write destination, not a read (loft#1840).  Any other local keeps them as
    /// reads, which is what keeps a fresh literal (`v = [1, 2]`, `t = "{x}"`, filled the same
    /// way) out of the lint.
    fill_dests: [u32; 4],
    /// The whole-value COPY fills that name their destination by position — a nullable
    /// vector's `OpReplaceVector(dest, src)` and a keyed collection's `OpReplaceKeyed(src,
    /// dest)` — the twins of the `OpAppendVector` fill the write family above already treats
    /// as definitional.  Their destination is neither read nor mutated by the program; read
    /// as a use, it hid every write into a nullable-vector or keyed copy (loft#1840).
    copy_fills: [(u32, usize); 2],
    /// Projection ops (`OpGetField`/`OpGetVector`/…) — a write through one of these
    /// propagates the write context to arg 0.
    projs: std::sync::Arc<HashSet<u32>>,
    /// Ops that write through arg 0 (`first_arg_write_ops`): their arg-0 base is a
    /// write-DESTINATION, never a read (this is what makes the `d = s.f` copy-fill append
    /// stop counting `d` as read).
    writes: std::sync::Arc<HashSet<u32>>,
    /// Collection `len` methods ([`length_ops`]): the subject is observed for its COUNT,
    /// which no element write can change, so it is not a value read.
    lens: std::sync::Arc<HashSet<u32>>,
    /// `OpCopyRecord` — the one write op whose destination is arg **1**, not arg 0
    /// (`OpCopyRecord(source, dest, type)`).  `w[i] = Row{…}` lowers to it, so without
    /// this the whole-element assign was invisible to the dead-store lint (loft#670).
    copy_record: u32,
    /// `OpDatabase` — see [`Self::value_struct_copies`].
    database: u32,
    /// The locals `scopes::value_struct_copy` rewrote into a copy of the view they were bound
    /// from: it names its source temp `__vs_src_<N>` after the destination `N`, and allocates `N`
    /// with `OpDatabase` before copying into it.  That allocation defines the copy, so it is not a
    /// read.  A value-struct parameter's entry copy (`@FR-F-ParamValue`,
    /// `Function::param_copy_of`) is allocated the same way.  Any other `OpDatabase` keeps its read: a record literal is built into its variable
    /// the same way, and a fresh record is not a lost copy.
    value_struct_copies: HashSet<u16>,
}

impl AccessCx<'_> {
    /// A COPY the program's own `+=` wrote into (loft#1840): bound by copying a place
    /// (`copy_bound`) or a value-struct copy the scope pass made.  Only there is an append
    /// the mutation the lint reports and its fill ops are no reads — a collection built
    /// fresh keeps both as they were, so a fresh one nothing reads stays silent.
    /// One of [`Self::fill_dests`] — or an `OpFormat*`, which renders into its first
    /// argument; asked by name only once the target is known to be an appended copy.
    fn is_fill_dest(&self, op: u32) -> bool {
        self.fill_dests.contains(&op) || self.data.def(op).name().starts_with("OpFormat")
    }

    fn appended_copy(&self, v: u16) -> bool {
        self.func.user_appended(v)
            && (self.func.holds_a_copy(v) || self.value_struct_copies.contains(&v))
    }
}

/// An op that sets a field or element its first argument names: the `OpSet*` family, and the
/// out-of-line field writes the rewrites lower `OpSetChildRec` to (@PLN219) — a write through
/// a copy that one of them makes is as lost as the `OpSetChildRec` it replaced.
fn is_setter(op: u32, data: &Data) -> bool {
    let name = data.def(op).name();
    name.starts_with("OpSet")
        || matches!(
            name,
            "OpAdoptChildRec" | "OpMoveChildRec" | "OpChildRecInPlace" | "OpDemoteRec"
        )
}

fn bump_read(acc: &mut [(u16, u16)], v: u16) {
    if let Some(slot) = acc.get_mut(v as usize) {
        slot.0 = slot.0.saturating_add(1);
    }
}

fn bump_write(acc: &mut [(u16, u16)], v: u16) {
    if let Some(slot) = acc.get_mut(v as usize) {
        slot.1 = slot.1.saturating_add(1);
    }
}

/// Classify every `Var` occurrence reachable from `node`. Only the write-introducing /
/// var-carrying variants are special-cased; everything else delegates to `for_each_child`
/// (whose `Var` children are all value-observing reads). `Set`/`Iter` TARGET vars are NOT
/// visited by `for_each_child`, so a plain definition/reassignment correctly counts as
/// neither a read nor a copy-mutate write.
fn classify_access(node: &Value, cx: &AccessCx, acc: &mut [(u16, u16)]) {
    match node.unspan() {
        // A release observes nothing: see [`releases_first_arg`].
        Value::Call(op, _) if releases_first_arg(cx.data, *op) => {}
        Value::Call(op, args)
            if *op == cx.database
                && matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if cx.value_struct_copies.contains(v)) =>
        {
            for a in &args[1..] {
                classify_access(a, cx, acc);
            }
        }
        Value::Var(v) | Value::TupleGet(v, _) | Value::FnRefDnr(v) => bump_read(acc, *v),
        Value::FnRef(_, clos, _) => bump_read(acc, *clos),
        Value::TuplePut(v, _, inner) => {
            bump_write(acc, *v);
            classify_access(inner, cx, acc);
        }
        Value::CallRef(v, args) => {
            bump_read(acc, *v);
            for a in args {
                classify_access(a, cx, acc);
            }
        }
        // A collection `len`: its subject is observed for COUNT only, so it is not a value
        // read and cannot discharge the dead-store signal.  Index/projection args on the way
        // down are ordinary reads; a var reached any OTHER way still counts normally, so a
        // copy that is genuinely used stays silent.
        Value::Call(op, args) if cx.lens.contains(op) && !args.is_empty() => {
            classify_length_subject(&args[0], cx, acc);
            for a in &args[1..] {
                classify_access(a, cx, acc);
            }
        }
        Value::Call(op, args)
            if let Some(&(_, dest)) = cx.copy_fills.iter().find(|(o, _)| o == op)
                && dest < args.len() =>
        {
            for (i, a) in args.iter().enumerate() {
                if i == dest {
                    classify_write_base(a, cx, acc, false);
                } else {
                    classify_access(a, cx, acc);
                }
            }
        }
        Value::Call(op, args)
            if !args.is_empty()
                && matches!(place_root(&args[0], cx.data), Some(v) if cx.appended_copy(v))
                && cx.is_fill_dest(*op) =>
        {
            classify_write_base(&args[0], cx, acc, false);
            for a in &args[1..] {
                classify_access(a, cx, acc);
            }
        }
        // Any op that writes through arg 0: arg-0 base is a write-DESTINATION (not a read).
        // Count it as a copy-mutate WRITE-TARGET only for the `OpSet*` family — append/insert/
        // clear are definitional/bulk fills (the `d = s.f` copy-fill lands here) and are neither
        // a read nor the dead-store mutation signal. The remaining args are ordinary reads.
        Value::Call(op, args) if cx.writes.contains(op) && !args.is_empty() => {
            let setter = is_setter(*op, cx.data);
            classify_write_base(&args[0], cx, acc, setter);
            // `@FR-F-ParamValue` — a parameter's entry copy written back from its own field
            // (`p.x += 1`) is a write the caller never sees.
            let param_copy = matches!(place_root(&args[0], cx.data),
                Some(v) if cx.func.param_copy_of(v, cx.data).is_some());
            for (i, a) in args.iter().enumerate().skip(1) {
                if setter && param_copy && i >= 2 && args.len() >= 3 {
                    classify_written_back(a, &args[0], &args[1], cx, acc);
                } else {
                    classify_access(a, cx, acc);
                }
            }
        }
        // `OpCopyRecord(source, dest, type)` — the destination is arg 1.  It counts as a
        // copy-mutate write only when it is a PROJECTION of a var (`w[i] = Row{…}`, which
        // overwrites an element of an existing container).  A BARE var destination is a
        // definitional fill (`d = s.f` materialising a value-struct copy), which is neither
        // a read nor the dead-store signal — the same split `classify_write_base` already
        // draws for the append family (loft#670).
        Value::Call(op, args) if *op == cx.copy_record && args.len() >= 2 => {
            classify_access(&args[0], cx, acc);
            let elem_write = !matches!(args[1].unspan(), Value::Var(_));
            classify_write_base(&args[1], cx, acc, elem_write);
            for a in &args[2..] {
                classify_access(a, cx, acc);
            }
        }
        other => other.for_each_child(&mut |c| classify_access(c, cx, acc)),
    }
}

/// The value a setter writes into field `off` of a parameter's entry copy `base`: a read of
/// that same field inside it (`p.x += 1`, `OpSetInt(p, 0, OpAddInt(OpGetInt(p, 0), 1))`)
/// observes nothing but the write's own input, so it is no read of the copy; every other read
/// in the value counts as one.
fn classify_written_back(
    node: &Value,
    base: &Value,
    off: &Value,
    cx: &AccessCx,
    acc: &mut [(u16, u16)],
) {
    if let Value::Call(get, gargs) = node.unspan()
        && gargs.len() == 2
        && cx.data.def(*get).name().starts_with("OpGet")
        && crate::data::same_read_place(cx.data, &gargs[0], base)
        && gargs[1].unspan() == off.unspan()
    {
        return;
    }
    match node.unspan() {
        Value::Call(op, args)
            if cx.data.def(*op).name().starts_with("Op") && !cx.writes.contains(op) =>
        {
            for a in args {
                classify_written_back(a, base, off, cx, acc);
            }
        }
        other => classify_access(other, cx, acc),
    }
}

/// Descend a `len` subject to its root var WITHOUT counting a read there, mirroring
/// [`classify_write_base`]'s walk.  `len(d)` and `len(d.f)` both observe only a count;
/// any index expression along the chain is a real read and is classified normally.
fn classify_length_subject(node: &Value, cx: &AccessCx, acc: &mut [(u16, u16)]) {
    match node.unspan() {
        // An append changes the count an element write cannot, so for a local the program
        // appended to, its `len` is a read of what the append wrote (loft#1840).
        Value::Var(v) if cx.appended_copy(*v) => bump_read(acc, *v),
        Value::Var(_) => {}
        Value::Call(op, args) if cx.projs.contains(op) && !args.is_empty() => {
            classify_length_subject(&args[0], cx, acc);
            for a in &args[1..] {
                classify_access(a, cx, acc);
            }
        }
        other => classify_access(other, cx, acc),
    }
}

/// Descend the write-destination base (`args[0]` of a write-through op) through its
/// projection chain (`d.f[i]=x` → `OpSet…(OpGetField(Var(d),f), …)`) to the root var,
/// counting projection INDEX args as ordinary reads. The root var is recorded as a
/// write-target only when `count_target` (an `OpSet*` mutation); otherwise it is a
/// definitional/bulk destination — neither read nor target.
fn classify_write_base(node: &Value, cx: &AccessCx, acc: &mut [(u16, u16)], count_target: bool) {
    match node.unspan() {
        Value::Var(v) => {
            if count_target {
                bump_write(acc, *v);
            }
        }
        Value::Call(op, args) if cx.projs.contains(op) && !args.is_empty() => {
            classify_write_base(&args[0], cx, acc, count_target);
            for a in &args[1..] {
                classify_access(a, cx, acc);
            }
        }
        other => classify_access(other, cx, acc),
    }
}

/// One var's `Set`s, as [`Uses`]' `def_count` keeps them.
#[derive(Default, Clone, Copy)]
struct SetDefs {
    count: u32,
    valued: bool,
}

struct Uses {
    get_field: u32,
    op_append: u32,
    op_database: u32,
    /// Every op that RELEASES its first argument ([`OpSets::frees`]) — scope machinery, never a
    /// use of what it releases.
    frees: std::sync::Arc<HashSet<u32>>,
    /// The drop hooks and cascades ([`OpSets::drop_functions`]) — scope machinery too.
    drop_functions: std::sync::Arc<HashSet<u32>>,
    /// @PLN90 — `OpCopyRecord` def_nr: a record deep-copy (`v[i] = e`, a `?? E{…}` default
    /// element, a struct copy). Not append-based, so the var-buffer / construction /
    /// return-buffer branches never see it; recorded here so the decision covers it.
    op_copy_record: u32,
    /// Shared with [`OpSets`] — an `Arc` so building `Uses` per function is a refcount
    /// bump, not a rebuild of a set that cannot have changed.
    projections: std::sync::Arc<HashSet<u32>>,
    value_readers: std::sync::Arc<HashSet<u32>>,
    /// @PLN90 item 3 — ops that write through their first argument (see
    /// [`is_first_arg_write_name`]).
    write_first_arg: std::sync::Arc<HashSet<u32>>,
    /// Pre-order position counter — a total order on nodes that, OUTSIDE loops,
    /// matches execution order (Tier 1 uses it to prove a source is unmutated
    /// after the copy-fill). Bumped once per visited node.
    pos: usize,
    /// Loop nesting at the current node (`Value::Loop`, which for-loops desugar
    /// to). Back-edges break the position↔execution correspondence, so Tier 1
    /// refuses any copy whose fill sits at depth > 0.
    loop_depth: u32,
    /// Inside a `yield`'s value.  A record copy there is the one `@FR-G-Own` requires of an existing value — no restructuring of the source turns it into
    /// a move — so it is not a copy the notice can offer to avoid.
    in_yield: bool,
    /// @PLN90 item 2 — track source locations for the report. Only ON when
    /// `LOFT_COPY_SURVIVAL` is set (positions are needed only for the survival report), so the
    /// default hot path pays no `Position` clone and stays byte-identical.
    track_pos: bool,
    /// @PLN90 item 2 — the nearest ENCLOSING span position (breadcrumb). The copy ops
    /// (`OpAppendVector` / `OpCopyRecord`) carry no span themselves, so a copy site borrows the
    /// most recent spanned node's position. Updated (when `track_pos`) at every spanned node.
    cur_pos: Option<Position>,
    /// @PLN90 item 3 — the max position at which a var is actually WRITTEN (a `Set` target, an
    /// append/insert target, a record-copy target). Unlike `other_max_pos` (any non-reader use,
    /// which counts a read-only pass-to-callee or being another copy's source), this counts only
    /// real mutations — so "the source is mutated AFTER the copy" (⇒ a borrow is unsound ⇒
    /// Forced) is precise, and a read-only survivor stays Avoidable. Only tracked when
    /// `track_pos` (read solely by `survival_class`); `other_max_pos` is left untouched so the
    /// shipped var-buffer elision stays byte-identical.
    mut_max_pos: HashMap<u16, usize>,
    /// @PLN90 item 4 — the position of each var's FIRST definition (`Set`). Compared against a
    /// copy's enclosing-loop entry to tell a source defined OUTSIDE the loop (duplicated every
    /// iteration → unbound) from a per-iteration LOCAL (consumed each pass → a move). Tracked
    /// only when `track_pos`.
    first_def_pos: HashMap<u16, usize>,
    /// @PLN90 item 4 — a stack of enclosing-loop entry positions (the `Value::Loop` node's pos).
    /// A source whose first def is `< loop_entry` existed before the loop (outside); `>=` means
    /// it is defined inside the loop body (per-iteration). Tracked only when `track_pos`.
    loop_entry: Vec<usize>,
    /// Max position at which a var appeared in a NON-reader (write / escape /
    /// pass-to-callee) position — EXCLUDING the benign scope ops (`OpFreeRef` /
    /// `Drop`) and the copy-fill itself. For a source `x`, "all such positions <
    /// copy-fill position" means `x` is only constructed (never mutated) before
    /// the snapshot — the Tier-1 ¬D2 fact the set-based `ineligible` can't give.
    other_max_pos: HashMap<u16, usize>,
    /// Position of each copy var's `OpAppendVector` fill (the snapshot moment).
    copyfill_pos: HashMap<u16, usize>,
    /// Copy vars whose fill sits inside a loop (Tier-1 ineligible).
    copyfill_in_loop: HashSet<u16>,
    /// @PLN90 (bound-vs-unbound survival split) — max position at which a var appeared in
    /// ANY position (reader OR non-reader), i.e. its last use. Unlike `other_max_pos` (which
    /// tracks only non-reader uses) this includes plain reads, so "does the source survive
    /// (a use strictly after the copy site)?" — the move-vs-copy discriminator — can be
    /// answered. See `survival_class`.
    last_use_pos: HashMap<u16, usize>,
    /// @PLN131 Q6.1 — WHERE that last use is, kept in step with `last_use_pos`.
    ///
    /// `last_use_pos` is a traversal index, which answers "does the source survive?" but
    /// cannot answer "survive *where*". A suggestion has to name the line: the difference
    /// between "`src` is unused after here" and "`src` is used again at line 12" is the
    /// difference between a veteran affirming a condition in one second and going hunting
    /// for it. The walker already tracks `cur_pos` for the copy site; this records the same
    /// thing at the USE.
    last_use_loc: HashMap<u16, Option<Position>>,
    /// @PLN90 — field-target appends `OpAppendVector(OpGetField(rec, fld), src)`:
    /// `(base record var, source base var, copy-site-end pos, loop-survives, source location,
    /// source is a projection, the copy node's address)`.
    /// This is the struct/enum-construction copy (`S { f: src }`) and `x.field += src` — the
    /// source is deep-copied into the field, which the var-buffer copy idiom above never sees.
    /// The position (taken AFTER the args are walked) + `loop_survives` (item 4: the source
    /// outlives the enclosing loop) drive the survival split; the location (item 2) is for the
    /// report.
    construct_copy: Vec<(
        Option<u16>,
        Option<u16>,
        usize,
        bool,
        Option<Position>,
        bool,
        usize,
    )>,
    /// @PLN90 — `OpCopyRecord` deep-copies: `(dest base var, SOURCE base var, copy-site-end pos,
    /// loop-survives, source location, source is a projection, the copy node's address, the
    /// destination is a slot of an existing structure rather than a whole variable's fresh store)`. A record copy (`v[i] = e`, a
    /// `?? E{…}` default element,
    /// a struct copy) — not append-based, so the branches above miss it. The same-var no-op
    /// alias is excluded when recorded.
    record_copy: Vec<(
        Option<u16>,
        Option<u16>,
        usize,
        bool,
        Option<Position>,
        bool,
        usize,
        bool,
    )>,
    /// Vars that appeared in a non-reader position (⇒ not borrow-eligible). The
    /// copy-fill `OpAppendVector(v, src.f)` is *excluded* — it is the copy machinery,
    /// not a user mutation of `v`.
    ineligible: HashSet<u16>,
    /// The `Set(v, _)`s of each var: how many (a reassignment is > 1), and whether one hands
    /// it a VALUE — any right-hand side but a null.  A record built in place (`OpDatabase(v)`
    /// and field writes) has none; one that also takes a value got its store from that value
    /// on some path (loft#2148).  One entry per var, so the second question allocates nothing.
    def_count: HashMap<u16, SetDefs>,
    /// The null-producing calls a `Set` may name — the reference null sentinel and the null
    /// conversion — which hand the var no value.
    null_ops: [u32; 2],
    /// Vars allocated a fresh store by `OpDatabase(vdb, …)`.
    database_vars: HashSet<u16>,
    /// For `Set(v, OpGetField(Var(vdb), …))`: the backing buffer `vdb`.
    def_vdb: HashMap<u16, u16>,
    /// Source bases of `OpAppendVector(Var(v), <src>)` (one entry per append).
    append_src: HashMap<u16, Vec<Option<u16>>>,
    /// Source EXPRESSIONS of `OpAppendVector(Var(v), <src>)` — kept for the
    /// elision plan (the field-read to inline in place of `v`'s reads).
    append_expr: HashMap<u16, Vec<Value>>,
}

/// An elidable copy: replace `v`'s reads with `source` and drop the copy idiom
/// (the `vdb` buffer + its alloc/append/free).
#[derive(Clone, Debug)]
pub struct ElidePlan {
    pub var: u16,
    pub vdb: u16,
    pub source: Value,
    /// The base var of `source` (`s` in `v = s.f`) — the owner the borrowers below
    /// must re-point to once `v` is gone.
    pub source_base: u16,
    /// Vars that BORROW `v` (`e = v[i]` / `e = v.fld`, `deps` ∋ `v`). After inlining,
    /// each borrows the live source element, so its dep must be re-pointed
    /// `v → source_base`. Only present (the plan only emitted) when every borrower is
    /// read-only and non-escaping — else the copy is kept (value semantics).
    pub borrowers: Vec<u16>,
}

/// @PLN90 phase B — a construction / record copy that can be lowered as a MOVE (a store transfer)
/// instead of a deep copy: the source is a **dead-after owned local**, so its store transfers into
/// the field/element (@C86's last-use elision — the same rule `ElidePlan` runs for the var-buffer
/// idiom). Produced only under `LOFT_MOVE_ELIDE`. B1.2 computes + dumps it; the lowering that
/// consumes it lands in B1.3+ (no codegen change yet — byte-identical off). Design + captured IR:
/// `doc/claude/plans/90-copy-diagnostics/phase-b-design.md`.
#[derive(Clone, Debug)]
pub struct MovePlan {
    /// The container being built / assigned into (struct rec or vector target); `u16::MAX` if it
    /// has no named var (an anonymous element slot).
    pub container: u16,
    /// The dead-after owned-local source var whose store transfers into the field/element.
    pub source: u16,
    /// Construction (`S { f: src }` / `x.field += src`) vs record (`v[i] = e` / `o.f = src`).
    pub kind: MoveKind,
    /// The copy-site-end position — the lowering (B1.3) keys the transfer + free-suppression here.
    pub copy_end: usize,
    /// The source location, for the B1.2 detection dump.
    pub loc: Option<Position>,
}

/// The copy shape a [`MovePlan`] covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveKind {
    /// `S { f: src }` / `x.field += src` — a field-target append (`construct_copy`).
    Construct,
    /// `v[i] = e` / `o.f = src` — an `OpCopyRecord` (`record_copy`).
    Record,
}

impl Uses {
    /// How many `Set`s define `v`.
    fn defs(&self, v: u16) -> u32 {
        self.def_count.get(&v).map_or(0, |d| d.count)
    }

    /// Is `v` a release through a type's hook — the hook call itself, or a hook behind a guard
    /// whose other arm does nothing (`if OpConvBoolFromRef(x) hook(x) else null`, a hand-off
    /// flag's `if __hoff_x null else hook`, and the record-identity guard a return puts around
    /// either, loft#1628)?  The guard's operands are
    /// the release's own bookkeeping, never a use of the value.
    fn is_hook_release(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Call(d, _) => self.drop_functions.contains(d),
            Value::If(_, t, e) => match (t.unspan(), e.unspan()) {
                (Value::Null, other) | (other, Value::Null) => self.is_hook_release(other),
                _ => false,
            },
            _ => false,
        }
    }

    /// @PLN90 item 3 — record a real WRITE of `base` at `pos` (max). Only tracked when
    /// `track_pos` (read solely by `survival_class`), so the default path is unaffected.
    fn mark_write(&mut self, base: Option<u16>, pos: usize) {
        if self.track_pos
            && let Some(v) = base
        {
            let e = self.mut_max_pos.entry(v).or_insert(0);
            *e = (*e).max(pos);
        }
    }

    /// @PLN90 item 4 — is a copy of `src` at the current site a repeated duplicate of a value
    /// that lives OUTSIDE the enclosing loop (⇒ unbound, one copy per iteration), rather than a
    /// per-iteration local consumed each pass (⇒ a move)? False outside any loop. A source with
    /// no `Set` def (a parameter) is outside by definition.
    fn loop_survives(&self, src: Option<u16>) -> bool {
        if self.loop_depth == 0 {
            return false;
        }
        let Some(&entry) = self.loop_entry.last() else {
            return false;
        };
        match src {
            None => false,
            Some(s) => self.first_def_pos.get(&s).is_none_or(|&d| d < entry),
        }
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn visit(&mut self, node: &Value, ctx: Ctx) {
        let pos = self.pos;
        self.pos += 1;
        // @PLN90 item 2 — breadcrumb the nearest enclosing span position (only when tracking,
        // so the default path pays nothing). A copy op borrows this for its report location.
        if self.track_pos {
            if let Some(p) = node.span_pos() {
                self.cur_pos = Some(*p);
            } else if let Value::Line(n) = node {
                // @PLN90 S5.2 — a bare line marker is a coarse fallback for copies that
                // sit under no span (an inline construct's `OpAppendVector`, an `[]` fold).
                // Empty `file` signals "borrow the caller's source file" (report/warn fill
                // it); a real span later in the same statement overrides this.
                self.cur_pos = Some(Position {
                    file: crate::lexer::no_file(),
                    line: *n,
                    pos: 0,
                });
            }
        }
        // @PLN90 item 3 — record a REAL write of a var at this position, for `mut_max_pos` (the
        // Forced test). Covers every write op (first-arg family + `OpCopyRecord`'s second-arg
        // dest); the `Set` arm below adds reassign targets. Gated inside `mark_write`.
        if let Value::Call(d, args) = node.unspan() {
            if self.write_first_arg.contains(d) {
                self.mark_write(args.first().and_then(|a| base_var(a, self.get_field)), pos);
            } else if *d == self.op_copy_record {
                self.mark_write(args.get(1).and_then(|a| base_var(a, self.get_field)), pos);
            }
        }
        match node.unspan() {
            Value::Var(v) => {
                // @PLN90 — last use in ANY position (the survival discriminator).
                let lu = self.last_use_pos.entry(*v).or_insert(0);
                // @PLN131 Q6.1 — the location moves only when the position does, so the two
                // never disagree about which use they describe.
                if pos >= *lu {
                    self.last_use_loc.insert(*v, self.cur_pos);
                }
                *lu = (*lu).max(pos);
                if ctx != Ctx::ReaderArg {
                    self.ineligible.insert(*v);
                    let e = self.other_max_pos.entry(*v).or_insert(0);
                    *e = (*e).max(pos);
                }
            }
            Value::Yield(inner) => {
                let outer = std::mem::replace(&mut self.in_yield, true);
                self.visit(inner, Ctx::Other);
                self.in_yield = outer;
            }
            // A loop body's back-edge can re-execute a write after a read, so the
            // pre-order position no longer tracks execution order inside it — bump
            // the depth so Tier 1 can refuse copies filled here.
            Value::Loop(b) => {
                self.loop_depth += 1;
                // @PLN90 item 4 — the loop's entry position: a source whose first def is < this
                // lives outside the loop (copied every iteration); >= means a per-iteration local.
                if self.track_pos {
                    self.loop_entry.push(pos);
                }
                for op in &b.operators {
                    self.visit(op, Ctx::Other);
                }
                if self.track_pos {
                    self.loop_entry.pop();
                }
                self.loop_depth -= 1;
            }
            // Scope machinery, not a user mutation: a free of `x` must not
            // count as a use of `x` (placed AFTER the last read it is exactly what we
            // want; the scope pass repositions it post-elision anyway). Visit nothing —
            // recursing would mark the arg `Other`.  Every spelling of a free, not the plain
            // one alone: a `return x` of a loop-body local ends with `OpFreeRefIfDistinct(x,
            // …)`, and read as a later use it turned the move into a copy advice claiming
            // `x` was "still used after this point".  The release through the type's hook is
            // the same machinery — `if OpConvBoolFromRef(x) hook(x) else null`, liveness test
            // included — and the scope pass puts a loop-body local's at the pass end, AFTER a
            // `return x` in the pass in program order although no path reaches both.
            Value::Call(d, _) if self.frees.contains(d) || self.drop_functions.contains(d) => {}
            Value::If(..) if self.is_hook_release(node) => {}
            // `@FR-B-Copy` — a statement whose answer nothing reads (`v.remove(0);`, `take(v);`)
            // writes what it writes with the answer used: only the answer is thrown away.
            Value::Drop(inner) => self.visit(inner, Ctx::ReaderArg),
            Value::Set(v, rhs) => {
                let null_rhs = match rhs.unspan() {
                    Value::Null => true,
                    Value::Call(d, a) => a.is_empty() && self.null_ops.contains(d),
                    _ => false,
                };
                let defs = self.def_count.entry(*v).or_default();
                defs.count += 1;
                defs.valued |= !null_rhs;
                // @PLN90 item 3 — a `Set` writes `v` (its def is before any copy of it; a
                // reassign after a copy is the mutation that forces the copy to be independent).
                self.mark_write(Some(*v), pos);
                // @PLN90 item 4 — remember where `v` was FIRST defined (loop-inside vs -outside).
                if self.track_pos {
                    self.first_def_pos.entry(*v).or_insert(pos);
                }
                // Fresh-buffer def: `v = OpGetField(vdb, 0, _)` where vdb is OpDatabase'd.
                if let Value::Call(d, args) = rhs.unspan()
                    && *d == self.get_field
                    && let Some(Value::Var(vdb)) = args.first().map(Value::unspan)
                {
                    self.def_vdb.insert(*v, *vdb);
                }
                // The def-read is benign for its source; visit it as a read.
                self.visit(rhs, Ctx::ReaderArg);
            }
            Value::Call(d, args) if *d == self.op_append => {
                // `OpAppendVector(target, src, rec_tp)`. (The append target's write is recorded
                // by the general write-mark at the top of `visit`.)
                if let Some(Value::Var(v)) = args.first().map(Value::unspan) {
                    // Copy-fill into a plain local — record the source base; do NOT
                    // mark `v` ineligible (this append IS the copy, not a user write).
                    self.copyfill_pos.insert(*v, pos);
                    if self.loop_depth > 0 {
                        self.copyfill_in_loop.insert(*v);
                    }
                    let src = args.get(1).and_then(|s| base_var(s, self.get_field));
                    self.append_src.entry(*v).or_default().push(src);
                    if let Some(s) = args.get(1) {
                        self.append_expr
                            .entry(*v)
                            .or_default()
                            .push(s.unspan().clone());
                    }
                    for a in &args[1..] {
                        self.visit(a, Ctx::ReaderArg);
                    }
                } else {
                    // Append into a field / non-var target — a real mutation.
                    // @PLN90 — when the target is a struct/enum FIELD
                    // (`OpAppendVector(OpGetField(rec, fld), src)`) the source is
                    // deep-copied into the field: a structure copy the var-buffer idiom
                    // above never records (struct/enum construction `S { f: src }`, or
                    // `x.field += src`). Capture (base record, source base) so the
                    // copy-vs-borrow decision + survival split cover it.
                    let cc = if let Some(Value::Call(d0, _)) = args.first().map(Value::unspan)
                        && *d0 == self.get_field
                    {
                        let rec = args.first().and_then(|t| base_var(t, self.get_field));
                        let src = args.get(1).and_then(|s| base_var(s, self.get_field));
                        Some((rec, src, args.get(1).is_some_and(is_projection_of_var)))
                    } else {
                        None
                    };
                    for a in args {
                        self.visit(a, Ctx::Other);
                    }
                    // Position taken AFTER the args are walked: a use strictly greater is a
                    // use of the source AFTER this copy (⇒ the source survives). The copy op
                    // carries no span, so borrow the nearest enclosing one (item 2). `loop_surv`
                    // (item 4) = the source outlives the enclosing loop (copied every iteration).
                    if let Some((rec, src, projection)) = cc {
                        let loop_surv = self.loop_survives(src);
                        self.construct_copy.push((
                            rec,
                            src,
                            self.pos,
                            loop_surv,
                            self.cur_pos,
                            projection,
                            std::ptr::from_ref(node.unspan()) as usize,
                        ));
                    }
                }
            }
            Value::Call(d, args) if self.projections.contains(d) => {
                // Projection: arg 0 (the base container) is accessed in the INCOMING
                // context — a projection inside a write writes its base; inside a read
                // reads it. The remaining args (an index) are pure reads.
                let mut it = args.iter();
                if let Some(base) = it.next() {
                    self.visit(base, ctx);
                }
                for a in it {
                    self.visit(a, Ctx::ReaderArg);
                }
            }
            Value::Call(d, args) if *d == self.op_copy_record => {
                // @PLN90 — `OpCopyRecord(source, dest, tp)` deep-copies one record: arg 0 is the
                // SOURCE (`data`), arg 1 is the DEST (`to`) — verified against `State::copy_record`
                // (io.rs) and `parser::find_written_vars` (dest = second arg). The survival split
                // classifies the SOURCE's fate, and the row's target/name is the DEST. Skip the
                // same-var no-op alias (`OpCopyRecord(x, x)` — the runtime short-circuits it).
                // The dest's write is recorded by the general write-mark at the top of `visit`.
                let src = args.first().and_then(|a| base_var(a, self.get_field));
                let projection = args.first().is_some_and(is_projection_of_var);
                let dest = args.get(1).and_then(|a| base_var(a, self.get_field));
                let record = !(dest.is_some() && dest == src);
                let c = if self.value_readers.contains(d) {
                    Ctx::ReaderArg
                } else {
                    Ctx::Other
                };
                for a in args {
                    self.visit(a, c);
                }
                // Position AFTER the args: a later use of the source ⇒ it survives. The
                // `OpCopyRecord` carries no span, so borrow the nearest enclosing one. The row's
                // target/name is the DEST; the classified var is the SOURCE (`src`). `loop_surv`
                // (item 4) = the source outlives the enclosing loop (copied every iteration).
                if record && !self.in_yield {
                    let loop_surv = self.loop_survives(src);
                    let into_structure = !matches!(
                        args.get(1).map(Value::unspan),
                        Some(Value::Var(x)) if self.database_vars.contains(x)
                    );
                    self.record_copy.push((
                        dest,
                        src,
                        self.pos,
                        loop_surv,
                        self.cur_pos,
                        projection,
                        std::ptr::from_ref(node.unspan()) as usize,
                        into_structure,
                    ));
                }
            }
            Value::Call(d, args) => {
                if *d == self.op_database
                    && let Some(Value::Var(vdb)) = args.first().map(Value::unspan)
                {
                    self.database_vars.insert(*vdb);
                }
                let c = if self.value_readers.contains(d) {
                    Ctx::ReaderArg
                } else {
                    Ctx::Other
                };
                for a in args {
                    self.visit(a, c);
                }
            }
            other => {
                // Structural nodes (Block, If, Loop, For, Return, Drop, Insert, …):
                // recurse with the conservative default — a `Var` directly under any
                // of these (a return/block tail, a stored value) is a non-reader use,
                // which correctly marks it ineligible.
                other.for_each_child(&mut |c| self.visit(c, Ctx::Other));
            }
        }
    }
}

/// Compute the borrow-vs-copy verdict for every elidable vector-copy binding in
/// `code`, up to `max_tier` (0 = the shipped param-source rule; 1 = also
/// read-only-local sources, ordering-proven). Higher tiers are additive: a tier-1
/// run still emits every tier-0 Borrow.
/// Build + walk the copy/borrow use-facts for one function body. Extracted from `analyze_fn` so the
/// report-only link-safety oracle (`link_safety_of`) reads the SAME facts the shipped elision does,
/// with no second, drifting analysis.
fn collect_uses(code: &Value, data: &Data, survival_on: bool) -> Uses {
    let ops = data.op_sets();
    let mut u = Uses {
        get_field: data.def_nr("OpGetField"),
        op_append: data.def_nr("OpAppendVector"),
        op_database: data.def_nr("OpDatabase"),
        frees: std::sync::Arc::clone(&ops.frees),
        drop_functions: std::sync::Arc::clone(&ops.drop_functions),
        op_copy_record: data.def_nr("OpCopyRecord"),
        projections: std::sync::Arc::clone(&ops.projections),
        value_readers: std::sync::Arc::clone(&ops.value_readers),
        write_first_arg: std::sync::Arc::clone(&ops.write_first_arg),
        ineligible: HashSet::default(),
        def_count: HashMap::default(),
        null_ops: [
            data.def_nr("OpNullRefSentinel"),
            data.def_nr("OpConvRefFromNull"),
        ],
        database_vars: HashSet::default(),
        def_vdb: HashMap::default(),
        append_src: HashMap::default(),
        append_expr: HashMap::default(),
        pos: 0,
        loop_depth: 0,
        in_yield: false,
        track_pos: survival_on,
        cur_pos: None,
        mut_max_pos: HashMap::default(),
        first_def_pos: HashMap::default(),
        loop_entry: Vec::new(),
        other_max_pos: HashMap::default(),
        copyfill_pos: HashMap::default(),
        copyfill_in_loop: HashSet::default(),
        last_use_pos: HashMap::default(),
        last_use_loc: HashMap::default(),
        construct_copy: Vec::new(),
        record_copy: Vec::new(),
    };
    u.visit(code, Ctx::Other);
    // `def_vdb` means "`v` is the handle of a FRESH buffer", and its own doc says *where vdb is
    // OpDatabase'd* — a condition the walk cannot check at insertion, because the `OpDatabase`
    // may not have been visited yet.  Enforce it here, once the whole body has been seen, so the
    // map matches what every consumer reads it as.
    //
    // Without it ANY `v = OpGetField(x, …)` counted as owning a transferable store — including a
    // read of an EXISTING element through a borrow, `hs = p.0` over a `vector<(…)>`.
    // `move_elidable_source`'s last gate is exactly "owns a transferable store", so it admitted
    // `hs`, and `move_rewrite` then dropped the `OpCopyRecord`: sound when the source is
    // CONSTRUCTED (its build ops get retargeted onto the destination), but `hs` has no build ops,
    // so the copy WAS the write and `p.1 = hs` vanished from the IR — silently, on both backends.
    let allocated = std::mem::take(&mut u.database_vars);
    u.def_vdb.retain(|_, vdb| allocated.contains(vdb));
    u.database_vars = allocated;
    u
}

/// @PLN102 transparent-link widening — the per-bind SAFETY predicate (step 2). The single source of
/// truth read by BOTH the report-only oracle (`link_safety_of`) and the codegen widening
/// (`analyze_fn` under `LOFT_LINK_WIDEN`), so the gate-on suite validates exactly what codegen uses.
/// See `link_safety_of` for the invariant + the soundness argument.
fn bind_link_safe(u: &Uses, function: &Function, v: u16, src: Option<u16>) -> bool {
    // A SELF-source (`v += v`, so `append_src[v] = [Some(v)]`) is a self-append, not a copy of a
    // distinct store — a "link" would be `v` borrowing itself, which drops its buffer and leaves it
    // slotless. It is never a link candidate. (The shipped tiers dodge it via `src_is_param` /
    // `src_local_stable` never firing here by default; the widening must exclude it explicitly.)
    if src == Some(v) {
        return false;
    }
    let single_def = u.defs(v) == 1;
    let v_non_escaping = !u.ineligible.contains(&v);
    let source_outlives = src.is_some_and(|s| {
        function.is_argument(s)
            || (u.defs(s) <= 1
                && u.last_use_pos.get(&s).copied().unwrap_or(0)
                    >= u.last_use_pos.get(&v).copied().unwrap_or(0))
    });
    single_def && src.is_some() && v_non_escaping && source_outlives
}

/// @PLN102 transparent-link widening — the per-bind OBSERVABILITY predicate (step 3), ALIAS-AWARE.
/// The single source of truth for both `link_observability_of` and the codegen widening. See
/// `link_observability_of` for the invariant. `false` if the bind has no recorded copy-fill.
fn bind_link_unobservable(u: &Uses, function: &Function, v: u16, src: Option<u16>) -> bool {
    let Some(fill) = u.copyfill_pos.get(&v).copied() else {
        return false;
    };
    let local_readonly = !u.ineligible.contains(&v);
    let n = function.next_var();
    let source_stable = src.is_some_and(|base| {
        let base_stable = u.other_max_pos.get(&base).copied().unwrap_or(0) < fill;
        let aliases_stable = (0..n).filter(|&b| b != v && b != base).all(|b| {
            if function.tp(b).base().depend().contains(&base) {
                u.other_max_pos.get(&b).copied().unwrap_or(0) < fill
            } else {
                true
            }
        });
        base_stable && aliases_stable
    });
    local_readonly && source_stable
}

/// @PLN102 transparent-link widening — build step 2: the REPORT-ONLY safety oracle. For each
/// single-source copy-fill bind `v = <src>.f` it returns `(v, base, safe)`, where `safe` is the
/// conservative "a shared-store LINK would be UAF-safe here" verdict:
///
///   * the source `base`'s store OUTLIVES `v` — a parameter (caller-owned, alive across the frame),
///     or a non-reassigned local whose last use is at/after `v`'s (its store is not reclaimed while
///     `v` is live), AND
///   * `v` does NOT escape (`v ∉ ineligible` — no return / store / pass-to-callee that could outlive
///     `base`).
///
/// SOUND BY CONSERVATISM: last-use ordering under-approximates store lifetime (a store lives to scope
/// exit), and `ineligible` also excludes a mutated local, so this can only MISS a safe link, never
/// invent an unsafe one — it cannot green-light a #415 dangle. Drives no codegen. Pinned by
/// `tests/link_safe_oracle.rs` against the safety matrix.
fn link_safety_of(code: &Value, function: &Function, data: &Data) -> Vec<(u16, Option<u16>, bool)> {
    let u = collect_uses(code, data, false);
    let mut vars: Vec<u16> = u.append_src.keys().copied().collect();
    vars.sort_unstable();
    let mut out = Vec::new();
    for v in vars {
        // Only the single-source copy-fill idiom (a fresh `OpDatabase` buffer filled by one append).
        let fresh_buffer = u
            .def_vdb
            .get(&v)
            .is_some_and(|vdb| u.database_vars.contains(vdb));
        let appends = &u.append_src[&v];
        if !fresh_buffer || appends.len() != 1 {
            continue;
        }
        out.push((v, appends[0], bind_link_safe(&u, function, v, appends[0])));
    }
    out
}

/// `LOFT_DUMP_LINK_SAFE` — emit one `link-safe-dbg:` line per copy-fill bind of every USER function
/// (`STD_SOURCE` skipped — its facts are stable and would flood the dump). Report-only.
pub fn dump_link_safety(data: &Data) {
    if !crate::keys::dump_link_safe() {
        return;
    }
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) || def.source == crate::data::STD_SOURCE {
            continue;
        }
        for (v, base, safe) in link_safety_of(&def_body.code, &def_body.variables, data) {
            let base_name =
                base.map_or("-".to_string(), |b| def_body.variables.name(b).to_string());
            eprintln!(
                "link-safe-dbg: fn={} var={} base={} safe={}",
                def.name,
                def_body.variables.name(v),
                base_name,
                u8::from(safe)
            );
        }
    }
}

/// @PLN102 transparent-link widening — build step 3: the REPORT-ONLY observability oracle. For each
/// single-source copy-fill bind `a = s.v` it returns `(a, base, unobservable)`, where a shared-store
/// LINK is UNOBSERVABLE (copy ≡ link) iff **nothing mutates either side's store after the bind**:
///
///   * the local `a` is not mutated after the bind (`a ∉ ineligible` — the copy-idiom-aware
///     read-only fact), AND
///   * the SOURCE store is not mutated after the bind — `other_max_pos[base] < fill` (no non-reader
///     use of the base after the copy-fill), ALIAS-AWARE: every var whose store aliases the base (its
///     `deps` reference `base` — a sibling `&`-reference, an element view) is ALSO stable after the
///     fill. Without the alias clause, `a = s.v; b = &s.v; b[i]=x; read a` would falsely read
///     unobservable (the write via `b` reaches `s.v`'s store, so a link would reflect it).
///
/// SOUND BY CONSERVATISM: `other_max_pos` counts a pre-bind def too, but the bind's own fill is later,
/// so a stable source reads `< fill`; a set-based over-count only MISSES a link, never invents an
/// observable one. Drives no codegen. Pinned by `tests/link_obs_oracle.rs` against Matrix O.
fn link_observability_of(
    code: &Value,
    function: &Function,
    data: &Data,
) -> Vec<(u16, Option<u16>, bool)> {
    let u = collect_uses(code, data, false);
    let mut vars: Vec<u16> = u.append_src.keys().copied().collect();
    vars.sort_unstable();
    let mut out = Vec::new();
    for a in vars {
        let fresh_buffer = u
            .def_vdb
            .get(&a)
            .is_some_and(|vdb| u.database_vars.contains(vdb));
        let appends = &u.append_src[&a];
        if !fresh_buffer || appends.len() != 1 {
            continue;
        }
        out.push((
            a,
            appends[0],
            bind_link_unobservable(&u, function, a, appends[0]),
        ));
    }
    out
}

/// `LOFT_DUMP_LINK_OBS` — emit one `link-obs-dbg:` line per copy-fill bind of every USER function.
pub fn dump_link_observability(data: &Data) {
    if !crate::keys::dump_link_obs() {
        return;
    }
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) || def.source == crate::data::STD_SOURCE {
            continue;
        }
        for (v, base, unobs) in link_observability_of(&def_body.code, &def_body.variables, data) {
            let base_name =
                base.map_or("-".to_string(), |b| def_body.variables.name(b).to_string());
            eprintln!(
                "link-obs-dbg: fn={} var={} base={} unobs={}",
                def.name,
                def_body.variables.name(v),
                base_name,
                u8::from(unobs)
            );
        }
    }
}

/// `@FR-H-Elide` — can nothing in this function write a store its CALLER holds, by a route the
/// per-variable `written` fact does not name?  A copy `u = p.f` off a parameter elides into a
/// read of `p.f` only where the copy is unobservable (@C86), and `p`'s own name staying unwritten
/// does not prove that: two parameters are never proven apart (`formal/rewrites.md` R-Hold's
/// growth clause — a caller can hand one record twice), a closure writes THROUGH to its capture,
/// a function reference runs code this body cannot see, and a generator lets the caller run
/// between two resumes.  Each made the elided `u` read the new value instead of its copy.
///
/// Answers `false` when the body calls or builds a function reference, yields, or runs a `par`
/// block; when it writes any non-scalar parameter but the hidden buffers (`written` already
/// follows a parameter into a mutating callee); or when it field-writes, or hands to a call, a
/// local whose dep chain reaches a parameter — a view of one (`w = t.inn; w.v[0] = 9`).
fn caller_stores_stable(
    d_nr: u32,
    code: &Value,
    function: &Function,
    data: &Data,
    written: &HashSet<u16>,
) -> bool {
    let mut opaque = false;
    let mut handed: HashSet<u16> = HashSet::default();
    code.walk(&mut |n| match n {
        Value::CallRef(..)
        | Value::FnRef(..)
        | Value::FnRefDnr(_)
        | Value::Yield(_)
        | Value::Parallel(_) => opaque = true,
        Value::Call(d, args) if !data.def(*d).name().starts_with("Op") => {
            for a in args {
                if let Value::Var(v) = a.unspan() {
                    handed.insert(*v);
                }
            }
        }
        _ => {}
    });
    if opaque {
        return false;
    }
    // The hidden buffers by their attribute FLAG, not their name: a local promoted onto the
    // return buffer RENAMES that parameter after itself (`out` rather than `__retbuf`), and a
    // name test then took the frame's own result for a caller's store the body writes.  A
    // caller never hands a buffer that one of its other arguments reaches, so writing it cannot change what a parameter reads.
    let hidden: HashSet<u16> = if d_nr == u32::MAX {
        HashSet::default()
    } else {
        data.def(d_nr)
            .attributes()
            .iter()
            .filter(|a| a.hidden)
            .map(|a| function.var(a.var_name()))
            .filter(|&v| v != u16::MAX)
            .collect()
    };
    let mut field_written = HashSet::default();
    crate::parser::find_field_written_vars(code, data, &mut field_written);
    let reaches_argument = |v: u16| {
        let mut seen: HashSet<u16> = HashSet::default();
        let mut todo = function.tp(v).depend();
        while let Some(d) = todo.pop() {
            if !seen.insert(d) || d >= function.next_var() {
                continue;
            }
            if function.is_argument(d)
                && !function.label(d).starts_with("__")
                && !hidden.contains(&d)
            {
                return true;
            }
            todo.extend(function.tp(d).depend());
        }
        false
    };
    !(0..function.next_var()).any(|v| {
        if function.is_argument(v) {
            !function.label(v).starts_with("__")
                && !hidden.contains(&v)
                && !crate::data::is_scalar(function.tp(v).base())
                && written.contains(&v)
        } else {
            (field_written.contains(&v) || handed.contains(&v)) && reaches_argument(v)
        }
    })
}

fn analyze_fn(
    d_nr: u32,
    code: &Value,
    function: &Function,
    data: &Data,
    max_tier: u8,
) -> (Vec<VerdictRow>, Vec<ElidePlan>, Vec<MovePlan>) {
    analyze_fn_survival(d_nr, code, function, data, max_tier, false)
}

/// [`analyze_fn`] with the survival split forced on.
///
/// `force_survival` exists for the default-on copy notice (@PLN130 F5): `warn_copies` reads
/// `r.survival` to pick the actionable rows, so it needs the split computed even with no env
/// flag set. It must NOT be forced globally — the flag-off path keeps the phase-1
/// classification verbatim, and turning it on for everyone reclassified rows the
/// `use_analysis` tests pin (4 failures, measured).
#[expect(clippy::too_many_lines, reason = "inherited")]
fn analyze_fn_survival(
    d_nr: u32,
    code: &Value,
    function: &Function,
    data: &Data,
    max_tier: u8,
    force_survival: bool,
) -> (Vec<VerdictRow>, Vec<ElidePlan>, Vec<MovePlan>) {
    // @PLN90 — the survival split + its report locations, produced under LOFT_COPY_SURVIVAL
    // (the raw dev dump), the user-facing `--report-copies`, or `force_survival` (the
    // default-on notice). Read once so the walk (`track_pos`) and the classification agree.
    let survival_on = force_survival
        || crate::env_once!(std::env::var_os("LOFT_COPY_SURVIVAL").is_some())
        || crate::keys::report_copies_enabled()
        || crate::keys::warn_copies_enabled();
    let u = collect_uses(code, data, survival_on);

    // The SOURCE-mutation fact (¬D2) is the parser's mature, interprocedural
    // mutation analysis — `find_written_vars` also catches a source handed to a
    // mutating callee, which our intraprocedural walk would miss. (We cannot use it
    // for the LOCAL `v`: `find_written_vars` marks a var written by its own
    // defining `Set`, so every bound local is "written"; `v`'s read-only-ness needs
    // the copy-idiom-aware walk above, which excludes `v`'s def and copy-fill.)
    let written = {
        let mut w = HashSet::default();
        crate::parser::find_written_vars(code, data, function, &mut w, &mut HashMap::default());
        w
    };
    // A parameter's store may still be written by a route `written` does not name.
    let caller_stable = caller_stores_stable(d_nr, code, function, data, &written);

    let mut vars: Vec<u16> = u.append_src.keys().copied().collect();
    vars.sort_unstable();

    let mut rows = Vec::new();
    let mut plans = Vec::new();
    for v in vars {
        let appends = &u.append_src[&v];
        // The copy idiom: v is a fresh OpDatabase buffer, filled by exactly one append.
        let fresh_buffer = u
            .def_vdb
            .get(&v)
            .is_some_and(|vdb| u.database_vars.contains(vdb));
        if !fresh_buffer || appends.len() != 1 {
            // @PLN90 phase 1 — the return-buffer copy. When the single-append target is
            // not a fresh local buffer but IS an argument vector, it is the return buffer
            // (a passed-in buffer the function fills and returns): `fn f(b: Box) -> vector
            // { b.rows }` materialises `b.rows` into `__retbuf`. The var-buffer idiom skips
            // it (the buffer is a param, not an `OpDatabase` local), so emit a Copy row for
            // coverage. Diagnostic only — `continue` below means no `ElidePlan`, so no
            // codegen change (and eliding it would be the P4 borrowed-return).
            if appends.len() == 1 && function.is_argument(v) {
                rows.push(VerdictRow {
                    var_nr: v,
                    var_name: function.name(v).to_string(),
                    source: appends[0].unwrap_or(u16::MAX),
                    verdict: Verdict::Copy,
                    reason: "materialised into the return buffer (field / whole-vector return copy)",
                    // AVOIDABLE: returning a borrowed view of the field is sound (the caller
                    // keeps the subject alive); the copy is here only because the borrowed
                    // return path is not yet correct.
                    class: CopyClass::Avoidable,
                    loc: None,
                    source_last_use: None,
                    survival: false,
                    projection: false,
                    site: 0,
                });
            }
            continue; // not a single-source local copy — not ours to elide
        }
        let src = appends[0];
        let single_def = u.defs(v) == 1;
        let v_readonly = !u.ineligible.contains(&v);
        // A PARAMETER is defined at entry, a definition the def count does not see: its
        // reads ahead of the copy-fill see the caller's value, and rewriting them onto the
        // source would answer the source there (`for … { s += v[i]; v = w }` read `w` on
        // the first turn).  The verdicts below are for a LOCAL, as their own words say.
        let v_is_local = !function.is_argument(v);
        let src_is_param = src.is_some_and(|s| function.is_argument(s));
        let src_unmutated = caller_stable && src.is_some_and(|s| !written.contains(&s));

        // TIER 1 (max_tier >= 1): a read-only LOCAL source. The set-based facts
        // can't prove a local unmutated (its construction looks like a write), so
        // use the ordering fact: the copy-fill is on a straight-line path (not in a
        // loop) AND every non-reader appearance of the source precedes the fill —
        // i.e. the source is only constructed, never mutated/freed, after the
        // snapshot (¬D2), and the inlining itself extends the source's lifetime over
        // v's reads (¬D3). `v` read-only/non-escaping is the same ¬D1 as tier 0.
        let src_local_stable = max_tier >= 1
            && src.is_some_and(|s| !function.is_argument(s))
            && !u.copyfill_in_loop.contains(&v)
            && match (src, u.copyfill_pos.get(&v)) {
                (Some(s), Some(&fill)) => u.other_max_pos.get(&s).copied().unwrap_or(0) < fill,
                _ => false,
            };

        // @PLN90 — the warning bucket. Avoidable = a borrow would be sound, blocked only by
        // analysis conservatism (an unproven read-only local source) — the worklist.
        // Implicit = a literal source is construction, not a copy of existing data (owned by
        // the model — silent). Forced = the result escapes / is reassigned / mutated, or the
        // source is mutated (the value must own its store). `Borrow` is already eliminated.
        let (verdict, reason, class) =
            if single_def && v_is_local && v_readonly && src_is_param && src_unmutated {
                (
                    Verdict::Borrow,
                    "tier0: read-only local, unmutated param source",
                    CopyClass::Eliminated,
                )
            } else if single_def && v_is_local && v_readonly && src_local_stable {
                (
                    Verdict::Borrow,
                    "tier1: read-only local, ordering-proven read-only local source",
                    CopyClass::Eliminated,
                )
            } else if crate::keys::link_widen_enabled()
                && (caller_stable || !src.is_some_and(|s| function.is_argument(s)))
                && bind_link_safe(&u, function, v, src)
                && bind_link_unobservable(&u, function, v, src)
            {
                // @PLN102 build step 4 — the transparent-link WIDENING (gated `LOFT_LINK_WIDEN`). A bind
                // the tiers above leave as a copy is realized as a shared-store link when it is provably
                // SAFE (source outlives the local, no escape) AND UNOBSERVABLE (neither side's store is
                // mutated after the bind, ALIAS-AWARE) — the two oracles proven report-only in steps 2/3.
                // The observable result is unchanged (copy ≡ link here); it just realizes more links. The
                // `ElidePlan` production below runs unchanged, incl. its own borrower-safety gate. Dead
                // when the flag is off ⇒ byte-identical.
                (
                    Verdict::Borrow,
                    "widen: safe + unobservable link (LOFT_LINK_WIDEN)",
                    CopyClass::Eliminated,
                )
            } else if src.is_none() {
                (
                    Verdict::Copy,
                    "source is not a plain var/field (e.g. a literal)",
                    CopyClass::Implicit,
                )
            } else if !single_def {
                (
                    Verdict::Copy,
                    "reassigned (multiple defs)",
                    CopyClass::Forced,
                )
            } else if !v_readonly {
                (Verdict::Copy, "local mutated or escapes", CopyClass::Forced)
            } else if !src_is_param && !src_local_stable {
                (
                    Verdict::Copy,
                    "source not a parameter / not provably read-only local",
                    CopyClass::Avoidable,
                )
            } else {
                (Verdict::Copy, "source mutated", CopyClass::Forced)
            };

        if verdict == Verdict::Borrow
            && let Some(vdb) = u.def_vdb.get(&v)
            && let Some(exprs) = u.append_expr.get(&v)
            && exprs.len() == 1
            && let Some(source_base) = base_var(&exprs[0], u.get_field)
        {
            // Vars that borrow `v` (their `deps` reference it). After `v` is inlined
            // they borrow the live source element, so each must be re-pointed
            // `v → source_base`. We may only do that — and therefore only elide a
            // borrowed `v` — when every borrower is itself read-only and
            // non-escaping (∉ ineligible); otherwise eliding would route the
            // borrower's write/escape onto the live source, so keep the copy.
            // @PLN25 — deps are a lifetime property, agnostic to the `Optional`
            // nullability marker; peel it (`.base()`) so a nullable element
            // borrower (`e = v[i]` typing `Item?` under the DN1 index flip) is
            // still recognised as borrowing `v`. Without the peel its dep is
            // invisible here, so a mutated/escaping borrower is missed and the
            // copy is wrongly elided (the mutation leaks to the source).
            let borrowers: Vec<u16> = (0..function.next_var())
                .filter(|&e| e != v && function.tp(e).base().depend().contains(&v))
                .collect();
            // …and every borrower of a borrower, at any depth: `s = e.inn; s.x = 9` writes the
            // element `e` views as surely as `e.x = 9` does.  Asked of the direct borrowers
            // alone, a write two views deep reached the caller's argument through an elided
            // `xs = b.items` (`(B-View-Base)`: off a plain parameter that bind is a COPY).
            // Only the direct ones are re-pointed; a deeper one keeps its own base.
            let mut reach = borrowers.clone();
            let mut i = 0;
            while i < reach.len() {
                let b = reach[i];
                for e in 0..function.next_var() {
                    if e != v && !reach.contains(&e) && function.tp(e).base().depend().contains(&b)
                    {
                        reach.push(e);
                    }
                }
                i += 1;
            }
            if reach.iter().all(|e| !u.ineligible.contains(e)) {
                plans.push(ElidePlan {
                    var: v,
                    vdb: *vdb,
                    source: exprs[0].clone(),
                    source_base,
                    borrowers,
                });
            }
        }

        rows.push(VerdictRow {
            var_nr: v,
            var_name: function.name(v).to_string(),
            source: src.unwrap_or(u16::MAX),
            verdict,
            reason,
            class,
            loc: None,
            source_last_use: None,
            survival: false,
            projection: false,
            site: 0,
        });
    }

    // @PLN90 phase 1 — construction / field-append copies. A field-target append
    // (`S { f: src }` construction, or `x.field += src`) deep-copies the source into the
    // field, which the var-buffer idiom above does not classify. Emit a Copy row so the
    // copy-vs-borrow decision COVERS the copy. Diagnostic only: always `Copy`, so it never
    // produces an `ElidePlan` (no codegen change). Phase 2 (the bound-vs-unbound survival
    // split, `survival_class`) sorts Implicit/Avoidable/Forced — gated on `LOFT_COPY_SURVIVAL`
    // (`survival_on`, read once at the top of `analyze_fn`).
    for entry in &u.construct_copy {
        let (rec, src, copy_end, loop_surv) = (entry.0, entry.1, entry.2, entry.3);
        // Flag OFF → the original phase-1 classification verbatim (byte-identical). Flag ON →
        // the bound-vs-unbound survival split.
        let (class, reason) = if survival_on {
            survival_class(src, entry.5, true, copy_end, loop_surv, &u, function, data)
        } else {
            (
                CopyClass::Implicit,
                "struct/enum field owns its data (construction/field-append copy)",
            )
        };
        rows.push(VerdictRow {
            var_nr: rec.unwrap_or(u16::MAX),
            var_name: rec.map_or_else(|| "<field>".to_string(), |r| function.name(r).to_string()),
            source: src.unwrap_or(u16::MAX),
            verdict: Verdict::Copy,
            reason,
            class,
            loc: entry.4,
            source_last_use: src.and_then(|s| u.last_use_loc.get(&s).copied().flatten()),
            survival: true,
            projection: entry.5,
            site: entry.6,
        });
    }

    // @PLN90 phase 1 — record deep-copies (`OpCopyRecord`): a `v[i] = e` element-slot set,
    // a `?? E{…}` default element, a struct copy. Not append-based, so the var-buffer /
    // construction / return-buffer paths above never see them. Emit a Copy row so the
    // decision covers the copy. Diagnostic only — never an `ElidePlan`, no codegen change.
    for entry in &u.record_copy {
        let (tgt, src, copy_end, loop_surv) = (entry.0, entry.1, entry.2, entry.3);
        // Flag OFF → the original phase-1 classification verbatim (byte-identical). Flag ON →
        // the bound-vs-unbound survival split.
        let (class, reason) = if survival_on {
            survival_class(
                src, entry.5, entry.7, copy_end, loop_surv, &u, function, data,
            )
        } else {
            (CopyClass::Implicit, "record deep-copy (OpCopyRecord)")
        };
        rows.push(VerdictRow {
            var_nr: tgt.unwrap_or(u16::MAX),
            var_name: tgt.map_or_else(|| "<record>".to_string(), |t| function.name(t).to_string()),
            source: src.unwrap_or(u16::MAX),
            verdict: Verdict::Copy,
            reason,
            class,
            loc: entry.4,
            source_last_use: src.and_then(|s| u.last_use_loc.get(&s).copied().flatten()),
            survival: true,
            projection: entry.5,
            site: entry.6,
        });
    }

    // @PLN90 phase B (B1.2) — the MOVE-elision plans: a construction/record copy whose source is a
    // dead-after owned local can transfer its store into the field/element instead of copying.
    // Gated on `LOFT_MOVE_ELIDE`; empty otherwise (default zero-cost + byte-identical). No lowering
    // consumes these yet — B1.2 only computes + dumps them to prove detection.
    let mut move_plans: Vec<MovePlan> = Vec::new();
    if crate::keys::move_elide_enabled() {
        for entry in &u.construct_copy {
            if entry.5 {
                continue; // a field of a record: nothing to move out of it
            }
            if let Some(s) = move_elidable_source(entry.1, entry.2, entry.3, &u, function) {
                move_plans.push(MovePlan {
                    container: entry.0.unwrap_or(u16::MAX),
                    source: s,
                    kind: MoveKind::Construct,
                    copy_end: entry.2,
                    loc: entry.4,
                });
            }
        }
        for entry in &u.record_copy {
            if entry.5 {
                continue; // a field of a record: nothing to move out of it
            }
            if let Some(s) = move_elidable_source(entry.1, entry.2, entry.3, &u, function) {
                move_plans.push(MovePlan {
                    container: entry.0.unwrap_or(u16::MAX),
                    source: s,
                    kind: MoveKind::Record,
                    copy_end: entry.2,
                    loc: entry.4,
                });
            }
        }
    }
    (rows, plans, move_plans)
}

/// Does duplicating a value of this type allocate?
///
/// A `value struct` (@PLN101) is stored INLINE wherever it lives — a vector element, a record
/// field, a stack slot — so writing one into a container writes its bytes into storage the
/// container already has. Nothing is allocated, and there is no borrow to reach for instead:
/// the destination's storage IS those bytes.
///
/// A plain record — a struct, or a struct-enum and its variants — is inline once it is IN a
/// structure as well: a vector's element and a record's field are slots of the container
/// (`record_new` hands out a vector slot, `@FR-R-FlatCopy` copies a record that owns no heap
/// as its block alone).  So a copy INTO a structure (`into_structure`) writes the source's
/// bytes into a slot that exists whether the source is moved or copied, and a move would write
/// the same bytes: no rewrite makes it cheaper (COPY_DIAGNOSTICS § What remains open, the
/// cheap-copy item).  Copied into a whole variable's FRESH store, the record is a store of its
/// own, which the copy allocates — that keeps its notice.
///
/// **Two facts have to meet, and the storage is only the first.** How the value is STORED does
/// not say what it OWNS. A record may declare a `vector` or a `text` field, and copying that
/// one really does duplicate a store — measured:
/// `a = VH { xs: [1, 2] }; v = [a]; a.xs += [3]` leaves `v[0].xs` at 2 while `a.xs` is 3, which
/// is a deep copy by any reading. So the fields are walked — each variant's, for an enum — and
/// any heap-owning one anywhere beneath answers `false`.
fn copy_allocates_nothing(data: &Data, tp: &Type, into_structure: bool) -> bool {
    fn inline_and_free(data: &Data, tp: &Type, seen: &mut Vec<u32>) -> bool {
        match tp.base() {
            Type::Integer(_)
            | Type::Float
            | Type::Single
            | Type::Boolean
            | Type::Character
            | Type::Null => true,
            // A plain enum is a discriminant.
            Type::Enum(_, false, _) => true,
            Type::Reference(d, _) | Type::Enum(d, true, _) => {
                let d = *d;
                if seen.contains(&d) {
                    // A record cannot contain itself inline, so a cycle here means the types
                    // are still being resolved. Answer the conservative way — a copy that
                    // might allocate keeps its notice.
                    return false;
                }
                seen.push(d);
                let fields_free = |def: u32, seen: &mut Vec<u32>| {
                    (0..data.attributes(def))
                        .all(|a| inline_and_free(data, &data.attr_type(def, a), seen))
                };
                let ok = fields_free(d, seen)
                    && data
                        .children_of(d)
                        .filter(|&c| data.def_type(c) == DefType::EnumValue)
                        .all(|c| fields_free(c, seen));
                seen.pop();
                ok
            }
            _ => false,
        }
    }
    let inline = match tp.base() {
        Type::Reference(d, _) => into_structure || data.is_value_struct(*d),
        Type::Enum(_, true, _) => into_structure,
        _ => false,
    };
    inline && inline_and_free(data, tp, &mut Vec::new())
}

/// @PLN90 — the bound-vs-unbound survival split for a construction / record copy. The
/// silent/indicate line is keyed on the copy's SOURCE FATE, never on the emitting op
/// (COPY_DIAGNOSTICS.md § bound vs unbound):
///
/// - **bound → `Implicit` (silent):** a literal / freshly-built source (nothing pre-existing
///   is duplicated), or a **move** (the source is consumed at the copy — no use strictly
///   after the copy site — so its single backing transfers).
/// - **unbound → indicated:** a still-live source is duplicated into an independent structure.
///   `Avoidable` when the survivor is read-only (a borrow/move would have avoided the copy —
///   the worklist); `Forced` when the source is mutated after the copy (an independent copy is
///   genuinely required). `loop_surv` (item 4): a copy inside a loop whose source is defined
///   OUTSIDE the loop is a duplicate made every iteration → also a survivor (indicated); a
///   per-iteration local source is a move (silent).
///
/// Called only when `LOFT_COPY_SURVIVAL` is set — the flag-OFF path keeps the original
/// phase-1 classification verbatim at the call site, so the default dump stays byte-identical.
#[expect(clippy::too_many_arguments, reason = "one fact per copy-row column")]
fn survival_class(
    src: Option<u16>,
    projection: bool,
    into_structure: bool,
    copy_end: usize,
    loop_surv: bool,
    u: &Uses,
    function: &Function,
    data: &Data,
) -> (CopyClass, &'static str) {
    let Some(s) = src else {
        return (
            CopyClass::Implicit,
            "born-owned: literal / freshly-built source — no live structure duplicated",
        );
    };
    // A FIELD of `s` is copied, so `s`'s fate cannot decide this copy: ending `s`'s life moves
    // nothing out of it (the emitted copy is the same either way), and a field cannot be
    // borrowed into another owner.  Forced as written.
    if projection {
        return (
            CopyClass::Forced,
            "a field of a record is copied — the record keeps its own, so no move can take it",
        );
    }
    // A PARAMETER's store is the caller's, so its fate here cannot decide the copy either: the
    // copy is the same op whether the parameter is read again or not (the move planner below
    // refuses a parameter for the same reason).  Forced as written.
    if function.is_argument(s) {
        return (
            CopyClass::Forced,
            "a parameter is copied — its store is the caller's, so no move can take it",
        );
    }
    // The copy's OWN read of the source is at a position <= copy_end, so a use strictly after
    // loft#1190 — a source that allocates NOTHING when duplicated is `Implicit` whatever its
    // fate.  The `Avoidable` class is the borrow worklist, and there is no borrow to reach for
    // here: an inline value's storage IS the destination's bytes, so `[a, b]` writes them where
    // they belong and a move would save nothing.  Advice that names a rewrite buying zero is
    // what teaches a reader to stop reading the channel.
    if copy_allocates_nothing(data, function.tp(s), into_structure) {
        return (
            CopyClass::Implicit,
            "inline value with no heap part — the copy allocates nothing and no borrow could avoid it",
        );
    }
    // is a genuine later use — the source survives, an independent duplicate now coexists.
    let survives_straight = u.last_use_pos.get(&s).is_some_and(|&p| p > copy_end);
    if !survives_straight && !loop_surv {
        // A move — the source is consumed here (a per-iteration local, in the loop case). Bound,
        // silent for everyone; not a copy to eliminate.
        return (
            CopyClass::Implicit,
            "move: source consumed at the copy — its single backing transfers",
        );
    }
    let (class, reason) = if u.mut_max_pos.get(&s).is_some_and(|&p| p > copy_end) {
        // @PLN90 item 3 — the source is genuinely WRITTEN after the copy (reassigned, appended
        // to, record-copied into): a borrow would let that mutation leak into the copy's owner,
        // so the independent copy is forced. This is precise — unlike the old `other_max_pos`
        // test it does NOT count a read-only pass-to-callee or being another copy's source.
        // (Residual, conservative-toward-Avoidable: a mutating-callee on a single-def LOCAL is
        // not caught → shows Avoidable; the phase-B elision analysis is the real borrow checker
        // and rejects an unsound candidate, so a false-Avoidable is safe for the worklist.)
        (
            CopyClass::Forced,
            "unbound: source survives AND is written after — an independent copy is required",
        )
    } else if loop_surv && !survives_straight {
        // @PLN90 item 4 — a value defined outside the loop, copied every iteration.
        (
            CopyClass::Avoidable,
            "in-loop copy of a value defined outside the loop — duplicated every iteration; a borrow would avoid it",
        )
    } else {
        // A read-only survivor (read, or passed read-only) — the avoidable worklist.
        (
            CopyClass::Avoidable,
            "unbound: source survives read-only — a borrow/move would avoid this copy",
        )
    };
    // @PLN90 item 1 — an INDICATED copy whose SOURCE is a compiler-generated temporary
    // (`_`-prefixed) is not user-actionable: the user never wrote `__ref_N` / `_comp_N`. Route
    // it to `Internal` so the user-facing report excludes it while the developer worklist still
    // counts it (it may be a copy WE can eliminate).
    if function.is_compiler_generated(s) {
        return (
            CopyClass::Internal,
            "compiler-internal source (_-prefixed) — a copy we may eliminate; excluded from the user report",
        );
    }
    (class, reason)
}

/// @PLN90 phase B (B1.2) — is this construction/record copy site a MOVE-elidable one, and if so,
/// which source var transfers? A site is move-elidable iff the source is the phase-A survival
/// **move** (consumed at the copy: not straight-line-surviving, not loop-repeated) AND it meets the
/// elision preconditions: it is a **local** (not a parameter — the caller owns a param's store) that
/// **owns a transferable store** (a vdb-buffered vector `def_vdb`, or a fresh `OpDatabase`'d record
/// `database_vars` — never a view/projection, which owns no store to move). Conservative by design:
/// a false negative just keeps the copy; a false positive would be an unsound move, so the checks
/// only widen with proof. Returns `Some(source)` when elidable.
fn move_elidable_source(
    src: Option<u16>,
    copy_end: usize,
    loop_surv: bool,
    u: &Uses,
    function: &Function,
) -> Option<u16> {
    let s = src?; // a literal source has nothing pre-existing to move
    if function.is_argument(s) {
        return None; // a parameter's store belongs to the caller — not ours to transfer
    }
    // Survival MOVE only: a source that survives (read after) or is copied every loop iteration
    // must keep its COPY (@C86) — never move.
    let survives = u.last_use_pos.get(&s).is_some_and(|&p| p > copy_end);
    if survives || loop_surv {
        return None;
    }
    // Owns a transferable store.  A record built in place transfers only when that build is
    // the store the copy reads: a var that is ALSO handed a value (`x = h.t` then `x = mk()`,
    // whose store is a view or a callee's buffer) has no build to retarget there, and the
    // rewrite would drop the copy with nothing in its place (loft#2148).
    if u.database_vars.contains(&s) && u.def_count.get(&s).is_some_and(|d| d.valued) {
        return None;
    }
    // The vector-copy idiom's handle (`v = OpGetField(__vdb_N, …)`) names a compiler buffer the
    // copy owns.  The same shape over a USER record — `x = h.t`, a view of a field (`(B-View)`)
    // — owns nothing: moving it dropped the copy and stored nothing (loft#2148).
    // `@FR-H-DropOnce` — and the buffer is the vector's ONLY build.  The rewrites retarget
    // every build of `s` onto the destination and drop the one buffer they found: a second
    // bind (`if c { v = [9, 9] }`, `v = mk()`, one per loop pass) would append to the field
    // the first build filled, or leave the field holding the first build.
    if let Some(&vdb) = u.def_vdb.get(&s) {
        let once = !crate::keys::move_one_build_enabled()
            || u.def_count.get(&s).is_some_and(|d| d.count == 1);
        return (once && function.is_compiler_generated(vdb)).then_some(s);
    }
    if u.database_vars.contains(&s) {
        Some(s)
    } else {
        None
    }
}

/// @PLN90 phase B (B1.2) — the move-elidable construction/record copies of function `d_nr` (a
/// dead-after owned-local source whose store can transfer into the field/element). Empty unless
/// `LOFT_MOVE_ELIDE` is set. No lowering consumes these yet; this is the detection the B1.3+
/// lowering will read. See [`MovePlan`] and `phase-b-design.md`.
#[must_use]
pub fn move_plans(data: &Data, d_nr: u32) -> Vec<MovePlan> {
    let def_body = data.body(d_nr);
    analyze_fn(d_nr, &def_body.code, &def_body.variables, data, env_tier()).2
}

/// @PLN90 phase B — dump every move-elidable site when `LOFT_MOVE_ELIDE` is set (the opt-in
/// diagnostic; the rewrite itself is default-on). A no-op otherwise, so the default-on elision does
/// not spew plan lines. The dump is the positive control that detection fires on the dead-source
/// shapes and stays silent on survivors.
pub fn dump_move_plans(data: &Data) {
    if !crate::keys::move_elide_dump_enabled() {
        return;
    }
    let mut total = 0u32;
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) {
            continue;
        }
        for p in analyze_fn(d_nr, &def_body.code, &def_body.variables, data, env_tier()).2 {
            total += 1;
            let at = p
                .loc
                .as_ref()
                .map_or_else(String::new, |l| format!(" at {l}"));
            let container = if p.container == u16::MAX {
                "<slot>".to_string()
            } else {
                def_body.variables.name(p.container).to_string()
            };
            eprintln!(
                "MOVE-PLAN fn={} kind={:?} container={} source={}{}",
                def.name,
                p.kind,
                container,
                def_body.variables.name(p.source),
                at
            );
        }
    }
    eprintln!("MOVE-PLAN total={total}");
}

/// The elision tier selected by the environment: 0 (shipped param-source rule,
/// the default) unless `LOFT_ELIDE_T1` is set, which adds the Tier-1 read-only-
/// local-source verdicts. Higher tiers can attach more flags here as they land.
/// Kept here so every consumer (the rewrite, the dump, the tests' default) reads
/// one source of truth.
#[must_use]
pub fn env_tier() -> u8 {
    // Additive flags — each enabled tier raises the ceiling. Later tiers attach
    // their own flag here (e.g. `LOFT_ELIDE_T2` -> `tier = tier.max(2)`).
    let mut tier = 0;
    if crate::env_once!(std::env::var_os("LOFT_ELIDE_T1").is_some()) {
        tier = tier.max(1);
    }
    tier
}

/// Public, test-facing entry: the verdicts for one function by its def number, at
/// the env-selected tier (Tier 0 unless `LOFT_ELIDE_T1` is set).
#[must_use]
pub fn verdicts_for(data: &Data, d_nr: u32) -> Vec<VerdictRow> {
    verdicts_for_tier(data, d_nr, env_tier())
}

/// Public, test-facing entry: the verdicts for one function at an EXPLICIT tier —
/// lets a test exercise a tier's logic regardless of the environment, so the
/// not-yet-wired tiers stay evaluable in isolation.
#[must_use]
pub fn verdicts_for_tier(data: &Data, d_nr: u32, max_tier: u8) -> Vec<VerdictRow> {
    let def_body = data.body(d_nr);
    analyze_fn(d_nr, &def_body.code, &def_body.variables, data, max_tier).0
}

/// The elision plans (Borrow verdicts) for one function — what the borrow rewrite
/// consumes — at the env-selected tier.
#[must_use]
pub fn elision_plans(d_nr: u32, code: &Value, function: &Function, data: &Data) -> Vec<ElidePlan> {
    analyze_fn(d_nr, code, function, data, env_tier()).1
}

// ============================================================================
// Ownership classification (Owned | Borrowed | Join) — the @PLN85 over-free fact.
//
// The over-free class (a borrowed view escapes into an owned position — return,
// reassign, append — and a free site frees its store while the view is still
// live) is NOT a per-site bug; it is one missing fact RE-DERIVED at ~16 sites.
// The fact: for any value that escapes into an owned position, is its store
//   * Owned     — a freshly minted store the producer owns (free is correct), or
//   * Borrowed  — a view into a store owned elsewhere (must NOT free here), or
//   * Join      — owned on one runtime branch, borrowed on the other (the
//                 `v[i] ?? default` shape) — the decision is runtime-dependent,
//                 so the escape must MATERIALISE the borrow branch to owned.
//
// Crucially the JOIN is the part the flattened return-dep facts
// (`return_adopts_fresh_store` / `returns_borrowed_view`) LOSE: a `fn pick(t,i)
// -> M { t[i] ?? m_none() }` flattens to "borrowed view of t", hiding that the
// `m_none()` arm is owned. So this classifier walks the return EXPRESSION (which
// recovers the `??`/`if-else` join) rather than reading the collapsed dep.
//
// This classification is consumed by DEFAULT-ON codegen: `ownership_of` (below) is
// the one fact every own-vs-borrow site reads instead of re-deriving — interp
// `state/codegen.rs`, native `c/body.rs`, gated `join_own_enabled`. The
// `ownership_*` tests + the @PLN89 differential oracle validate it. Design study:
// `doc/claude/plans/85-store-lifetime-retirement/over-free-class-study.md`
// (§ Three chokepoints).
//
// A var comes to hold a value TWO ways, and both count (loft#704): a `Set` re-binds
// it, and an append/clear FILLS it in place. The fill delivers the var's own buffer
// whatever the source was — the append deep-copies — so it is an Owned alternative,
// and a scan that saw only `Set` read `match e { Filled { items } => { items },
// _ => { [] } }` as a plain Borrowed-of-`e`: the split it exists to name was invisible
// because the `[]` arm defines nothing. See `Defs::filled`.
//
// APPROXIMATIONS (sound by conservatism — a value can only OVER-report Join/Borrowed):
//   * Var resolution is flow-INSENSITIVE — a var classifies as the join of ALL
//     its real (non-`= null`-init) defs across the body, not the def that reaches
//     the point of use. For the over-free shapes (single-def views, owned-then-
//     reassigned slots) this gives the right answer; a genuinely path-split var
//     can only over-report Join, never wrongly report Owned.
//   * A bare PARAMETER used as a value classifies as `Borrowed` (the caller owns
//     it) — including a retbuf param a callee fills in place, which is really
//     owned. Conservative: it can lose an Owned, never invent one. This is why the
//     fill above is an ALTERNATIVE joined with a var's other defs and never the whole
//     answer: a buffer that is only ever filled keeps this reading, because claiming
//     `Owned` for it would license a callee to free the CALLER's buffer.
// ============================================================================

/// The store-ownership of a value at an own-vs-borrow decision site — THE one fact
/// every such site READS instead of re-deriving (the OWNERSHIP_MODEL north star).
/// `Borrowed`/`Join` carry the `base`: the caller-visible var whose store the value
/// aliases — the witness the `Join` runtime guard needs and what distinguishes a
/// borrowed-of-arg value from an owned one. `base` is `u16::MAX` when unresolvable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Own {
    /// A freshly minted store the producer owns (an `OpDatabase`/`OpNewRecord`
    /// buffer, a struct literal, a call whose return adopts a fresh store). Free /
    /// adopt / set the source-free bit is correct.
    Owned,
    /// A view into `base`'s store (a vector-element / field projection, a returned
    /// parameter, or a value that resolves to one). Never free it; to land in an
    /// owned slot, deep-copy.
    Borrowed { base: u16 },
    /// Runtime-dependent: owned on one branch, borrowed-of-`base` on the other (a
    /// `??` / `if-else` whose arms split). The decision is per-execution — adopt iff
    /// the value's store ≠ `base`'s store (the owned branch ran), else materialise.
    Join { base: u16 },
    /// The oracle could not derive an answer — @FR-O-Unknown, @PLN155 phase 2.
    ///
    /// It carries NO base, and that is the definition rather than an omission: the two
    /// shapes that reach it are a `CallRef` whose target the caller cannot resolve and a
    /// callee returning a borrow whose base the caller cannot NAME, so there is nothing to
    /// witness. A reader needing a witness must therefore treat it as "no answer", never as
    /// a `Borrowed` with a missing one.
    ///
    /// ⚠ **It is not a free licence and it is not a refusal.** It exists so that a reader
    /// DECIDES: before it, both shapes answered `Owned` — the one verdict that licenses a
    /// free — and a new reader inherited that by writing `_ =>`. Every reader now disposes of
    /// it explicitly, and today every one of them disposes of it exactly as it disposed of
    /// `Owned`, so introducing it changed no emitted program (IDENTICAL 1412/1412). Changing
    /// what a reader DOES with it is a separate decision per reader, each with its own
    /// measurement; folding that into the same change would spend the byte-identical gate
    /// exactly where it is most needed.
    Unknown,
}

/// Rounds [`Ownership::return_ownership`]'s fixpoint may take before it keeps the
/// conservative reading of a self call.
const FIXPOINT_ROUNDS: usize = 6;

/// What a function's call to ITSELF delivers on the first round of
/// [`Ownership::return_ownership`]'s fixpoint: nothing yet, the join's identity.
///
/// `@FR-F-Ret` — a recursion delivers what one of its other return sites delivers, because
/// a terminating run ends at one of those, so the function's class is the least fixpoint
/// of "join every site, the self call answering the class so far".  Read as the
/// conservative `Borrowed { base: MAX }` instead, the self call joined a `return a` into a
/// `Join` with NO witness, the caller's bind had no store to guard against and adopted, and
/// the free released the caller's own record (`fn mx(a, b, n) -> P { if n == 0 { return a;
/// } if n == 1 { y = b; return y; } mx(a, b, n - 2) }`).  Never returned to a reader: a
/// function whose every site is the self call answers `Unknown`.  Spelled as a borrow of a
/// slot no function has, so the lattice keeps its variants.
const NOT_YET: Own = Own::Borrowed { base: u16::MAX - 1 };

impl Own {
    /// The base var a `Borrowed`/`Join` value aliases, or `None` for `Owned`.
    #[must_use]
    fn base(self) -> Option<u16> {
        match self {
            // `Unknown` has no base BY DEFINITION (see the variant), so it answers `None`
            // exactly as `Owned` does — the question is "which var does this alias", and
            // "no answer" and "it aliases nothing" both mean there is no var to name.
            Own::Owned | Own::Unknown => None,
            Own::Borrowed { base } | Own::Join { base } => Some(base),
        }
    }

    /// The lattice join of two `??`/`if` arms. Two equal borrows of the SAME base
    /// stay `Borrowed`; two borrows of DIFFERENT bases become the base-less
    /// `Borrowed { base: u16::MAX }` (formal/ownership.md § (3), `Borrowed(∅)`), which every
    /// reader copies; any other owned-vs-borrowed split becomes a `Join` witnessed by
    /// whichever arm carries a base.
    #[must_use]
    fn join(self, other: Own) -> Own {
        match (self, other) {
            // A self call that has delivered nothing YET is the join's identity: the round
            // it stands for is counted on the next one (see [`NOT_YET`]).
            (NOT_YET, o) | (o, NOT_YET) => o,
            // An arm the oracle could not derive makes the JOIN underivable: a `Join`'s
            // whole content is the witness its readers compare against, and an arm with no
            // answer cannot supply or refute one.  Absorbing, so it cannot be lost in a
            // reduce over many arms.
            // @PLN155 phase 2 — an underivable arm joins as the `Owned` it used to BE, so
            // introducing the variant changes no lattice result; two underivable arms stay
            // underivable, which loses nothing.  Making `Unknown` ABSORBING is defensible —
            // a `Join`'s whole content is a witness, and an arm with no answer can neither
            // supply nor refute one — but it is a behaviour change (measured: it alone does
            // not move the corpus, yet it would silently widen with every new reader), so it
            // belongs to phase 2b with its own gate.
            (Own::Unknown, Own::Unknown) => Own::Unknown,
            // @PLN155 phase 2b — ABSORBING: a `Join`'s whole content is the witness its
            // readers compare against, and an arm the oracle could not derive can neither
            // supply one nor refute one, so the join has no answer either.
            // Measured INERT on the 1412-file corpus (2026-09-08) — no emit moves — so the
            // absorbing lattice cannot be scored yet.  That is the argument for keeping it
            // behind the switch rather than making it the default on its plausibility: it
            // would widen silently with every new reader, and nothing today would notice.
            (Own::Unknown, _) | (_, Own::Unknown) if crate::keys::own_declines("join") => {
                Own::Unknown
            }
            (Own::Unknown, o) | (o, Own::Unknown) => Own::Owned.join(o),
            (Own::Owned, Own::Owned) => Own::Owned,
            (Own::Borrowed { base: a }, Own::Borrowed { base: b }) if a == b => {
                Own::Borrowed { base: a }
            }
            // Two borrows of DIFFERENT stores are still a borrow — no arm owns anything — of
            // one of several bases, which no single witness names (`if c { return a; } b` read
            // as a `Join` witnessed by `a` would adopt the caller's record on the run that
            // answered `b`).  Every reader copies that on every run.
            (Own::Borrowed { .. }, Own::Borrowed { .. }) => Own::Borrowed { base: u16::MAX },
            _ => Own::Join {
                base: self.base().or_else(|| other.base()).unwrap_or(u16::MAX),
            },
        }
    }
}

/// One owned-slot reassignment (`v = X` where `v` already held a value): the class
/// of the value `v` held BEFORE this assignment and of the new RHS. A `prior =
/// Owned`, `rhs = Join`/`Borrowed` row is the over-free leak shape — the displaced
/// owned store must be freed before `v` takes the borrow (the `local_source` root).
#[derive(Clone, Debug)]
pub struct ReassignSite {
    pub var: u16,
    pub var_name: String,
    pub prior: Own,
    pub rhs: Own,
}

/// The kind of free site the over-free fix acts at — the Gap-A sites the value
/// classification alone does not surface (see `ownership-analysis-gaps.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FreeKind {
    /// `OpCopyRecord(src, _, tp)` with the `0x8000` source-free bit — frees `src`
    /// after copying it into a vector element (the `out += [src]` append idiom,
    /// the `elem_accumulate` chokepoint). A `Borrowed`/`Join` `src` is over-freed.
    AppendSource,
    /// A return-delivery buffer (a heap PARAMETER the fn delivers its result
    /// through) reassigned to a `Borrowed`/`Join` value — the buffer then aliases a
    /// store it does not own, so freeing it over-frees that store (the
    /// `match_return` chokepoint: `_mv_items_1 = OpGetField(e, …)`).
    ParamDeliver,
}

/// A site where the over-free fix must read the carried ownership instead of
/// blindly freeing. Carries the value's class AND (Gap B) the borrow base to
/// materialise from when the borrow is a direct projection in this function.
#[derive(Clone, Debug)]
pub struct FreeSite {
    pub kind: FreeKind,
    /// The freed source var (`AppendSource`) or the buffer param (`ParamDeliver`);
    /// `u16::MAX` when the source is not a plain var.
    pub slot: u16,
    pub slot_name: String,
    /// Ownership of the value the site frees/delivers.
    pub class: Own,
    /// The base var to materialise from when the borrow arm is a DIRECT projection
    /// in this fn (`None` when the borrow comes from a call — materialise = deep
    /// copy the whole returned value — or the value is `Owned`).
    pub base: Option<u16>,
    pub base_name: Option<String>,
}

/// The recursive ownership classifier over the post-lowering `Value` IR. Holds the
/// op-def numbers it keys on and a memoised, recursion-guarded per-function return
/// classification (so an interprocedural `pick(t,i)` call resolves to `pick`'s
/// return class, recovering the `??` join the flattened return dep loses).
struct Ownership<'a> {
    data: &'a Data,
    op_database: u32,
    op_new_record: u32,
    op_copy_record: u32,
    projections: std::sync::Arc<HashSet<u32>>,
    /// Each class this question derived, with the shallowest outer frame a recursion cut
    /// inside its derivation reached (`usize::MAX`: none — the class is the function's own,
    /// whoever asks, and is shared through the span memo).
    ret_memo: HashMap<u32, (Own, usize)>,
    /// The shallowest frame a recursion cut reached since the innermost open derivation began.
    min_cut: usize,
    visiting: HashSet<u32>,
    /// Vars currently being classified — the var-level twin of [`Self::visiting`].
    /// A self-referential default (`c = t[k] ?? c`) makes a var's RHS mention the var
    /// itself, so `classify` recursed forever and overflowed the stack: a SIGSEGV
    /// during COMPILATION, reproducible with `--check` on two lines of valid-looking
    /// source (crawler LOFT-HANDOFF H1).
    visiting_vars: HashSet<u16>,
    /// The functions whose return sites are being classified, innermost last, and the
    /// class each one's self call answers on the current round of the fixpoint
    /// ([`NOT_YET`]).  Only the INNERMOST frame's self call reads it: a back edge to an
    /// outer frame is mutual recursion, where an inner function's class would be memoised
    /// off a provisional answer, and that keeps the conservative one.
    frames: Vec<(u32, Own)>,
    /// The circle of calls [`owns_beside`] asks about: a call by name of one of them answers a
    /// record of its own.
    partners: Option<&'a HashSet<u32>>,
    /// A call was met whose answer nothing is known of, which a join with an owned arm hides.
    doubt: bool,
}

/// The tail (value) expression of a function body, or `None` for a native/`#rust`
/// definition (no loft `Block` body — its flattened return dep is then exact).
fn fn_body_tail(code: &Value) -> Option<&Value> {
    match code.unspan() {
        Value::Block(b) => b.operators.last(),
        _ => None,
    }
}

/// Which definition does a fn-ref variable hold, read off ONE of its defining
/// right-hand sides?
///
/// A fn-ref reaches its variable three ways and only one of them is a bare marker: an
/// explicit `FnRef` / `FnRefDnr` names the target — a CAPTURING lambda assigns a BLOCK
/// (build the closure record, then the ref), so the marker is the block's TAIL — while a
/// NON-capturing lambda is stored as the bare definition number.
///
/// The marker is read from what the right-hand side YIELDS ([`collect_yielded`]), never
/// from the whole tree: the capturing block WRITES each capture into the record before it
/// yields the ref, so a capture that is itself a fn-ref appears there as a second
/// definition number and made every such variable read as naming TWO targets.
/// The same reading covers the bare-integer case, where a capturing block is full of
/// unrelated ints (a type id, a field offset) that are not candidates either.
///
/// `None` = this right-hand side names no target at all.  `Some(u32::MAX)` = it names
/// TWO, which is a different answer and must stay one: a var whose FIRST definition
/// resolves cleanly and whose second is ambiguous has no single callee, and collapsing
/// "ambiguous" into "absent" would let the first definition's answer stand for both.
///
/// One home, because two readers resolve the same question —
/// `scopes::collect_fnref_targets` (whole function, walking every `Set`) and
/// [`Ownership::classify`]'s `CallRef` arm (one var, off the `Defs` table it already
/// built) — and a fn-ref they disagreed about would be lifted by one and adopted by the
/// other.
pub(crate) fn fnref_target_in(rhs: &Value) -> Option<u32> {
    let mut yielded: Vec<&Value> = Vec::new();
    collect_yielded(rhs, &mut yielded);
    let mut found: Option<u32> = None;
    let mut ambiguous = false;
    for inner in &yielded {
        // `collect_yielded` already hands back unspanned nodes, and this peels anyway:
        // `Value::unspan`'s contract is that a site discriminating on specific variants
        // calls it, and a site that is correct only because of what its one caller does
        // is one refactor away from being wrong.
        let d = match inner.unspan() {
            Value::FnRef(d, _, _) => u32::try_from(*d).ok(),
            Value::FnRefDnr(d) => Some(u32::from(*d)),
            _ => None,
        };
        if let Some(d) = d {
            match found {
                Some(prev) if prev != d => ambiguous = true,
                _ => found = Some(d),
            }
        }
    }
    if found.is_none() {
        for inner in &yielded {
            if let Value::Int(d) = inner.unspan() {
                found = u32::try_from(*d).ok();
                break;
            }
        }
    }
    if ambiguous { Some(u32::MAX) } else { found }
}

/// The sub-values a right-hand side can EVALUATE TO — one per path it may take.
///
/// [`fnref_target_in`] reads its markers from here rather than from the whole tree, and the
/// difference is the whole of what a capturing lambda's assignment looks like: it is a BLOCK
/// that mints the closure record, WRITES each capture into it, and then yields the `FnRef`.
/// A capture that is itself a fn-ref is written as an `FnRefDnr` argument of that write, so a
/// tree walk sees a second definition number and reports the variable as naming TWO targets —
/// the answer reserved for a slot two different lambdas were assigned to.  A capture is a
/// payload, not a candidate: only what the right-hand side yields names the target.
///
/// Every branch is yielded, so a fn-ref genuinely chosen between two lambdas
/// (`f = if c { a } else { b }`) still reports the ambiguity that reading is for.
pub(crate) fn collect_yielded<'a>(rhs: &'a Value, out: &mut Vec<&'a Value>) {
    let tail = |ops: &'a [Value]| {
        ops.iter()
            .rev()
            .find(|o| !matches!(o.unspan(), Value::Line(_)))
    };
    match rhs.unspan() {
        Value::Block(bl) => {
            if let Some(last) = tail(&bl.operators) {
                collect_yielded(last, out);
            }
        }
        Value::Insert(ops) => {
            if let Some(last) = tail(ops) {
                collect_yielded(last, out);
            }
        }
        Value::If(_, then, alt) => {
            collect_yielded(then, out);
            collect_yielded(alt, out);
        }
        Value::Return(inner) | Value::Drop(inner) => collect_yielded(inner, out),
        other => out.push(other),
    }
}

/// The target every one of a fn-ref variable's definitions agrees on, or `None`.
///
/// Disagreement is `None` on purpose: a slot two lambdas were assigned to has no single
/// callee, and the ownership of what it returns is then not a static fact.  Callers read
/// `None` as "unresolved" and keep their pre-existing conservative behaviour.
pub(crate) fn fnref_target_of(rhss: &[Value]) -> Option<u32> {
    let mut agreed: Option<u32> = None;
    for r in rhss {
        match (agreed, fnref_target_in(r)) {
            (_, None) => {}
            (None, Some(d)) => agreed = Some(d),
            (Some(prev), Some(d)) if prev == d => {}
            (Some(_), Some(_)) => return None,
        }
    }
    agreed.filter(|d| *d != u32::MAX)
}

/// A function's def facts: every real definition `v = rhs` (in source order,
/// skipping `v = null` declaration sentinels), the vars `OpDatabase` mints a
/// fresh store into (which are Owned even with no `Set`-def — e.g. a retbuf param
/// a `materialized_view_return` fills in place), and the vars some branch FILLS
/// IN PLACE (loft#704).
#[derive(Default)]
pub(crate) struct Defs {
    rhs: HashMap<u16, Vec<Value>>,
    db_vars: HashSet<u16>,
    /// loft#704 — vars a branch fills IN PLACE (`OpClearVector(v)` /
    /// `OpAppendVector(v, …)`) rather than re-binding with a `Set`.
    ///
    /// A var comes to hold a value two ways, and only one of them is a `Set`.  The
    /// append DEEP-COPIES into `v`'s existing store, so a filled branch delivers `v`'s
    /// OWN buffer whatever the source was — an Owned alternative that a `Set`-only scan
    /// cannot see.  `match e { Filled { items } => { items }, _ => { [] } }` has exactly
    /// one of each, and read as a plain Borrowed-of-`e`: the empty arm lowers to
    /// `OpClearVector(retbuf); OpAppendVector(retbuf, …)`, which defines nothing.
    filled: HashSet<u16>,
    /// Vars a raw POINTER WRITE gives a store to: `OpPutRef(v, e)` binds `v` to the store `e`
    /// names and copies nothing, so `v` may be whatever `e` was.  `(R-TailSelf)` rebinds a
    /// parameter so at its jump; read as the pristine parameter, a `return a` after `a ← b`
    /// named only `a`'s argument as its witness, and the caller adopted `b`'s store and freed
    /// it (the swapped argument of the call the jump replaced made it one of several).
    moved: HashMap<u16, Vec<Value>>,
    /// The DEFINITION each fn-ref variable in this body was assigned — what lets
    /// [`Ownership::classify`] resolve a `CallRef` through its callee's return summary,
    /// exactly as it resolves a `Call` through the definition the node names.
    ///
    /// A `CallRef` names a runtime VALUE, not a definition, so the target has to be
    /// recovered from the assignment that put the closure in the variable.  Shared with
    /// the scope pass rather than re-derived (`scopes::collect_fnref_targets`).
    fnref_targets: HashMap<u16, u32>,
    /// The CALLER variables each fn-ref's closure record holds, in capture-slot order — what
    /// lets a return that borrows the hidden `__closure` attribute name a witness at all.
    /// Per fn-ref variable, the closure record's captures as `(field offset, caller var)`,
    /// in offset order — what the closure BUILD's `OpSetDbRef(___clos_N, off, var)` wrote.
    fnref_captures: HashMap<u16, Vec<(i32, u16)>>,
    /// Caller variables assigned at more than one site.  A closure captures the store its
    /// variable held at BUILD time (`L-CapHeap`), so a variable reassigned afterwards no longer
    /// names what the closure hands back and cannot witness for it.
    multi_assigned: HashSet<u16>,
}

/// The ops that establish a var's CONTENTS without re-binding it — see [`Defs::filled`].
struct FillOps {
    database: u32,
    clear_vector: u32,
    append_vector: u32,
    put_ref: u32,
}

impl FillOps {
    fn of(data: &Data) -> Self {
        Self {
            database: data.def_nr("OpDatabase"),
            clear_vector: data.def_nr("OpClearVector"),
            append_vector: data.def_nr("OpAppendVector"),
            put_ref: data.def_nr("OpPutRef"),
        }
    }
}

/// Every variable `node` MINTS a fresh store into (an `OpDatabase` destination).
///
/// The ownership marker in dep form: `[]` lowers to `OpDatabase(__vdb_N, …)` and the
/// value then types as a dep on `__vdb_N`, which says *I own this store* — the opposite
/// of the borrow a dep normally records. A branch join has to tell the two apart before
/// it can union its arms' deps (loft#978, `Parser::arm_join_type`), and this answers it
/// from the SAME walk the ownership classifier reads, so the two cannot drift.
#[must_use]
pub(crate) fn minted_vars(data: &Data, node: &Value) -> HashSet<u16> {
    let mut out = Defs::default();
    collect_defs(node, &FillOps::of(data), &mut out);
    out.db_vars
}

fn collect_defs(node: &Value, ops: &FillOps, out: &mut Defs) {
    match node.unspan() {
        Value::Set(v, rhs) => {
            if !matches!(rhs.unspan(), Value::Null) {
                out.rhs.entry(*v).or_default().push(rhs.unspan().clone());
            }
            collect_defs(rhs, ops, out);
        }
        Value::Call(d, args) if *d == ops.database => {
            if let Some(Value::Var(v)) = args.first().map(Value::unspan) {
                out.db_vars.insert(*v);
            }
            for a in args {
                collect_defs(a, ops, out);
            }
        }
        Value::Call(d, args) if *d == ops.clear_vector || *d == ops.append_vector => {
            if let Some(Value::Var(v)) = args.first().map(Value::unspan) {
                out.filled.insert(*v);
            }
            for a in args {
                collect_defs(a, ops, out);
            }
        }
        // A pointer write is a definition too ([`Defs::moved`]): the second spelling of
        // "`v` comes to name a store", beside `Set`.
        Value::Call(d, args) if *d == ops.put_ref => {
            if let [dst, rhs] = args.as_slice()
                && let Value::Var(v) = dst.unspan()
                && !matches!(rhs.unspan(), Value::Null)
            {
                out.moved.entry(*v).or_default().push(rhs.unspan().clone());
            }
            for a in args {
                collect_defs(a, ops, out);
            }
        }
        other => other.for_each_child(&mut |c| collect_defs(c, ops, out)),
    }
}

/// Collect the over-free candidate sites in `node` (recursively):
/// - `appends`: the `src` of each `OpCopyRecord(src, _, tp)` whose `tp` carries the
///   `0x8000` source-free bit (the `out += [src]` element-append free).
/// - `delivers`: each `(param, rhs)` of a `Set` to a HEAP parameter (a
///   return-delivery buffer reassigned — the `match_return` aliasing site).
fn collect_free_candidates(
    node: &Value,
    op_copy_record: u32,
    func: &Function,
    appends: &mut Vec<Value>,
    delivers: &mut Vec<(u16, Value)>,
) {
    match node.unspan() {
        Value::Call(d, args) if *d == op_copy_record => {
            if args.len() >= 3
                && let Value::Int(tp) = args[2].unspan()
                && tp & 0x8000 != 0
            {
                appends.push(args[0].unspan().clone());
            }
            for a in args {
                collect_free_candidates(a, op_copy_record, func, appends, delivers);
            }
        }
        Value::Set(v, rhs) => {
            if func.is_argument(*v)
                && func.tp(*v).heap_dep().is_some()
                && !matches!(rhs.unspan(), Value::Null)
            {
                delivers.push((*v, rhs.unspan().clone()));
            }
            collect_free_candidates(rhs, op_copy_record, func, appends, delivers);
        }
        other => other.for_each_child(&mut |c| {
            collect_free_candidates(c, op_copy_record, func, appends, delivers)
        }),
    }
}

impl<'a> Ownership<'a> {
    fn new(data: &'a Data) -> Self {
        Ownership {
            data,
            op_database: data.def_nr("OpDatabase"),
            op_new_record: data.def_nr("OpNewRecord"),
            op_copy_record: data.def_nr("OpCopyRecord"),
            projections: std::sync::Arc::clone(&data.op_sets().projections),
            ret_memo: HashMap::default(),
            min_cut: usize::MAX,
            visiting: HashSet::default(),
            visiting_vars: HashSet::default(),
            frames: Vec::new(),
            partners: None,
            doubt: false,
        }
    }

    /// The ownership class of the value `d_nr` returns. For a loft-body function it
    /// classifies the return EXPRESSION (recovering a `??` join); for a native
    /// definition it falls back to the flattened canonical fact.
    fn return_ownership(&mut self, d_nr: u32) -> Own {
        self.data.trace_row_read(d_nr, "code", "return_ownership");
        if let Some(c) = pinned_class(self.data, d_nr) {
            return c;
        }
        if let Some(&(c, cut)) = self.ret_memo.get(&d_nr) {
            // A class derived under a cut to a frame of ANOTHER path: whatever reads it now
            // depends on who asked, so it is not shared either.
            if cut != usize::MAX {
                self.min_cut = 0;
            }
            return c;
        }
        if let Some(c) = span_return_class(self.data, d_nr) {
            self.ret_memo.insert(d_nr, (c, usize::MAX));
            return c;
        }
        let def = self.data.def(d_nr);
        let def_body = self.data.body(d_nr);
        if def.returned_ref {
            // `@FR-B-RefType-Return` — a `-> &T` function always borrows from its single place
            // parameter (never mints an owned store), even when its lowered exit uses `OpVarRef`,
            // `OpGetStackRef`, or `OpSlotTag`.
            let attrs = def.attributes();
            let base = if def.returned_ref_param == u16::MAX {
                def.returned()
                    .depend()
                    .iter()
                    .find(|&&a| (a as usize) < attrs.len() && !attrs[a as usize].hidden)
                    .map_or(u16::MAX, |&a| a)
            } else {
                def.returned_ref_param
            };
            let c = Own::Borrowed { base };
            self.ret_memo.insert(d_nr, (c, usize::MAX));
            span_put_return_class(self.data, d_nr, c);
            return c;
        }
        // @PLN249 B10 — a function placed from its header answers what its body answered
        // where it was compiled: a caller's lowering is the whole build's.
        if let Some(&(kind, base, _)) = self.data.returns_elsewhere.get(&d_nr) {
            let c = own_of_code(kind, base);
            self.ret_memo.insert(d_nr, (c, usize::MAX));
            return c;
        }
        // `@FR-O-Move` — a tail local that walks one parameter answers that parameter's borrow,
        // as the parser decided on the same verdict; on the parser's bodies its binds are still
        // the copies the walk clause turns into views later in the scope pass.
        if let Some(base) = crate::copy_view::walks_into_return(self.data, d_nr) {
            let c = Own::Borrowed { base };
            self.ret_memo.insert(d_nr, (c, usize::MAX));
            span_put_return_class(self.data, d_nr, c);
            return c;
        }
        let tail = fn_body_tail(&def_body.code);
        // No loft body (native op / `#rust` stdlib): no intraprocedural join to
        // recover — the flattened canonical fact is exact. Its base is the first
        // VISIBLE param the return dep names (in this callee's own var space).
        if tail.is_none() || !matches!(def.def_type, DefType::Function) {
            let attrs = def.attributes();
            let c = if def.returns_borrowed_view() {
                let base = def
                    .returned()
                    .depend()
                    .iter()
                    .find(|&&a| (a as usize) < attrs.len() && !attrs[a as usize].hidden)
                    .map_or(u16::MAX, |&a| a);
                Own::Borrowed { base }
            } else {
                Own::Owned
            };
            self.ret_memo.insert(d_nr, (c, usize::MAX));
            span_put_return_class(self.data, d_nr, c);
            return c;
        }
        if self.visiting.contains(&d_nr) {
            // The frame the cut reaches: the class of every derivation opened ABOVE it now
            // depends on this question's path, and is kept out of the span memo.
            let at = self
                .frames
                .iter()
                .rposition(|&(f, _)| f == d_nr)
                .unwrap_or(0);
            self.min_cut = self.min_cut.min(at);
            // Recursion back-edge.  A call to the function being classified answers the
            // class its sites have reached so far ([`NOT_YET`]); one to an OUTER frame is
            // mutual recursion and stays conservatively Borrowed (never assume a self-
            // referential return is freshly owned), base unresolved.  Not memoised —
            // the enclosing frame computes and caches the real class.
            return match self.frames.last() {
                Some(&(f, so_far)) if f == d_nr => so_far,
                _ => Own::Borrowed { base: u16::MAX },
            };
        }
        // The least fixpoint over the self call: each round joins every site with the self
        // call answering the previous round's class.  The lattice is a few levels high, so
        // it settles in two or three; one that has not by the cap keeps the conservative
        // reading of the back edge.
        let depth = self.frames.len();
        let outer_cut = std::mem::replace(&mut self.min_cut, usize::MAX);
        let mut so_far = NOT_YET;
        let mut class = None;
        for _ in 0..FIXPOINT_ROUNDS {
            let next = self.return_ownership_round(d_nr, so_far);
            if next == so_far {
                class = Some(next);
                break;
            }
            so_far = next;
        }
        let class = match class {
            Some(NOT_YET) => Own::Unknown,
            Some(c) => c,
            None => self.return_ownership_round(d_nr, Own::Borrowed { base: u16::MAX }),
        };
        // Cuts at this function's own frame or deeper are its own recursion: a question
        // asked about it alone meets them too.  One above it is the asker's.
        let own = self.min_cut >= depth;
        self.ret_memo
            .insert(d_nr, (class, if own { usize::MAX } else { self.min_cut }));
        if own {
            span_put_return_class(self.data, d_nr, class);
        }
        self.min_cut = outer_cut.min(self.min_cut);
        class
    }

    /// One round of [`Self::return_ownership`]: the join of every site `d_nr` delivers from,
    /// its calls to itself answering `so_far`.
    fn return_ownership_round(&mut self, d_nr: u32, so_far: Own) -> Own {
        let def_body = self.data.body(d_nr);
        let Some(tail) = fn_body_tail(&def_body.code) else {
            return Own::Unknown;
        };
        self.visiting.insert(d_nr);
        self.frames.push((d_nr, so_far));
        let defs = span_round_defs(self.data, d_nr).unwrap_or_else(|| {
            let mut defs = Defs::default();
            collect_defs(&def_body.code, &FillOps::of(self.data), &mut defs);
            std::sync::Arc::new(defs)
        });
        // @FR-O-Oracle — the answer must be a function of the VALUE, never of who asked.
        // The in-flight var set belongs to the function whose body is being walked: a slot
        // number names a variable within ONE function's variable space, so the caller's set
        // says nothing here and must not cross the boundary.  A caller's `__ncc_3` and a
        // callee's `__ret_1` are both var 3, and a set that travels reads the callee's own
        // temp as self-referential — `Borrowed { base: MAX }` for an arm that borrows
        // nothing, which every witness-gated free downstream then declines on.
        // The FUNCTION-level guard above is the one that stops genuine recursion; this
        // scoping does not weaken it.
        let outer_vars = std::mem::take(&mut self.visiting_vars);
        // A `Loop` in tail position is no value: a body that ends in one — `(R-TailSelf)`'s
        // frame loop, whose only exits are the `return`s inside it — delivers through those
        // returns alone, so the tail contributes the bottom and the join below is the class.
        // Read as a value, the loop classified as owned, the caller adopted the parameter a
        // `return a` inside it handed back, and freed the caller's own record.
        let class = if matches!(tail.unspan(), Value::Loop(_)) {
            NOT_YET
        } else {
            self.classify(tail, &def_body.variables, &defs)
        };
        // `@FR-F-Ret` — every early `return` delivers as the tail does, so the
        // function's return is the JOIN of all of them: `if c { return p; } F { … }` hands back
        // its parameter on one path and a fresh value on the other, and read off the tail alone
        // it was owned, the caller adopted the parameter's store, and its free released the
        // caller's own record.  Joined, the bind copies the borrowed arm (`OpBindOrCopy`).
        let early = self.early_return_values(d_nr);
        let class = self
            .classify_sites(&early, d_nr, &defs)
            .into_iter()
            .fold(class, |a, b| self.join_answers(a, b, &def_body.variables));
        self.visiting_vars = outer_vars;
        self.frames.pop();
        self.visiting.remove(&d_nr);
        // No site at all — a void body ending in a loop answers nothing; `Owned` is what the
        // fallback read for that tail before, and no caller asks after a void result.
        if class == NOT_YET { Own::Owned } else { class }
    }

    /// [`Own::join`] of two arms of `func`.  In the class of a function's return (a frame is open)
    /// a `Join` is witnessed by a parameter where an arm names one: the caller has no other name of
    /// the function's.  Read as `ident(V { … })`'s own buffer beside a returned `p`, the caller
    /// adopted `p`'s record and released it again (loft#3546).  The return buffer, under a local's
    /// name or its own, is no such parameter.
    fn join_answers(&self, a: Own, b: Own, func: &Function) -> Own {
        let Some(&(d_nr, _)) = self.frames.last() else {
            return a.join(b);
        };
        let def = self.data.def(d_nr);
        let hidden = |v: u16| {
            let slot = def.attr_names.get(func.name(v));
            slot.is_some_and(|&at| def.attributes()[at].hidden)
        };
        let is_param = |o: Own| {
            o.base()
                .is_some_and(|v| v < func.count() && func.is_argument(v) && !hidden(v))
        };
        match a.join(b) {
            Own::Join { base } if !is_param(Own::Join { base }) => {
                let named = [a, b].into_iter().find(|&o| o != NOT_YET && is_param(o));
                Own::Join {
                    base: named.and_then(Own::base).unwrap_or(base),
                }
            }
            joined => joined,
        }
    }

    /// Every EARLY `return <e>` in the body of `d_nr`, classified the way
    /// [`Self::return_ownership`] classifies the tail.
    ///
    /// The tail is one delivery site among several: a function returns from wherever a
    /// `return` stands, and each site hands the caller a value of its own ownership.  A
    /// predicate that reads only the tail (`fn f(c) -> text { if c { return mk() } "x" }`)
    /// answers for the literal and never sees the owned call — which is how such a
    /// function stayed unbuffered and orphaned one String per early return (loft#1338).
    /// Not memoised: the tail's class is what callers consult and cache; this is asked
    /// once, by the orphan predicate, for the function's own delivery.
    fn early_return_ownerships(&mut self, d_nr: u32) -> Vec<Own> {
        let def = self.data.def(d_nr);
        let def_body = self.data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) || fn_body_tail(&def_body.code).is_none() {
            return Vec::new();
        }
        // A null arm returns a SENTINEL, not a buffer: `return null` in a `-> text?`
        // function lowers to `OpConvTextFromNull()`, a constant Str with nothing behind
        // it to orphan, and reading it as owned text would hand a buffer to a function
        // whose real tail forwards a borrow (`text_src(i, tag) { if i == 0 { return
        // null } return tag }`), which is the promotion the framework's own verdict
        // declines.
        let returned = self.early_return_values(d_nr);
        if returned.is_empty() || self.visiting.contains(&d_nr) {
            return Vec::new();
        }
        // A self call among them answers the function's converged class — asked first,
        // because the frame below would otherwise read as that class's own back edge.
        let so_far = self.return_ownership(d_nr);
        let mut defs = Defs::default();
        collect_defs(&def_body.code, &FillOps::of(self.data), &mut defs);
        self.visiting.insert(d_nr);
        self.frames.push((d_nr, so_far));
        let outer_vars = std::mem::take(&mut self.visiting_vars);
        let classes = self.classify_sites(&returned, d_nr, &defs);
        self.visiting_vars = outer_vars;
        self.frames.pop();
        self.visiting.remove(&d_nr);
        classes
    }

    /// The early `return <e>` values of `d_nr` that deliver a store — a null sentinel
    /// delivers none (see [`Self::early_return_ownerships`]).
    fn early_return_values(&self, d_nr: u32) -> Vec<Value> {
        let null_text = self.data.def_nr("OpConvTextFromNull");
        let mut returned: Vec<Value> = Vec::new();
        self.data.body(d_nr).code.walk(&mut |v| {
            if let Value::Return(inner) = v
                && !matches!(inner.unspan(), Value::Null)
                && !matches!(inner.unspan(), Value::Call(d, args) if *d == null_text && args.is_empty())
            {
                returned.push((**inner).clone());
            }
        });
        returned
    }

    /// Classify each of `sites` in `d_nr`'s variable space, each with a fresh in-flight
    /// var set (a site is its own expression, not a definition of another).
    fn classify_sites(&mut self, sites: &[Value], d_nr: u32, defs: &Defs) -> Vec<Own> {
        let def_body = self.data.body(d_nr);
        sites
            .iter()
            .map(|e| {
                self.visiting_vars.clear();
                self.classify(e, &def_body.variables, defs)
            })
            .collect()
    }

    /// Classify a value expression within `func` (using `defs` to resolve local
    /// vars to their defining RHS). The recursive core of the analysis.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn classify(&mut self, node: &Value, func: &Function, defs: &Defs) -> Own {
        match node.unspan() {
            Value::Var(v) if !self.visiting_vars.insert(*v) => {
                // Recursion back-edge: this var appears in its OWN definition, as in
                // `c = t[k] ?? c`.  Mirrors the function-level guard below — return
                // conservatively rather than recursing.  `Borrowed { base: MAX }`
                // (never "freshly owned") joins with the real arm to `Join`, the
                // owned-vs-borrowed split the reassign check already treats as the
                // risky shape; the alternative was an unbounded recursion that took
                // the compiler down with it.
                Own::Borrowed { base: u16::MAX }
            }
            Value::Var(v) => {
                // A var `OpDatabase` MINTED a store into owns that store — and it owns
                // exactly that.  Where a `Set` also defines it, the var's class is the JOIN
                // of the mint with those definitions, in which a bare-`Var` right-hand side
                // is a COPY into the minted store (@FR-B-Copy: a whole-value bind is
                // independent of its source, and the mint IS the copy's store) and so
                // Owned, while a call or a projection is whatever the oracle says of it.
                // Reading the mint ALONE — "Owned regardless of any other def" — called a
                // local minted once and then rebound to a call that may hand back its own
                // argument (`c = M {…}; c = cond(c, 3)`) or to a capture read `Owned`, the
                // one verdict that licenses a free, where the flow-sensitive shadow read
                // `Join`/`Borrowed`; the two derivations' disagreement on 1017b/1326/1331 was
                // that shortcut, not the shadow (@FR-O-Oracle).
                let minted = defs.db_vars.contains(v);
                // A definition that binds NO STORE — `x = null` — says nothing about what
                // `x` may own on its other definitions and is left out of the join, exactly
                // as a null arm is in the `If` arm below; a var with only such definitions
                // owns nothing anyone could mis-free.
                let class = match defs.rhs.get(v) {
                    Some(rhss) if rhss.iter().any(|r| !holds_no_store(self.data, r)) => {
                        let bound = rhss
                            .iter()
                            .filter(|r| !holds_no_store(self.data, r))
                            .map(|r| {
                                // A bare-`Var` bind the emitters COPY is the local's own store
                                // (@FR-B-Copy): `record_copy_source` is the one predicate both
                                // backends copy on, at the first bind and the rebind alike.
                                // Read as the source's borrow, a generic instance's `y: T = b;
                                // return y` was a borrow of `b`, never lifted, and the copy the
                                // bind had made leaked once per inline call.
                                let copied = matches!(r.unspan(), Value::Var(src)
                                    if bind_copies(self.data, func, *v, *src));
                                if (minted && matches!(r.unspan(), Value::Var(_))) || copied {
                                    Own::Owned
                                } else {
                                    self.classify(r, func, defs)
                                }
                            })
                            .reduce(Own::join)
                            .unwrap_or(Own::Owned);
                        // loft#704 — a branch that FILLS `v` in place rather than
                        // re-binding it delivers `v`'s own buffer (the append deep-
                        // copies), so it is an Owned alternative to the bound ones.
                        // Without it a `match` whose borrowed arm re-binds and whose
                        // `[]` arm fills read as a plain Borrowed, losing the very
                        // split `Join` exists to name.
                        //
                        // Only where there IS something to join with.  A var with no
                        // `Set` at all is the retbuf-param shape the approximation
                        // above deliberately calls `Borrowed`: it is really owned, but
                        // saying so would tell a callee it may free the CALLER's
                        // buffer.  This adds an alternative; it never replaces that.
                        if defs.filled.contains(v) || minted {
                            bound.join(Own::Owned)
                        } else {
                            bound
                        }
                    }
                    // No local def: a store the function minted in place with no `Set` at
                    // all (the retbuf a `materialized_view_return` fills — a parameter, but
                    // this function's own store), else a parameter (the caller owns it ⇒
                    // Borrowed of itself) or an uninitialised local (Owned — nothing to
                    // mis-free).
                    _ => {
                        if minted {
                            Own::Owned
                        } else if func.is_argument(*v) {
                            Own::Borrowed { base: *v }
                        } else if defs.moved.contains_key(v) {
                            // Given a store only by the pointer writes joined below: nothing
                            // of its own.
                            NOT_YET
                        } else {
                            Own::Owned
                        }
                    }
                };
                // Every store a pointer write gave `v` ([`Defs::moved`]) is one `v` may hold:
                // its class is the join with each — a parameter rebound at `(R-TailSelf)`'s
                // jump is one of several caller stores, as the swapped argument of the call
                // it replaced made it.
                let class = match defs.moved.get(v) {
                    Some(moved) => moved
                        .iter()
                        .filter(|m| !holds_no_store(self.data, m))
                        .map(|m| self.classify(m, func, defs))
                        .fold(class, Own::join),
                    None => class,
                };
                self.visiting_vars.remove(v);
                if class == NOT_YET { Own::Owned } else { class }
            }
            Value::Call(d, args) => {
                if *d == self.op_database || *d == self.op_new_record {
                    Own::Owned
                } else if self.projections.contains(d) {
                    // A projection (`OpGetField`/`OpGetVector*`/`OpGetDbRef`) is a
                    // view into its base container (arg 0), rooted at a var.
                    match self.borrow_base(node, func, defs) {
                        Some(base) => Own::Borrowed { base },
                        None => Own::Owned,
                    }
                } else if args.len() == 1 && self.data.def(*d).name() == "OpSlotTag" {
                    // Structural, like the two arms above: each is listed in
                    // `classifies_structurally`, which the flow-sensitive oracle reads.
                    if holds_no_store(self.data, &args[0]) {
                        Own::Owned
                    } else {
                        self.classify(&args[0], func, defs)
                    }
                } else {
                    self.call_ownership(*d, args, func, defs)
                }
            }
            // `??` / `if-else` lowers to `If`: the join of its two arms.  An arm that holds
            // NO STORE — a `null`, the reference null sentinel — is the join's identity, not
            // an owned value: `if <present> { <projection> } else { null }` (the tag read of
            // a nullable slot, `Parser::emit_nullable_slot_read`) views exactly what its
            // present arm views, and calling the pair a `Join` made a rebind release the
            // container's store as if the local had owned it.
            Value::If(_, then, els) => {
                let seen = through_null_arm(self.data, node);
                if matches!(seen.unspan(), Value::If(_, _, _)) {
                    let (then, els) = (
                        self.classify(then, func, defs),
                        self.classify(els, func, defs),
                    );
                    self.join_answers(then, els, func)
                } else {
                    self.classify(seen, func, defs)
                }
            }
            // `@FR-B-RefType-Return` — a `place_ref_call` block evaluates as its underlying call.
            Value::Block(_) if Value::place_ref_call_inner(node).is_some() => {
                self.classify(Value::place_ref_call_inner(node).unwrap(), func, defs)
            }
            // A block's value is its tail before trailing scope-exit releases and line markers
            // (`scalar_match` ends with `OpFreeRef(___arm_call_N)` after the arm `if`).
            Value::Block(b) => b
                .operators
                .iter()
                .rev()
                .find(|o| {
                    !matches!(o.unspan(), Value::Line(_))
                        && !crate::op_sets::is_release_statement(self.data, o)
                })
                .map_or(Own::Owned, |t| self.classify(t, func, defs)),
            Value::Insert(ops) => ops
                .last()
                .map_or(Own::Owned, |t| self.classify(t, func, defs)),
            Value::Return(v) => self.classify(v, func, defs),
            // `@FR-B-View` — a heap member read out of a tuple (`a = t.0`) is a VIEW of the
            // tuple's member, exactly as a struct field read is; a scalar member is a value.
            // A read off a work temp holding a bare copy of another tuple local (the
            // destructure's `T1.4` temp) views THAT local's member: the temp copies the
            // tuple's words, and a heap member's word is the handle.  Without this arm the
            // read fell to the fallback and was called `Owned`, so the dead-store lint
            // warned that a write through the view was lost — while both backends landed it.
            Value::TupleGet(base, i) => {
                let heap = matches!(func.tp(*base), crate::data::Type::Tuple(elems)
                    if elems.get(*i as usize).is_some_and(crate::data::is_dbref));
                if !heap {
                    return Own::Owned;
                }
                let mut b = *base;
                if let Some(rhss) = defs.rhs.get(&b)
                    && let [only] = rhss.as_slice()
                    && let Value::Var(x) = only.unspan()
                    && matches!(func.tp(*x), crate::data::Type::Tuple(_))
                {
                    b = *x;
                }
                Own::Borrowed { base: b }
            }
            // @FR-O-Oracle — a call resolves through the callee's return summary, and a
            // call has TWO spellings.  `Value::Call` names its definition; a `CallRef`
            // names a runtime value, so the target is recovered from the assignment that
            // put the closure in the variable and the SAME `call_ownership` answers.
            //
            // Without this arm a `CallRef` fell to the fallback below and was called
            // `Owned` — the one answer that licenses a free — so the oracle was silently
            // wrong about every closure call and was saved only by its readers gating on
            // the `Call` spelling first.  What that cost is the mint arm of a closure whose
            // return may also be a borrow: the deps PROXY calls the whole thing a borrow,
            // the oracle was never asked, and the minted store got no owner (loft#1248).
            //
            // ⚠ ONLY the WITNESSED `Join` is delivered; every other verdict keeps the
            // `Own::Owned` a `CallRef` answered before this arm existed, and that narrowness
            // is measured rather than cautious.  `scan_set` reads this verdict to decide
            // whether a reassigned local is tracked as OWNED, so departing on a `Borrowed`
            // too moved the ownership-transition free for closure calls this fix has nothing
            // to say about — `--native` then freed a capture the caller still held and
            // `1114`'s named twin read `7`, an unrelated record in the recycled slot.
            //
            // A witnessed `Join` is the one verdict the three `callref_join_first_bind`
            // readers act on, so it is the whole of what this arm needs to carry.  Widening
            // it to the honest full answer is a separate change with its own measurement to
            // make; `Own::Unknown` — forcing each caller to decide rather than defaulting to
            // the permissive value — is what would make that attempt safe.
            Value::CallRef(fn_var, args) => {
                // [`owns_beside`]: in the body it asks about, a call by value names no partner.
                if self.partners.is_some() && self.frames.len() == 1 {
                    self.doubt = true;
                    return Own::Unknown;
                }
                let Some(d) = defs
                    .fnref_targets
                    .get(fn_var)
                    .copied()
                    .filter(|d| *d != u32::MAX)
                else {
                    // @PLN155 phase 2 — the target is not resolvable, so nothing about this
                    // call's result has been derived.  It answered `Owned` before, which is
                    // the one verdict that licenses a free.
                    return Own::Unknown;
                };
                let callee_own = self.return_ownership(d);
                if callee_own == NOT_YET {
                    return NOT_YET;
                }
                let callee_base = match callee_own {
                    // The CALLEE's own summary.  `Owned` there is a real derivation — the
                    // callee mints — and passes straight through; `Unknown` is the callee's
                    // fail-open reaching the caller, so it stays unknown rather than being
                    // laundered into an owned result (@PLN155 phase 2).
                    Own::Owned => return Own::Owned,
                    Own::Unknown => return Own::Unknown,
                    Own::Borrowed { base } | Own::Join { base } => base,
                };
                let mut base = self.caller_arg_base(d, callee_base, args, func, defs);
                if base == u16::MAX {
                    base = self.closure_capture_base(d, callee_base, *fn_var, defs);
                }
                // ⚠ An UNNAMEABLE base is not an owned value — @PLN155 phase 2.  The callee
                // published a BORROW and the caller cannot say of WHAT, so the honest answer
                // is that nothing was derived; it answered `Owned` before, and readers were
                // told not to take that at face value (every site that would free on it gates
                // on `callref_capture_blocks`, which asks the CALLEE's own verdict instead).
                // Answering `Borrowed { u16::MAX }` was measured to break the direct
                // nullable-capture return (`fn(n) -> P? { return c; }`, guard 1114) — which is
                // the point: a missing witness is not a witness, and `Unknown` says so where
                // both `Owned` and a sentinel `Borrowed` lied in opposite directions.
                match callee_own {
                    Own::Join { .. } if base != u16::MAX => Own::Join { base },
                    _ => Own::Unknown,
                }
            }
            // Everything else is a literal, a scalar/void op, or control carrying no value
            // payload — nothing that can name a store some other binding owns, so calling it
            // `Owned` cannot license a free of someone else's record.  The two shapes that
            // CAN are both named above: a projection, and a call in either spelling.
            _ => Own::Owned,
        }
    }

    /// The ownership of a `call(args)` result, with the borrow base translated from
    /// the callee's parameter space into the CALLER's argument (the interprocedural
    /// piece): the callee's return borrows one of its visible params; map that param
    /// position to the caller's argument so the `base` is a var the caller can witness.
    fn call_ownership(
        &mut self,
        callee_d: u32,
        caller_args: &[Value],
        func: &Function,
        defs: &Defs,
    ) -> Own {
        if self
            .partners
            .is_some_and(|circle| circle.contains(&callee_d))
        {
            return Own::Owned;
        }
        let callee_own = self.return_ownership(callee_d);
        // A self call that has delivered nothing yet stays that (see [`NOT_YET`]): it is no
        // borrow of an argument, and mapped as one it would name a witness of its own.
        if callee_own == NOT_YET {
            return NOT_YET;
        }
        let callee_base = match callee_own {
            // The `Call` twin of the `CallRef` arm above, and it must answer alike: a callee
            // whose own summary is underivable does not become an owned result by being
            // called through the named spelling (@PLN155 phase 2, @FR-O-NoDiverge).
            Own::Owned => return Own::Owned,
            Own::Unknown => {
                self.doubt |= self.frames.len() == 1;
                return Own::Unknown;
            }
            Own::Borrowed { base } | Own::Join { base } => base,
        };
        // @FR-O-Oracle — loft#1550: a return that may hand back ANY of several arguments has
        // no single witness among them.  The callee's own summary names one base (its lattice
        // joins two borrows into a `Join` of the first), and a runtime guard against that one
        // argument adopts the other as the binding's own store.  Read from the caller's side
        // it is a `Join` with no nameable base, which every reader copies, bracketing the
        // arguments.
        if returns_one_of_several_args(self.data, callee_d) {
            return Own::Join { base: u16::MAX };
        }
        // An argument that holds no store lends none: the join's other side, what the callee
        // makes, is then the whole of the answer.
        if matches!(callee_own, Own::Join { .. })
            && let Some(arg) = lent_arg(self.data, callee_d, callee_base, caller_args)
            && view_root_slots(self.data, arg).is_some_and(|roots| roots.is_empty())
        {
            return Own::Owned;
        }
        let base = self.caller_arg_base(callee_d, callee_base, caller_args, func, defs);
        match callee_own {
            Own::Join { .. } => Own::Join { base },
            _ => Own::Borrowed { base },
        }
    }

    /// Map the callee's borrowed parameter `callee_base` (a var in the callee's
    /// space) to the CALLER's argument var at the same VISIBLE-parameter position.
    /// `u16::MAX` when it is not a visible param or the matching arg is not a var.
    ///
    /// A PROJECTION argument is mapped to its ROOT container through [`view_root_slots`] —
    /// the same walk the @P290 bracket protects through, so the store the guard witnesses
    /// against is the store the bracket marks.  `u16::MAX` when the argument is not a view
    /// of one nameable container: a mint, or a join reaching two different roots.
    ///
    /// **An argument that is itself a CALL is resolved by the oracle rather than by that
    /// walk.**  `view_root_slots` is structural and stops at a loft-defined call, whose
    /// returned store may be its own argument's or one it minted — the split only
    /// [`Ownership::classify`] decides.  So ask it: `g(pick(vs, 0))` roots at `vs` exactly
    /// as `g(vs[0])` does, one frame further out, and `g(mk())` stays unnameable because
    /// the store `mk` minted belongs to no caller variable.  Without this the witness is
    /// missing for every call-shaped argument, and a missing witness is the OVER-FREE
    /// direction at a `CallRef` (loft#1318).
    fn caller_arg_base(
        &mut self,
        callee_d: u32,
        callee_base: u16,
        caller_args: &[Value],
        func: &Function,
        defs: &Defs,
    ) -> u16 {
        match structural_arg_base(self.data, callee_d, callee_base, caller_args) {
            Ok(base) => base,
            // A structural walk names a variable and what projects out of one; an argument
            // that is itself a CALL is not one of those shapes, and the oracle is what
            // answers for a call (@FR-O-Oracle).  Ask it: a callee handing back a view of
            // its own argument roots this argument in the caller's variable just as a
            // projection does, one frame further out.  `Owned` — the callee minted the
            // store — leaves the base unnameable, which is the right answer there, because
            // then no caller variable holds it.
            Err(arg) => {
                let peeled = if let Value::Call(cs, cargs) = arg.unspan()
                    && self.data.def(*cs).name() == "OpCreateStack"
                    && let Some(inner) = cargs.first()
                {
                    if let Some([root]) = view_root_slots(self.data, inner).as_deref()
                        && !func.is_compiler_generated(*root)
                    {
                        return *root;
                    }
                    inner
                } else {
                    arg
                };
                match self.classify(peeled, func, defs) {
                    Own::Borrowed { base } => base,
                    // An argument that may view `base` or be a store of its own: the callee can
                    // hand back either, and the caller still holds the other one (a temporary,
                    // a buffer), so `base` alone witnesses nothing.
                    Own::Join { base } if !join_argument_unwitnessed() => base,
                    // `u16::MAX` is this function's "no caller variable holds it", which is what
                    // both an owned argument and an underivable one mean here (@PLN155 phase 2).
                    Own::Join { .. } | Own::Owned | Own::Unknown => u16::MAX,
                }
            }
        }
    }
    /// loft#1248 — the caller variable a return that borrows the closure may be handing back.
    ///
    /// `caller_arg_base` maps a callee's borrowed VISIBLE parameter to the argument at the
    /// same position and answers `u16::MAX` for a hidden one.  `__closure` is hidden, so a
    /// closure returning something it CAPTURED had no witness and the conservative no-lift
    /// stood — correct, and it cost the mint arm of every such `??` its owner.
    ///
    /// The mapping is in the IR: the closure build writes each captured value into the record
    /// with `OpSetDbRef(___clos_N, <slot>, <caller var>)`, which `fnref_captures` collects.
    /// What the IR does NOT carry is which SLOT the return borrows — the dep names `__closure`
    /// and stops there.
    ///
    /// So this answers only where that ambiguity cannot arise: EXACTLY ONE store-bearing
    /// capture.  With two, the return may be either, and comparing against the wrong one would
    /// adopt a store the caller still holds — the over-free this gate exists to refuse.  A
    /// closure with two heap captures keeps the leak it has; closing that needs the dep to
    /// name the capture rather than the record.
    fn closure_capture_base(
        &self,
        callee_d: u32,
        callee_base: u16,
        fn_var: u16,
        defs: &Defs,
    ) -> u16 {
        // Asked of the callee's VARIABLE space, which is what `callee_base` names.  It is not
        // the attribute space `caller_arg_base` indexes into: measured on the closure this
        // fix is about, `__closure` is variable 3 and attribute 2, so an attr-indexed test
        // reads out of range and answers "not the closure" for the one case it exists for.
        if self.data.body(callee_d).variables().label(callee_base) != "__closure" {
            return u16::MAX;
        }
        let Some(captures) = defs.fnref_captures.get(&fn_var) else {
            return u16::MAX;
        };
        // Which capture the return can hand back is written in the callee's body: the offset
        // its `??` subject (or tail) reads through `OpGetDbRef(__closure, off)`.  One offset
        // names one caller variable; two is `c ?? d` and no single witness answers for it.
        let offsets = capture_return_offsets(self.data, callee_d);
        let var = match (captures.as_slice(), offsets.as_slice()) {
            ([(_, only)], _) => *only,
            (many, [off]) => match many.iter().find(|(o, _)| o == off) {
                Some((_, v)) => *v,
                None => return u16::MAX,
            },
            _ => return u16::MAX,
        };
        // The closure holds the store the variable had at BUILD time; a variable assigned again
        // since may name a different store, and comparing against that would adopt or free the
        // closure's own capture.
        if defs.multi_assigned.contains(&var) {
            return u16::MAX;
        }
        var
    }

    /// The owned-slot reassignments in function `d_nr`: for each var with more than
    /// one real def, the class it held before its LAST def and the class of that
    /// def. The `prior = Owned` rows are the displaced-owned-store leak candidates.
    fn reassign_sites(&mut self, d_nr: u32) -> Vec<ReassignSite> {
        let data = self.data;
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) {
            return Vec::new();
        }
        self.reassign_sites_of(&def_body.code, &def_body.variables)
    }

    /// As [`Self::reassign_sites`] but on a `(code, function)` pair directly — for
    /// the scope pass, which holds the function being analysed by reference (it is
    /// not yet written back into `data`).
    fn reassign_sites_of(&mut self, code: &Value, func: &Function) -> Vec<ReassignSite> {
        let mut defs = Defs::default();
        collect_defs(code, &FillOps::of(self.data), &mut defs);
        // Only HEAP-typed vars can carry the over-free leak: a reassigned scalar
        // loop counter has no store to displace (the class is record-specific —
        // "scalar never fires" per the boundary map). Filter them out.
        //
        // Through `base`, because `S?` is `S` behind a nullability marker and holds the
        // same store (@FR-L-Null: layout(τ) = layout(τ?)). Asked bare, every nullable heap
        // local fell out of this filter, so the oracle had no reassignment row for the
        // shape loft#1106 turned out to be — an ownership defect on a `τ?` local. An
        // instrument blind to a class reports it green.
        let mut vars: Vec<u16> = defs
            .rhs
            .keys()
            .copied()
            .filter(|v| defs.rhs[v].len() > 1 && func.tp(*v).base().heap_dep().is_some())
            .collect();
        vars.sort_unstable();
        vars.into_iter()
            .map(|v| {
                let rhss = defs.rhs[&v].clone();
                let n = rhss.len();
                let prior = rhss[..n - 1]
                    .iter()
                    .map(|r| self.classify(r, func, &defs))
                    .reduce(Own::join)
                    .unwrap_or(Own::Owned);
                let rhs = self.classify(&rhss[n - 1], func, &defs);
                ReassignSite {
                    var: v,
                    var_name: func.name(v).to_string(),
                    prior,
                    rhs,
                }
            })
            .collect()
    }

    /// The base var a `Borrowed`/`Join` value's borrow arm views, when that arm is
    /// a DIRECT projection in this function — the store the Stage-3 materialise
    /// copies FROM (Gap B). `None` when the borrow is produced by a call (the
    /// materialise deep-copies the whole returned value) or the value is `Owned`.
    fn borrow_base(&self, node: &Value, func: &Function, defs: &Defs) -> Option<u16> {
        let mut visited = Vec::new();
        self.borrow_base_guarded(node, func, defs, &mut visited)
    }

    /// The recursive worker with CYCLE protection: a var whose def-chain reaches
    /// itself (`bs += […]` reads `bs`; two-var swaps) otherwise recursed forever
    /// — a stack-overflow SIGSEGV once the oracle ran by default.  A revisited var yields `None`: a cyclic chain has no single
    /// borrow base, and every caller handles `None` conservatively.
    fn borrow_base_guarded(
        &self,
        node: &Value,
        func: &Function,
        defs: &Defs,
        visited: &mut Vec<u16>,
    ) -> Option<u16> {
        match node.unspan() {
            // `OpRefFromChildRec` is a read in arg 0's store ([`is_projection_op`]): the child a
            // link word names (a recursive `τ?` slot, `@C182`) views the host it lies in.
            Value::Call(d, args)
                if self.projections.contains(d)
                    || (args.len() == 1 && self.data.def(*d).name() == "OpRefFromChildRec") =>
            {
                match args.first().map(Value::unspan) {
                    Some(Value::Var(b)) => Some(*b),
                    // A struct-ENUM payload projection names its subject through a
                    // variant check — `sh.inner` is `OpGetField(if <tag> { sh } else
                    // { sentinel }, …)` — so the subject is one wrapper further out
                    // than a struct field's.  Stop at it exactly as the `Var` arm above
                    // does ([`projection_container_var`] peels the same shape for the
                    // materialise walk and the emitters).  Without the peel the `If` arm
                    // below resolved the subject THROUGH its own definitions, found a
                    // mint, and answered `None` — so a payload view classified `Owned`,
                    // the over-free direction this doc's own caveat names, and the
                    // `lost-write` lint told the author a write that lands was lost.
                    Some(Value::If(_, t, e))
                        if variant_check_subject(self.data, t, e).is_some() =>
                    {
                        variant_check_subject(self.data, t, e)
                    }
                    // A bare-variable discharge (`va!.p`, `(va ?? return).p`) is `va` itself,
                    // the peel [`projection_container_place`] makes.  Without it the block
                    // named no base, the view classified `Owned`, and `lost-write` told the
                    // author a write that lands was lost (loft#2447).
                    Some(a) if discharged_variable(a).is_some() => match discharged_variable(a) {
                        Some(Value::Var(b)) => Some(*b),
                        _ => None,
                    },
                    // nested `o.inner.rows`
                    Some(inner) => self.borrow_base_guarded(inner, func, defs, visited),
                    None => None,
                }
            }
            Value::Var(v) => {
                if visited.contains(v) {
                    return None;
                }
                visited.push(*v);
                if let Some(rhss) = defs.rhs.get(v) {
                    // `(B-View)` — a projection reached through a block's tail views the local
                    // that tail names, as the direct arm above says of `OpGetField(Var(b), …)`,
                    // when the local's definitions view nothing deeper: the inline container
                    // `__ref_p2_N` of `f(x).inner` holds the call's store.  Answered `None`, the
                    // projection classified `Owned`, so a local bound from `if c { f(x).inner }
                    // else { V }` and then from a call was never mixed, took no witness, and
                    // freed the container's store a second time (loft#2608).
                    rhss.iter()
                        .rev()
                        .find_map(|r| self.borrow_base_guarded(r, func, defs, visited))
                        .or(Some(*v))
                } else if func.is_argument(*v) && func.tp(*v).heap_dep().is_some() {
                    Some(*v) // a borrowed heap param IS its own base (the caller's arg)
                } else {
                    None
                }
            }
            Value::If(_, then, els) => self
                .borrow_base_guarded(then, func, defs, visited)
                .or_else(|| self.borrow_base_guarded(els, func, defs, visited)),
            Value::Block(b) => b
                .operators
                .last()
                .and_then(|t| self.borrow_base_guarded(t, func, defs, visited)),
            Value::Return(v) => self.borrow_base_guarded(v, func, defs, visited),
            // A tuple member is a place inside the tuple: a projection off `t.1` views `t`, as
            // the `TupleGet` arm of `classify` answers for the member itself.  Without it the
            // field of a member named no base and classified `Owned`, so a link into it
            // (`cur = &t.1.next`) was given an owner witness that freed the tuple's record.
            Value::TupleGet(base, _) => Some(*base),
            _ => None,
        }
    }

    /// The over-free free SITES in function `d_nr` (Gap A): each append element
    /// source-free (`AppendSource`) with its source's class + base, and each
    /// return-buffer reassign to a `Borrowed`/`Join` value (`ParamDeliver`). These
    /// are the sites the value classification alone does not surface — the Stage-3
    /// fix reads the class here and frees / materialises accordingly.
    fn free_sites(&mut self, d_nr: u32) -> Vec<FreeSite> {
        let def = self.data.def(d_nr);
        let def_body = self.data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) {
            return Vec::new();
        }
        let func = &def_body.variables;
        let mut defs = Defs::default();
        collect_defs(&def_body.code, &FillOps::of(self.data), &mut defs);
        let mut appends = Vec::new();
        let mut delivers = Vec::new();
        collect_free_candidates(
            &def_body.code,
            self.op_copy_record,
            func,
            &mut appends,
            &mut delivers,
        );

        let name = |v: u16| (v != u16::MAX).then(|| func.name(v).to_string());
        let mut sites = Vec::new();
        for src in appends {
            let class = self.classify(&src, func, &defs);
            // Only a Borrowed/Join source is over-freed; an Owned source-free is
            // correct (and load-bearing for the owned branch of a Join elsewhere).
            if !matches!(class, Own::Borrowed { .. } | Own::Join { .. }) {
                continue;
            }
            let base = class.base().filter(|&b| b != u16::MAX);
            let slot = match src.unspan() {
                Value::Var(v) => *v,
                _ => u16::MAX,
            };
            sites.push(FreeSite {
                kind: FreeKind::AppendSource,
                slot,
                slot_name: name(slot).unwrap_or_default(),
                class,
                base,
                base_name: base.and_then(name),
            });
        }
        for (p, rhs) in delivers {
            let class = self.classify(&rhs, func, &defs);
            let base = class.base().filter(|&b| b != u16::MAX);
            // A retbuf aliases a store it does not own ONLY when set to a DIRECT
            // borrow — a raw projection with a known base (`_mv_items_1 =
            // OpGetField(e,…)`). A call delivering into the retbuf MATERIALISES a
            // copy (the retbuf is then Owned — the clean `best = rows(b)` shape),
            // so `base.is_none()` cases are excluded; this also guarantees a usable
            // materialise base for every reported ParamDeliver.
            if matches!(class, Own::Borrowed { .. } | Own::Join { .. }) && base.is_some() {
                sites.push(FreeSite {
                    kind: FreeKind::ParamDeliver,
                    slot: p,
                    slot_name: func.name(p).to_string(),
                    class,
                    base,
                    base_name: base.and_then(name),
                });
            }
        }
        sites
    }
}

/// The STRUCTURAL half of the callee→caller base translation, read by the oracle
/// ([`Ownership::caller_arg_base`]) and by its flow-sensitive shadow (`ownership_cfg`) alike, so
/// the two cannot drift on it: the shadow's private copy carried none of loft#1318's three fixes
/// and reported the oracle's CORRECT answers as disagreements — `Borrowed(MAX)` for a call
/// delivering through a hidden buffer, and no root for a projection argument.
///
/// `Ok(base)` names the caller variable the callee's borrowed parameter `callee_base` arrives
/// in, `u16::MAX` where nothing does: a hidden parameter that is not a delivery buffer (a
/// return MECHANISM, naming nothing on the caller's side — `__closure` is resolved from the
/// closure build instead), a missing argument, or a projection reaching two roots (a join whose
/// arms name different containers has no single store to compare against).  The delivery
/// BUFFER is the hidden parameter that IS nameable: the caller allocates its own `__ref_N` and
/// passes it at that position, so a callee handing back its `__retbuf` hands back a store the
/// caller already holds — the answer that stops the caller adopting its own buffer.  A
/// projection argument is witnessed by its ROOT (`view_root_slots`): `pick(v[0], …)`,
/// `pick(w.s, …)` and `pick(h[k], …)` all answer a `DbRef` living in the root container's
/// store.  `Err(arg)` hands back an argument that is itself a CALL, which a structural walk
/// cannot root and only the oracle can (@FR-O-Oracle).
pub(crate) fn structural_arg_base<'a>(
    data: &Data,
    callee_d: u32,
    callee_base: u16,
    caller_args: &'a [Value],
) -> Result<u16, &'a Value> {
    let Some(arg) = lent_arg(data, callee_d, callee_base, caller_args) else {
        return Ok(u16::MAX);
    };
    match view_root_slots(data, arg).as_deref() {
        Some([root]) => Ok(*root),
        Some(_) => Ok(u16::MAX),
        None => Err(arg),
    }
}

/// The argument a call gives the callee's parameter `callee_base`; `None` where the caller
/// passes none a witness could name.
fn lent_arg<'a>(
    data: &Data,
    callee_d: u32,
    callee_base: u16,
    caller_args: &'a [Value],
) -> Option<&'a Value> {
    let attrs = data.def(callee_d).attributes();
    let base = attrs.get(usize::from(callee_base))?;
    if base.hidden && !is_synth_buffer(base.label()) {
        return None;
    }
    // The caller's args align with the callee's VISIBLE params, in order.
    let arg_index = attrs[..usize::from(callee_base)]
        .iter()
        .filter(|a| !a.hidden)
        .count();
    caller_args.get(arg_index)
}

/// `own` as a header carries it (`headers::Header::returns`): a kind and a base, a parameter
/// number of the function itself, the same in every program.
#[must_use]
pub fn own_code(own: Own) -> (u8, u16) {
    match own {
        Own::Owned => (0, 0),
        Own::Borrowed { base } => (1, base),
        Own::Join { base } => (2, base),
        Own::Unknown => (3, 0),
    }
}

/// A [`HeapDelivery`] as a header carries it ([`delivery_of_code`] reads it back).
#[must_use]
pub fn delivery_code(delivery: HeapDelivery) -> u8 {
    match delivery {
        HeapDelivery::NotHeap => 0,
        HeapDelivery::Owned => 1,
        HeapDelivery::RetBuf => 2,
        HeapDelivery::View => 3,
    }
}

/// The [`HeapDelivery`] [`delivery_code`] encoded; `None` for a code no build writes.
#[must_use]
pub fn delivery_of_code(code: u8) -> Option<HeapDelivery> {
    match code {
        0 => Some(HeapDelivery::NotHeap),
        1 => Some(HeapDelivery::Owned),
        2 => Some(HeapDelivery::RetBuf),
        3 => Some(HeapDelivery::View),
        _ => None,
    }
}

/// The [`Own`] [`own_code`] encoded.
#[must_use]
pub fn own_of_code(kind: u8, base: u16) -> Own {
    match kind {
        0 => Own::Owned,
        1 => Own::Borrowed { base },
        2 => Own::Join { base },
        _ => Own::Unknown,
    }
}

/// @PLN253 B12 — the class `d_nr` answers while the scope pass runs, for a function on a circle
/// of calls through more than one file (off: `LOFT_NO_PIN_RETURN_CLASS`): its body's as parsed,
/// here or (a placed function) in its header.  The pass walks callees first, so every other
/// callee is done when its caller asks; a partner on the circle is part rewritten, and answers
/// by how far the pass got, which one file built alone cannot reproduce (`@FR-O-Oracle`: the
/// answer is the value's, never the asker's).
///
/// After the pass: the same class for those, and the one it left for any other function that calls
/// itself ([`unpin_return_classes`]).
fn pinned_class(data: &Data, d_nr: u32) -> Option<Own> {
    if !data.class_pinned {
        return data
            .settled_classes
            .get(&d_nr)
            .map(|&(k, b)| own_of_code(k, b));
    }
    if data.bodied_elsewhere.contains(&d_nr) {
        let name = crate::scopes::FACT_RETURN_CLASS;
        let text = data.facts_elsewhere.get(&(d_nr, name))?;
        let (k, b) = text.split_once(':')?;
        return Some(own_of_code(k.parse().ok()?, b.parse().ok()?));
    }
    data.pinned_classes
        .get(&d_nr)
        .map(|&(k, b)| own_of_code(k, b))
}

/// Take [`pinned_class`]'s answers for those of `fresh`, the functions the scope pass is about
/// to check, that are on a circle of calls through more than one file, off their bodies as they
/// stand; from here to [`unpin_return_classes`] every ask reads them.
pub(crate) fn pin_return_classes(data: &mut Data, fresh: &[u32]) {
    if !crate::keys::pin_return_class_enabled() {
        return;
    }
    data.class_pinned = true;
    let calls = crate::parser::work_buffer::static_calls(data);
    let groups = crate::parser::work_buffer::callee_first_groups(&calls, data.definitions());
    let owned = circles_that_own(data, fresh, &groups);
    data.pinned_classes.extend(owned);
    let circles = crate::parser::work_buffer::on_file_circles(data, &groups);
    if circles.is_empty() {
        return;
    }
    let circles: HashSet<u32> = circles
        .into_iter()
        .filter(|d| !data.pinned_classes.contains_key(d))
        .collect();
    let mut got = classes_of(data, fresh.iter().copied().filter(|d| circles.contains(d)));
    for (d, class) in &mut got {
        *class = delivered_class(data, *d, *class);
    }
    data.pinned_classes.extend(got);
}

/// `@FR-O-Owner`, `@FR-F-Ret` — the functions of `fresh` on a circle of calls that answers records
/// of its own: each member was read once ([`owns_beside`]), and one that says no leaves its whole
/// circle as it was.  A member placed from its header answers by the class that stands there.
/// `LOFT_NO_CIRCLE_OWNS=1` finds none.
fn circles_that_own(
    data: &Data,
    fresh: &[u32],
    groups: &crate::frame_calls::Groups,
) -> Vec<(u32, (u8, u16))> {
    if crate::env_once!(std::env::var_os("LOFT_NO_CIRCLE_OWNS").is_some()) {
        return Vec::new();
    }
    let _span = ownership_memo_scope(data);
    let asked: HashSet<u32> = fresh.iter().copied().collect();
    let mut out = Vec::new();
    for group in groups.iter() {
        if group.len() < 2 || !group.iter().any(|d| asked.contains(d)) {
            continue;
        }
        let circle: HashSet<u32> = group.iter().copied().collect();
        let owns = group.iter().all(|&d| {
            if *data.body(d).code() == Value::Null {
                pinned_class(data, d) == Some(Own::Owned) || !answers_a_store(data, d)
            } else {
                owns_beside(data, d, &circle)
            }
        });
        if owns {
            let members = group.iter().copied();
            let answering = members.filter(|d| asked.contains(d) && answers_a_store(data, *d));
            out.extend(answering.map(|d| (d, own_code(Own::Owned))));
        }
    }
    out
}

fn answers_a_store(data: &Data, d_nr: u32) -> bool {
    data.def(d_nr).returned_ref
        || !matches!(
            data.def(d_nr).returned().base(),
            Type::Void
                | Type::Never
                | Type::Null
                | Type::Integer(..)
                | Type::Boolean
                | Type::Character
                | Type::Float
                | Type::Single
                | Type::Text(_)
                | Type::Enum(_, false, _)
        )
}

/// Is what `d_nr` answers a record or a list of its own on every exit, if its partners in `circle`
/// answer theirs?  A fact of its own body, which a header can hold.  A call through a function value
/// names no partner, and an answer of another kind that holds a store (a tuple, a closure, a
/// generator, a link) is not followed: both say no.
fn owns_beside(data: &Data, d_nr: u32, circle: &HashSet<u32>) -> bool {
    if !answers_a_store(data, d_nr) {
        return true;
    }
    let def = data.def(d_nr);
    let record = matches!(
        def.returned().base(),
        Type::Vector(..) | Type::Reference(..) | Type::Enum(_, true, _)
    );
    if !record || def.returned_ref {
        return false;
    }
    let mut asked = Ownership::new(data);
    asked.partners = Some(circle);
    asked.return_ownership_round(d_nr, Own::Owned) == Own::Owned && !asked.doubt
}

/// The class a CALLER of `d_nr` is given for `class`, read off the body as parsed.  A local's
/// store ends with the call, so an answer that borrows a local which owns its store is delivered
/// as a copy, and the caller owns that (`@FR-O-Owner`).  A base that views another place keeps
/// its class: what it views may be the caller's.
fn delivered_class(data: &Data, d_nr: u32, class: (u8, u16)) -> (u8, u16) {
    let (Own::Borrowed { base } | Own::Join { base }) = own_of_code(class.0, class.1) else {
        return class;
    };
    let vars = &data.body(d_nr).variables;
    // @FR-O-Proxy asks free — of the callee's own exit, which releases the store this names.
    if base < vars.count() && !vars.is_argument(base) && vars.proxy_says_owned(base) {
        return own_code(Own::Owned);
    }
    class
}

/// End [`pin_return_classes`].  A function on such a circle keeps the class it was pinned with: read
/// again, each member's class would hang on the bodies of its partners, and a caller outside the
/// circle, which read the pinned one, would be told another by the header.  Every other function of
/// `fresh` that calls itself is settled as its checked body gives it: `(R-TailSelf)` makes such a body, which answers its parameter
/// or a call of itself, a loop: it answers the same, and has not the shape its class is read
/// off, so a writer that asked later was told otherwise than a header (`Header::returns`) tells
/// a caller compiled alone (`@FR-O-Oracle`).
pub(crate) fn unpin_return_classes(data: &mut Data, fresh: &[u32]) {
    data.class_pinned = false;
    if !crate::keys::pin_return_class_enabled() {
        return;
    }
    for d in fresh {
        data.settled_classes.remove(d);
        if let Some(&class) = data.pinned_classes.get(d) {
            data.settled_classes.insert(*d, class);
        }
    }
    let again = fresh.iter().copied().filter(|&d| {
        data.body(d)
            .code()
            .any_node(&mut |n| matches!(n, Value::Call(c, _) if *c == d))
    });
    let got = classes_of(data, again);
    data.settled_classes.extend(got);
}

/// The return class of each function of `asked` that has a body here, encoded.
fn classes_of(data: &Data, asked: impl Iterator<Item = u32>) -> Vec<(u32, (u8, u16))> {
    let _span = ownership_memo_scope(data);
    asked
        .filter(|&d| *data.body(d).code() != Value::Null)
        .map(|d| (d, own_code(Ownership::new(data).return_ownership(d))))
        .collect()
}

/// Public, test-facing entry: the ownership class of function `d_nr`'s return.
#[must_use]
pub fn return_ownership(data: &Data, d_nr: u32) -> Own {
    let c = Ownership::new(data).return_ownership(d_nr);
    // `LOFT_TRACE_RETOWN=1`: each class a caller reads, by function — two builds' traces
    // diffed name the function whose summary depends on who asked (`@FR-O-Oracle`).
    if crate::env_once!(std::env::var_os("LOFT_TRACE_RETOWN").is_some()) {
        eprintln!("retown {} {c:?}", data.def(d_nr).name);
    }
    c
}

/// @PLN103 P1.5 — how a function DELIVERS a heap (vector / reference) return, and
/// therefore **who frees the storage it names**.
///
/// The three answers are genuinely different obligations, and reading them as two
/// is how storage goes missing or gets freed twice:
///
/// * [`Owned`](HeapDelivery::Owned) — a fresh store the callee minted and hands
///   over. The CALLER frees it.
/// * [`RetBuf`](HeapDelivery::RetBuf) — written into the hidden buffer the caller
///   supplied; the result borrows that buffer, which the caller already owns.
/// * [`View`](HeapDelivery::View) — a view of something the callee did not create:
///   an argument, or its own long-lived state. Nobody frees it on the caller's
///   behalf, because there is nothing new to free.
///
/// Read from the return type's deps on the COMMITTED IR, which is robust: a
/// per-arm walk of the delivered IR was tried and dropped, because post-synthesis
/// the arm structure is rewritten and per-arm `ownership_of` then misleads.
///
/// One home because the answers are consumed far apart — the `--show-ownership`
/// overlay renders it, and @PLN119 decides from it whether a library function can
/// be placed at all. A placed `View` return would hand the caller a copy it never
/// frees (a leak) where in-process it gets a borrow it correctly ignores.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HeapDelivery {
    /// Not a heap return (a scalar, text, or void).
    NotHeap,
    /// A fresh store the callee owns and hands over; the caller frees it.
    Owned,
    /// Materialised into the caller-supplied return buffer.
    RetBuf,
    /// A borrowed view of an argument or of the callee's own state.
    View,
}

/// loft#981 / loft#982 — the copy's COVERAGE question, in one place so the compare that
/// spares a call's arguments and the gate that decides whether the returned store may be
/// source-freed cannot drift apart (they are two reads of one fact).
///
/// Answers, for one call site: which ref-typed arguments a copy's source-free compares the
/// answer's store against, and do they cover EVERY ref-typed argument?
///
/// Coverage is what makes a BORROWED-VIEW return's source-free safe. A callee whose
/// return dep names a visible parameter may hand back either that parameter's store
/// (the borrow arm — the caller must not free it) or a store it minted itself (the
/// owned arm — the caller must free it, or it leaks one store per call). The copy
/// compares the returned store with each witness's (`OpDistinctStore`, the trailing
/// operands of `OpReplaceKeyed`): one an argument holds is not freed, and a callee-minted
/// one is.
///
/// The compare needs a SLOT to name. A bare `Var` is one; so is any argument that
/// only DERIVES a view of one — `b.s`, `w[0]`, `vb.v`, `o ?? q` — because the store
/// it names is the root variable's store and that variable already holds its `DbRef`
/// before the call ([`view_root_slots`]). When an argument is neither, the witness
/// set is incomplete and the caller keeps the old, conservative "never free" answer
/// — the leak stays for that shape rather than risking a free of a store the caller
/// still reaches.
#[must_use]
/// The witness @FR-O-Move needs at a call: when a return BORROWS a parameter the caller must
/// copy, so the bracket has to name the argument's store.  D-own-6 is the register entry for
/// what this missed when the witness was not total.
pub fn protectable_ref_args(data: &Data, d_nr: u32, call: &Value) -> (Vec<u16>, bool) {
    // loft#1245 — a `CallRef` is a call whose callee lives in a variable.  Reading only
    // the `Call` spelling gave every fn-ref site an EMPTY, incomplete witness set, so the
    // caller kept the conservative never-free answer and the store the callee minted was
    // orphaned once per call.  `callee_of` resolves both spellings; an unresolved fn-ref
    // still answers "incomplete", which is that same conservative answer.
    let (Value::Call(_, args) | Value::CallRef(_, args)) = call.unspan() else {
        return (Vec::new(), false);
    };
    let (params, returned): (Vec<Type>, Type) = match callee_of(data, d_nr, call) {
        Some(fn_nr) => (
            data.def(fn_nr)
                .attributes()
                .iter()
                .map(|a| a.typedef.clone())
                .collect(),
            data.def(fn_nr).returned().clone(),
        ),
        None => match value_call_signature(data, d_nr, call) {
            Some(sig) => sig,
            None => return (Vec::new(), false),
        },
    };
    // A record answer of a known type: a generic's `T` is a placeholder that may be a tuple.
    let returns_record = match returned.base() {
        Type::Reference(r, _) | Type::Enum(r, true, _) => !data.is_type_var_placeholder(*r),
        _ => false,
    };
    let mut protectable = Vec::new();
    let mut covers_all = true;
    for (i, arg) in args.iter().enumerate() {
        let Some(tp) = params.get(i) else {
            continue;
        };
        // Can the callee's return borrow THIS argument's store?  `heap_dep` is the
        // canonical "carries a store" question — and asking it through `base` as well,
        // because an `Optional` wrapper hides the storage under it.  A scalar argument
        // is no one's borrow source and neither protects nor blocks.
        // A `&` link carries the store of what it links to (its `OpCreateStack` arm below).
        let carried = match tp {
            // `τ?` carries τ's store: the `base` test below reads it.
            Type::Optional(_) => tp,
            Type::RefVar(inner)
                if !crate::env_once!(std::env::var_os("LOFT_NO_LINK_ARG_PROTECT").is_some()) =>
            {
                inner.as_ref()
            }
            other => other,
        };
        if carried.heap_dep().is_none() && carried.base().heap_dep().is_none() {
            // A TUPLE carries the stores of its heap members, and a callee may hand one back
            // (`fn first(p: (R, integer)) -> R { p.0 }`).  The bracket names a slot and a
            // member has none (a literal's member is built inside the argument, after the
            // bracket), so the set is incomplete — skipped instead, it read complete while
            // protecting nothing, and the copy's source-free released the member's store
            // that its holder freed again (`@FR-H-FreeTwice`, the loft#981 shape).
            // A tuple LITERAL whose heap members are nameable (`scan_args` hoists a member built
            // inline) protects each member's root instead.  `LOFT_NO_TUPLE_ARG_COVER=1` skips
            // the tuple as before: the re-free the records report.
            if crate::data::tuple_heap_leaves(carried) > 0
                && !crate::env_once!(std::env::var_os("LOFT_NO_TUPLE_ARG_COVER").is_some())
            {
                match tuple_member_roots(data, arg, carried) {
                    Some(roots) => protectable.extend(roots),
                    None => covers_all = false,
                }
            }
            continue;
        }
        // A vector of scalars holds no record, so a record answer never lies in its store and
        // the copy's source-free can never reach it: the argument needs no protection and does
        // not leave the set incomplete.  Counted uncovered, a call building the vector inline
        // (`arm_typed(b.code, outside_deps(…))`) cost the copy its source-free, and every record
        // the callee made leaked (the self-hosted elaborator's `match_expr`).  An answer that
        // is itself a vector may be this one, and is not exempted.
        // `LOFT_NO_SCALAR_VECTOR_EXEMPT=1` counts it as before.
        // Only a true scalar element: a TUPLE element is read by reference into the vector's
        // store (suite G-Mono/a-generic-nullable-result-at-a-tuple-answers-on-every-path).
        if returns_record
            && let Type::Vector(elem, _) = carried.base()
            && matches!(
                elem.base(),
                Type::Integer(_)
                    | Type::Boolean
                    | Type::Float
                    | Type::Single
                    | Type::Character
                    | Type::Text(_)
                    | Type::Enum(_, false, _)
            )
            && !crate::env_once!(std::env::var_os("LOFT_NO_SCALAR_VECTOR_EXEMPT").is_some())
        {
            continue;
        }
        // What a `&` parameter links to; a `τ?` is no link.
        let link_target: Option<&Type> = match tp {
            Type::Optional(_) => None,
            Type::RefVar(inner) => Some(inner),
            _ => None,
        };
        // Every argument whose type CARRIES A STORE is protectable, because the bracket
        // marks that store through the argument's own `DbRef` and every one of these
        // holds one.  loft#981 is why this must stay in step with `heap_dep` above: a
        // KEYED COLLECTION was outside the older filter, so it was neither protected nor
        // counted as uncovered — the set read complete while protecting nothing, and the
        // free it licensed took a hash parameter's element out from under the caller
        // (`fn take(h) -> R { h[k] ?? R{…} }`,
        // `tests/scripts/882-keyed-element-read-borrows-its-container`).  The cure then was to
        // make it INCOMPLETE, which was right but left the leak; the cure now is to
        // protect it, which is what the emit could do all along.
        match arg {
            Value::Var(av) if is_protectable_store_type(tp) => {
                protectable.push(*av);
            }
            // A `null` argument holds NO STORE, so nothing the callee returns can be a
            // borrow of it — it neither needs protecting nor leaves the witness set
            // incomplete.  Reading it as uncovered is what made the caller keep the
            // conservative never-free answer for an OMITTED `τ? = null` parameter,
            // which the parser fills with exactly this `Value::Null`: `fn f(a: P? = null)
            // -> P { a? }` called as `f()` then leaked the record the null path built,
            // once per call.  The same call with a bare VAR holding null was always
            // clean, which is what localised it.
            Value::Null => {}
            // loft#1029 — the same argument one lowering later. `Parser::convert` turns a
            // `null` LITERAL in a reference-typed argument position into a call to
            // `OpNullRefSentinel`, so by the time this runs the `Value::Null` arm above no
            // longer matches and the site read as uncovered — the conservative never-free
            // answer, and one leaked record per call for `fn pick(f: S?) -> S { f? }`
            // called as `pick(null)`. The sentinel holds NO STORE (`store_nr == u16::MAX`),
            // exactly like the bare `Null` it was lowered from, so nothing the callee
            // returns can be a borrow of it: it neither needs protecting nor blocks.
            Value::Call(d, cargs)
                if cargs.is_empty() && data.def(*d).name() == "OpNullRefSentinel" => {}
            // loft#1029 — an argument that merely DERIVES a view of a variable. The
            // bracket marks a STORE, not a slot, so the slot it names does not have to
            // be the argument itself: `pick(b.s, …)` lowers to `OpGetField(Var(b), …)`,
            // whose `DbRef` lies in `b`'s store, so protecting `b` protects exactly the
            // store the callee's return might borrow. Without this the site read as
            // uncovered and every one of these ordinary spellings leaked one record per
            // call on BOTH backends — a field, a nested field, a vector ELEMENT, a
            // vector-typed field, `??`, and an `if` in argument position.
            //
            // Asked through the same emit filter as the `Var` arm above: a witness the
            // bracket cannot emit must leave the set INCOMPLETE, never vanish from it
            // (loft#981 — the narrower list read as complete freed a hash parameter's
            // element out from under the caller).
            _ if is_protectable_store_type(tp) => match arg_root_slots(data, arg) {
                Some(roots) => protectable.extend(roots),
                None => covers_all = false,
            },
            // A `&` LINK to a local (`OpCreateStack(u)` for a `&(integer, text)` parameter):
            // the callee reaches `u`'s store through it and may hand that store back whole
            // (`fn ret_r(p: &(…)) -> (…) { return p; }`), so the store to protect is `u`'s.
            // Left out, the copy's source-free released `u`'s store and `u` freed it again
            // (`@FR-H-FreeTwice`).  `LOFT_NO_LINK_ARG_PROTECT=1` skips a link parameter as the
            // filter above did: the set then read COMPLETE while protecting nothing.
            Value::Call(d, cargs)
                if data.def(*d).name() == "OpCreateStack"
                    && link_target.is_some_and(is_protectable_store_type) =>
            {
                match cargs.first().map(Value::unspan) {
                    Some(Value::Var(u)) => protectable.push(*u),
                    _ => covers_all = false,
                }
            }
            _ => covers_all = false,
        }
    }
    protectable.sort_unstable();
    protectable.dedup();
    (protectable, covers_all)
}

/// The slots naming every heap member of a tuple-literal argument of type `tp`, or `None` when
/// one cannot be named (a tuple variable, a member built inline that was not hoisted).
fn tuple_member_roots(data: &Data, arg: &Value, tp: &Type) -> Option<Vec<u16>> {
    let (Value::Tuple(members), Type::Tuple(elems)) = (arg.unspan(), tp.base()) else {
        return None;
    };
    let mut roots = Vec::new();
    for (m, e) in members.iter().zip(elems) {
        if crate::data::tuple_heap_leaves(e) == 0 {
            continue;
        }
        if matches!(e.base(), Type::Tuple(_)) {
            roots.extend(tuple_member_roots(data, m, e)?);
        } else if is_protectable_store_type(e) {
            roots.extend(view_root_slots(data, m)?);
        } else {
            return None;
        }
    }
    Some(roots)
}

/// Can the copy's store compare name the store behind an argument of this type?
///
/// True for every type whose value IS a `DbRef` into a store the caller can still reach —
/// a reference, a vector, a struct-enum, and each keyed collection.  The compare reads the
/// argument's `store_nr`, so all it needs is that `DbRef`.
///
/// Keep this in step with the `heap_dep` question the caller asks first: a type that
/// carries a store and is NOT here leaves the witness set incomplete and the caller keeps
/// the conservative never-free answer — correct, but it leaks one record per call.  A type
/// that is here without carrying a store would be worse: the set would read complete while
/// protecting nothing, which is the loft#981 use-after-free.
fn is_protectable_store_type(tp: &Type) -> bool {
    // In step with the `heap_dep` question its caller asks — both peel — because
    // `@FR-L-Null` says a `τ?` value IS the same `DbRef`.  Asked bare, a `τ?` parameter
    // passed the caller's filter and then failed here, so the witness set read INCOMPLETE
    // and the site kept the conservative never-free: correct, and leaking one store per
    // call on the arm where the callee MINTS.
    //
    // ⚠ This peel was written down and deliberately deferred, on the ground that *"the
    // change has no measurement asking for it"* — it was not inert (it moves emitted code
    // in six corpus programs, every one a guard for this machinery: 1021, 1029, 1105, 1106,
    // 1107, 882) and it moves in the direction where a mistake is a use-after-free rather
    // than a leak.  The measurement: `fn f(x: hash<T[k]>?, c) -> hash<T[k]>?
    // { if c { x } else { [lit] } }` leaked its mint once per call, while the identical
    // DENSE signature was clean — one program, two spellings, and only the wrapper between
    // them.  All six named guards are green under `LOFT_STRICT_STORES=1` and `LOFT_POISON=1`
    // on both backends with the peel in place, which is the check the deferral asked for.
    crate::data::is_dbref(tp.base())
}

/// loft#1029 — the variable slots whose STORES an argument's value can lie in, or
/// `None` when the argument is not a view of any nameable variable.
///
/// The @P290 bracket protects a store, and it names that store through a variable
/// holding a `DbRef` into it. So an argument does not have to BE a variable — it only
/// has to be derived from one by operations that stay inside the same store:
///
/// * `Var(v)` — the slot itself.
/// * a field or element PROJECTION of one ([`is_projection_op`]) — `b.s`, `d.b.s`,
///   `w[0]`, `vb.v` — walked to the root the chain starts at. A LOFT-DEFINED call is
///   not one: its returned store may be the argument's OR one it minted, which is the
///   very split the bracket exists to decide, and its result reaches this list as a
///   plain `Var` because the caller lifts it into a temp first.
/// * a JOIN (`o ?? q`, `if c { q } else { r }`) — every arm, since either store can
///   be the one that comes back. Over-protecting is safe in the direction that
///   matters: an extra marked store can only REFUSE a free, never license one.
/// * `null` in either spelling, which holds no store and so needs no witness.
///
/// A value that mints its own store (a struct or collection LITERAL, still wrapped in
/// its construction block) is deliberately NOT here: the block has not run when the
/// bracket is emitted, so its work-ref still holds null and marking it would protect
/// nothing while reading as covered — trading this leak for a use-after-free. That
/// shape is cured at the call site instead, by hoisting the construction
/// (`Scopes::inline_built_borrow_source`).
/// `pub` for the join gate, which needs the SLOTS and not just the boolean
/// [`bracket_can_name`] answers — a join's arms must be protected individually, and an arm the
/// bracket cannot name is the one that vetoes the whole decision.
pub fn view_root_slots(data: &Data, arg: &Value) -> Option<Vec<u16>> {
    view_roots(data, arg, false)
}

/// The value `f()!` checks and answers, `{ w = f(); if absent(w) { … }; w }`, where its
/// block hands it on instead of owning it (`Parser::hand_over_discharged`, loft#3252): as an
/// arm it is `f()`.  `None` for a block that answers a variable or a store it keeps, and for a
/// record: only a keyed collection is handed on, the temp of a record's `!` still owns it.
#[must_use]
pub fn discharged_value(bl: &crate::data::Block) -> Option<&Value> {
    let Some(Value::Var(tail)) = bl.operators.last().map(Value::unspan) else {
        return None;
    };
    if bl.name != "ncr" || bl.result.depend().contains(tail) || !crate::data::is_keyed(&bl.result) {
        return None;
    }
    // (An argument of the call lifted out of it stands before the assignment.)
    bl.operators.iter().find_map(|op| match op.unspan() {
        Value::Set(w, val) if w == tail && !matches!(val.unspan(), Value::Null) => {
            Some(val.as_ref())
        }
        _ => None,
    })
}

/// [`view_root_slots`] for a CALL ARGUMENT, read after the call: a join arm's owning call
/// (`{#join-arm-owner __ref_N = f(…, __ref_N); __ref_N }`, an `if` arm in argument position) has
/// put its value in that frame buffer's store by then, so the buffer names it.  Read as a mint it
/// left the bracket incomplete, the copy of the call's answer lost its source-free, and every
/// store the callee made leaked (the self-hosted elaborator's `place_assignment`:
/// `guard_compound(e, x.code, if held { pt } else { base(pt) }, held)`).  Only here: a `??` or
/// `if` ARM witness is compared while the arms still run, before the buffer holds anything
/// (suite B-Copy/1612).  `LOFT_NO_JOIN_ARM_ARG_ROOT=1` reads the block as a mint again.
#[must_use]
pub fn arg_root_slots(data: &Data, arg: &Value) -> Option<Vec<u16>> {
    view_roots(
        data,
        arg,
        !crate::env_once!(std::env::var_os("LOFT_NO_JOIN_ARM_ARG_ROOT").is_some()),
    )
}

fn view_roots(data: &Data, arg: &Value, join_arm_buffers: bool) -> Option<Vec<u16>> {
    // A SPAN is source position, not structure: the parser wraps a field access in one
    // and leaves a bare local unwrapped, which is why `pick(q, …)` was clean while
    // `pick(b.s, …)` leaked. Reading through it is safe because the bracket is emitted
    // from the SLOT list this returns — neither backend matches the argument value
    // again (`state/codegen.rs` builds its own `Var`, the C renders the slot's local), so a
    // span can never reach the emit.
    match arg.unspan() {
        Value::Var(v) => Some(vec![*v]),
        Value::Null => Some(Vec::new()),
        Value::If(_, then_v, else_v) => {
            let mut roots = view_roots(data, then_v, join_arm_buffers)?;
            roots.extend(view_roots(data, else_v, join_arm_buffers)?);
            Some(roots)
        }
        // A bare `{ v }` arm carries no ops of its own — the parser wraps an `if`'s
        // arms this way. A block with construction ops in it is a MINT, not a view,
        // and falls through to `None` above.
        Value::Block(bl)
            if join_arm_buffers && bl.name == crate::parser::Parser::JOIN_ARM_OWNER =>
        {
            match bl.operators.last().map(Value::unspan) {
                Some(Value::Var(buf)) => Some(vec![*buf]),
                _ => None,
            }
        }
        Value::Block(bl) if bl.operators.len() == 1 => {
            view_roots(data, &bl.operators[0], join_arm_buffers)
        }
        // After the call, a CALL ARGUMENT's block or insert has run, so its value is named by
        // its last operator: a literal's work variable (`{#Vector … _vec_1 }`), or the
        // projection a `match` arm ends in (`{ _mv_b = code.block; _mv_b[0].ops }`).  Read as a
        // mint, `last(match code { NdBlock { block } => block[0].ops, _ => [] })` left the
        // bracket incomplete and every fresh answer of `last` leaked (the self-hosted
        // elaborator's `text_instance_carried`, `fill_instance`; main, both backends).
        // `LOFT_NO_BLOCK_ARG_ROOT=1` reads them as mints again.
        Value::Block(bl)
            if join_arm_buffers
                && !bl.operators.is_empty()
                && !crate::env_once!(std::env::var_os("LOFT_NO_BLOCK_ARG_ROOT").is_some()) =>
        {
            view_roots(data, bl.operators.last()?, join_arm_buffers)
        }
        Value::Insert(ops)
            if join_arm_buffers
                && !ops.is_empty()
                && !crate::env_once!(std::env::var_os("LOFT_NO_BLOCK_ARG_ROOT").is_some()) =>
        {
            view_roots(data, ops.last()?, join_arm_buffers)
        }
        // The `!` unwrap's block (`{#ncr _ncr_N = <projection>; <null check>; _ncr_N }`): its
        // value is the projection it bound, checked and handed on — a view of the same roots.
        // Read as a mint it left the witness set incomplete, and the copy of a call taking it
        // kept every store the callee made (the self-hosted elaborator's
        // `return_ownership_round` passing `def.code[0]!`).  `LOFT_NO_NCR_ARG_ROOT=1` reads it
        // as a mint again.
        Value::Block(bl)
            if bl.name == "ncr"
                && !crate::env_once!(std::env::var_os("LOFT_NO_NCR_ARG_ROOT").is_some()) =>
        {
            let Some(Value::Var(t)) = bl.operators.last().map(Value::unspan) else {
                return None;
            };
            let bound = bl.operators.iter().find_map(|op| match op.unspan() {
                Value::Set(x, val) if x == t => Some(val.as_ref()),
                _ => None,
            })?;
            view_roots(data, bound, join_arm_buffers)
        }
        Value::Call(d, cargs) => {
            if cargs.is_empty() && data.def(*d).name() == "OpNullRefSentinel" {
                return Some(Vec::new());
            }
            // `v[i]` read as nullable (`OpGetVectorNullable`, the `!` unwrap's element read)
            // lies in `v`'s store as `OpGetVector`'s does.
            let nullable_element = data.def(*d).name() == "OpGetVectorNullable"
                && !crate::env_once!(std::env::var_os("LOFT_NO_NCR_ARG_ROOT").is_some());
            if !is_projection_op(data, *d) && !nullable_element {
                return None;
            }
            view_roots(data, cargs.first()?, join_arm_buffers)
        }
        _ => None,
    }
}

/// Can the @P290 bracket NAME the store this argument's value will lie in?
///
/// `false` means the witness set would read incomplete at this argument, and the caller then
/// keeps the conservative never-free answer — correct, but it copies the returned store and
/// orphans the one the callee minted, one record per call. The cure is to give the value a
/// NAME (bind it to a temp before the call), which is what `Scopes::scan_args` does; this is
/// the question it asks first.
///
/// One home for the question, because the answer must be the same one
/// [`protectable_ref_args`] will reach later — a hoist decided on a different reading would
/// either bind arguments nothing needed, or leave the leak it was meant to close.
///
/// Every op [`is_projection_op`] lists widens what this can name, so a precise witness and the
/// bind below are not rivals: the bind is what catches whatever the witness still cannot reach.
#[must_use]
pub fn bracket_can_name(data: &Data, arg: &Value) -> bool {
    arg_root_slots(data, arg).is_some()
}

/// Is `d_nr` a field/element PROJECTION — an op that READS a `DbRef` out of its first
/// argument and answers one living in that argument's store?
///
/// Each of the four offsets or indexes within a store somebody else owns and allocates
/// nothing: `OpGetField` moves within the record (`DbRef { store_nr, rec, pos: pos + off }`),
/// `OpGetVector` indexes within the vector's own store (its out-of-range sentinel preserves
/// `store_nr` too), `OpVectorRef` dereferences a linked element's record pointer, and
/// `OpGetRecord` looks a key up in a keyed collection.  For all four the root variable's
/// store IS the result's store, which is what makes a projection chain nameable by its root
/// and lets the @P290 bracket protect `pick(b.s, …)`, `pick(w[0], …)` and `pick(h[k], …)`.
///
/// `OpGetVectorNullable` and `OpVectorRefNullable` are the same `v[i]`, read without a line for
/// an index out of range because something guards the null (`@FR-E-Report`).  Which of the two a
/// site emits is no property of the place, so every reader here takes both: a list that left
/// the silent pair out let `if x == null` behind `x = v[i]` turn the copy `x` was due into a
/// view.  `LOFT_NO_SILENT_PLACE=1` leaves them out.
///
/// **The criterion is not "the return deps on parameter 0"**, which several more ops also
/// satisfy: `OpNewRecord` and `OpInsertVector` both answer a `DbRef` in argument 0's store
/// and are excluded, because they GROW that store rather than read it — a chain rooted at one
/// is a construction, and the readers below ask which container an existing view came out of.
///
/// One list, many readers, because the alternative is measured rather than hypothetical: a
/// list SHORT by `OpGetRecord` left `pick(h[k], …)` without a witness, so the caller kept the
/// conservative never-free answer and leaked one record per call at every keyed kind (hash /
/// sorted / index, both backends).  Among them are this bracket's [`view_root_slots`], the
/// parser's `Parser::projection_root_mut` (which inline container needs a name) and
/// [`projection_container_var`] (@PLN130 F2 — which container a view reads out of).  They ask different questions of the same shape;
/// keeping the shape in one place is what stops the answers drifting apart.
///
/// `OpRefFromChildRec` is the child record a struct field names — an out-of-line field's value
/// (`@FR-L-OutOfLine`) or a closure record — in argument 0's store: a READ, and an element-like
/// one, since the child is a record of its own.  A view of a child is therefore a view of its
/// host, and a null write to the field, which releases the child, disturbs it (`@FR-B-Disturb`).
#[must_use]
pub fn is_projection_op(data: &Data, d_nr: u32) -> bool {
    matches!(
        data.def(d_nr).name(),
        "OpGetField" | "OpGetVector" | "OpVectorRef" | "OpGetRecord" | "OpRefFromChildRec"
    ) || (matches!(
        data.def(d_nr).name(),
        "OpGetVectorNullable" | "OpVectorRefNullable"
    ) && !crate::env_once!(std::env::var_os("LOFT_NO_SILENT_PLACE").is_some()))
}

/// `@FR-B-View` — does op `d_nr` answer a place inside its first argument?  The projections of
/// [`is_projection_op`], the silent element reads whatever its switch says.
#[must_use]
pub fn names_a_place(data: &Data, d_nr: u32) -> bool {
    is_projection_op(data, d_nr)
        || matches!(
            data.def(d_nr).name(),
            "OpGetVectorNullable" | "OpVectorRefNullable"
        )
}

/// The container VARIABLE a projection chain ultimately reads out of — the ONE derivation of
/// *which container did this view come out of?*
///
/// `OpGetVector` / `OpVectorRef` are `v[i]`, `OpGetField` is `s.f`; all of them yield a `DbRef`
/// sharing `store_nr` with the container, which is what makes binding one a borrow rather than
/// an owner.  The whole chain is peeled, because a view can sit several levels down
/// (`outs[2].inner`): looking only at the outermost call's first argument finds another call.
///
/// A struct-ENUM base is peeled too.  A payload projection does not name its subject directly
/// — `sh.inner`, and a `match`/`is` payload binding, lower to `OpGetField(if <tag == Holder>
/// { sh } else { OpNullRefSentinel() }, …)` — so the chain bottomed out at `None` and no
/// reader could name the subject: the view-materialise walk saw no container to be disturbed,
/// and a payload view live across a reassignment of its subject was neither copied nor
/// reported, where the plain-struct twin is both.  Only the shape the lowering emits is
/// peeled — exactly one arm names a variable and the other is the null sentinel — so a user
/// `if` choosing between two containers still answers `None`.
///
/// `None` when the chain does not bottom out in a plain variable, notably a field of a CALL
/// result (`return mk().a.b`), whose base is a temporary rather than a container someone else
/// owns: materialising there is a different question.  Every caller then leaves the
/// binding exactly as it is rather than guessing.
///
/// The walk that NAMES a view to materialise (`scopes::base_container_var`) and the lowering
/// that COPIES it (`bind_lowering::first_arm`) both read this one loop: they must agree, or
/// the compiler reports a copy it did not make.
#[must_use]
pub fn projection_container_var(data: &Data, value: &Value) -> Option<u16> {
    projection_container_place(data, value).map(|(v, _)| v)
}

/// Is `value` a projection a record COPY can be read from: a chain rooted at a variable
/// ([`projection_container_var`]), or one rooted at a top-level constant
/// ([`projection_of_constant`])?  Both are places a plain bind views (`@FR-B-View-Base`), so
/// where the scope pass stripped the bind's deps both copy.  A part of a call's answer is a
/// place in the frame's own temporary ([`projects_from_call`]), and a part of what a choice
/// answers (`(v[0] ?? d).inner`) is a place on whichever arm ran ([`projects_from_choice`]).  The
/// arms that take that copy (`bind_lowering`, the C writer's `element_copy`) ask here, so the
/// roots cannot drift apart.
#[must_use]
pub fn is_copyable_projection(data: &Data, value: &Value) -> bool {
    projection_container_var(data, value).is_some()
        || projection_of_constant(data, value)
        || projects_from_call(data, value)
        || projects_from_choice(data, value)
}

/// `@FR-B-Copy`, `@FR-O-Complete` — is `value` a projection out of a CALL's answer, held in a
/// temporary of the frame's (`def(e, 0).list[0]`, the block `Parser::bind_inline_container`
/// makes; `(if c { mk(1) } else { mk(2) }).r`, `Parser::hold_projected`'s)?  A local with this
/// bind alone views the temporary; one that owns, because another bind of it is a copy, takes
/// a copy here too, or it and the temporary release one store.
///
/// Fallback (`false`): the call itself, and every other root.  `LOFT_NO_CALL_PART_COPY=1`
/// answers `false`.
#[must_use]
pub fn projects_from_call(data: &Data, value: &Value) -> bool {
    matches!(projected_source(data, value, false), Some(Value::Block(bl))
        if matches!(bl.name, "inline_container" | "inline ref" | "inline ref copy"))
        && !crate::env_once!(std::env::var_os("LOFT_NO_CALL_PART_COPY").is_some())
}

/// `@FR-B-View`, `@FR-B-Copy` — is `value` a projection out of a value CHOICE:
/// `(v[0] ?? d).inner`, `(if c { a } else { b }).inner`?  Its root is no variable
/// ([`projection_container_var`] answers `None`), and it is a place inside another record
/// whichever arm ran, so a local that owns takes a copy of it.
///
/// Fallback (`false`): the choice itself (no projection), whose arms each take a binding
/// (`Scopes::arm_bind`), and every other root.  `LOFT_NO_CHOICE_PLACE=1` answers `false`.
#[must_use]
pub fn projects_from_choice(data: &Data, value: &Value) -> bool {
    choice_projection(data, value, false)
}

/// [`projects_from_choice`], counting the two NULLABLE element reads as the projections they
/// are when `nullable_reads` — for the walk that only NAMES a place, as
/// [`view_source_place`] is to [`projection_container_place`].
#[must_use]
pub fn choice_projection(data: &Data, value: &Value, nullable_reads: bool) -> bool {
    projected_source(data, value, nullable_reads).is_some_and(|n| is_value_choice(data, n))
        && !crate::env_once!(std::env::var_os("LOFT_NO_CHOICE_PLACE").is_some())
}

/// What the projections of `value` are read out of: the first node below them that is none.
/// `None` when `value` itself is no projection.
pub(crate) fn projected_source<'a>(
    data: &Data,
    value: &'a Value,
    nullable_reads: bool,
) -> Option<&'a Value> {
    let mut cur = value.unspan();
    let mut projected = false;
    // A `!` unwrap peeled below: the element read it bound is checked non-null.
    let mut discharged = false;
    loop {
        if let Some(read) = borrowing_unwrap(cur) {
            discharged = true;
            cur = read.unspan();
            continue;
        }
        match cur {
            Value::Call(d, args)
                if !args.is_empty()
                    && (is_projection_op(data, *d)
                        || (nullable_reads || discharged) && names_a_place(data, *d)) =>
            {
                projected = true;
                discharged = false;
                cur = args[0].unspan();
            }
            _ => return projected.then_some(cur),
        }
    }
}

/// The read a `!` unwrap that BORROWS bound (`{ _ncr = v[i]; if …; _ncr }`): on the path that
/// survives the check the block's value is that read.  `None` for one whose type carries no
/// deps, a value of its own, and for every other node (`projection_walk_depth` says why).
#[must_use]
pub fn borrowing_unwrap(node: &Value) -> Option<&Value> {
    if let Value::Block(bl) = node.unspan()
        && bl.name == "ncr"
        && let Some(Value::Set(tmp, rhs)) = bl.operators.first().map(Value::unspan)
        && matches!(bl.operators.last().map(Value::unspan), Some(Value::Var(v)) if v == tmp)
        && !bl.result.depend().is_empty()
        && !crate::env_once!(std::env::var_os("LOFT_NO_DISCHARGED_PLACE").is_some())
    {
        Some(rhs)
    } else {
        None
    }
}

/// An `if`, or a value block that ends in one (a `??`, a `match`).  Statements spliced in front of
/// it are not the value: the scan writes the null of a literal arm's temporary there.  Nor is a
/// release after it, of a temporary the choice's own operands took (`f(mk()) ?? d`).
/// `LOFT_NO_SPLICED_CHOICE=1` reads the last statement whatever it is.
fn is_value_choice(data: &Data, node: &Value) -> bool {
    let spliced = || !crate::env_once!(std::env::var_os("LOFT_NO_SPLICED_CHOICE").is_some());
    match node.unspan() {
        Value::If(..) => true,
        Value::Insert(ops) => ops.last().is_some_and(|n| is_value_choice(data, n)) && spliced(),
        Value::Block(bl) => bl
            .operators
            .iter()
            .rev()
            .find(|op| !(spliced() && crate::op_sets::is_release_statement(data, op)))
            .is_some_and(|n| is_value_choice(data, n)),
        _ => false,
    }
}

/// Is `value` a projection read out of a top-level constant (`PTS[0]`, `PTS[1].x`)?  Its root
/// is the `OpConstRef` call, which names no variable, so [`projection_container_var`] cannot
/// answer for it; it is the same place to every rule all the same (`@FR-B-View-Base`, and
/// `@FR-H-WriteLocked-Static`: a part of a constant handed to a writing parameter is a
/// copy, as the whole is).
///
/// Fallback (`false`): the whole constant (no projection) is `Parser::is_const_view`'s
/// question, and any other root is not a constant.
#[must_use]
pub fn projection_of_constant(data: &Data, value: &Value) -> bool {
    let const_ref = data.def_nr("OpConstRef");
    let mut cur = value.unspan();
    let mut projected = false;
    loop {
        match cur {
            Value::Call(d, _) if *d == const_ref => return projected,
            Value::Call(d, args) if is_projection_op(data, *d) && !args.is_empty() => {
                projected = true;
                cur = args[0].unspan();
            }
            _ => return false,
        }
    }
}

/// The offset [`projection_container_place`] reports for a chain that projects through no
/// field, so the place is the variable itself.
pub const ANY_FIELD: u32 = u32::MAX;

/// The PLACE a projection ultimately reads out of: the base variable, and the byte OFFSET of
/// the field it projects through — [`ANY_FIELD`] when it projects through none.
///
/// [`projection_container_var`] is this answer with the offset dropped, and the offset is what
/// tells `w.a` from `w.b`.  Both are containers of their own that happen to share a parent
/// variable, and a disturbance of one does not end the places inside the other: reading the
/// parent alone shook every view rooted at it whichever field it named.
///
/// The offset comes from the LAST `OpGetField` before the base variable — `w.a[0]` is
/// `OpGetVector(OpGetField(w, 16, …), 88, idx)`, so the place is `(w, 16)` — and a chain with
/// no field read, `v[0]` on a local, is `(v, ANY_FIELD)`.  A RUN of field reads next to each
/// other answers the SUM of their offsets: `w.inner.a[0]` is `(w, off_inner + off_a)`, the
/// slot `a` occupies inside `w`'s record, because a struct member is laid out inside its owner.
/// What lies beyond an element read is in another record and is not added in.
#[must_use]
pub fn projection_container_place(data: &Data, value: &Value) -> Option<(u16, u32)> {
    projection_place_of(data, value, false).map(|(c, f, _, _)| (c, f))
}

/// [`projection_container_place`], counting the two NULLABLE element reads as the projections
/// they are — the answer for a reader that asks *"which place does this value READ OUT OF?"*
/// rather than *"may I trigger the deps proxy on it?"*.
///
/// The view-materialise walk is that reader: `@FR-N-Index` types `v[i]` as `τ?`, so a discharged
/// element read is the ordinary spelling of a projection and its container has to be nameable,
/// or the binding stays a live alias across a `remove` that renumbers it.  Nothing
/// here reaches the proxy: the walk only records which place a view names, and the copy that
/// pairs with it is emitted per ARM.
///
/// With [`is_projection_op`] taking both reads the two answer alike.
#[must_use]
pub fn view_source_place(data: &Data, value: &Value) -> Option<(u16, u32)> {
    projection_place_of(data, value, true).map(|(c, f, _, _)| (c, f))
}

/// [`view_source_place`] with the fact that tells a reference **TO** a container from one
/// **INTO** it: `true` when the chain read an ELEMENT out of the place, `false` when the
/// binding names the place itself.
///
/// `@FR-B-Ref-Alias`'s in-versus-to distinction needs this and the PLACE cannot carry it: a place
/// is one variable and one field OFFSET, so `d = &cv.data` and `e = cv.data[0]?` both answer
/// `(cv, off_data)`.  What separates them is `@FR-B-Disturb`'s growth — it moves every ELEMENT,
/// ending the second, while it only repoints the field SLOT the first re-reads.
///
/// It is a second fact rather than a reading of `nullable_reads`, which the same walk already
/// carries: that flag says WHICH OPS COUNT as projections at all (the two null-answering
/// element reads, where `is_projection_op` leaves them out), and both of its
/// settings admit element reads and field reads alike.  The two axes cross rather than nest.
#[must_use]
pub fn view_source_place_indexed(data: &Data, value: &Value) -> Option<((u16, u32), bool)> {
    projection_place_of(data, value, true).map(|(c, f, elems, _)| ((c, f), elems > 0))
}

/// [`view_source_place`] with the number of ELEMENT reads the chain crosses — the DEPTH of the
/// value below its root variable.  `w.a` is 0, `w.a[0]` 1, `vv[0][0]` 2.
///
/// `@FR-B-Disturb` ends the places INSIDE the container it disturbs, and a place says which
/// container only up to its root variable and the field run beside it: `vv[0]` and `vv[1]`
/// are both `(vv, ANY_FIELD)`.  The depth is what tells a view a growth of `vv[0]` moves
/// (`vv[0][0]`, depth 2 against the container's 1) from one it does not (`a = vv[0]`, which
/// names the element SLOT and re-reads the repointed handle — `@FR-B-View-Depth`'s cell A).
#[must_use]
pub fn view_source_place_depth(data: &Data, value: &Value) -> Option<((u16, u32), u8)> {
    projection_place_of(data, value, true).map(|(c, f, elems, _)| ((c, f), elems))
}

/// The LITERAL index of the element read nearest the root — `vv[1][j]` answers `1` — with the
/// field run between the root and that read (`w.rows[1]` reads its element out of `w.rows`),
/// or `None` when that read's index is computed, is a keyed lookup, or there is no element
/// read.  Two indices compare only when their runs agree: they then index one container.
///
/// What it is for is the one proof that two element places DIFFER: `vv[0]` and `vv[1]` are
/// both `(vv, ANY_FIELD)` at depth 1, so a growth of `vv[0]` reaches `e = vv[1][0]` by every
/// other test.  Both literal and different spares the view, the filter loft#1460 applies to
/// keys; `None` on either side means *could be the same element* and spares nothing.
#[must_use]
pub fn root_element_index(data: &Data, value: &Value) -> Option<(u32, i32)> {
    projection_place_of(data, value, true).and_then(|(_, _, _, idx)| idx)
}

/// The root variable and the offset of the field read NEAREST it — `g.h.c` is `(g, off_h)`,
/// where [`projection_container_place`] answers the slot `(g, off_h + off_c)`.
///
/// For a reader that matches the place against the `OpGetField` applied directly to the root
/// variable, which carries exactly that offset: `Parser::reads_place` asks whether a literal's
/// initialiser reads the field of the root its destination lies in.  Compared against the summed
/// slot, every read of `g.h.…` looked disjoint from a destination `g.h.c` and the literal stopped
/// staging what it reads.
#[must_use]
pub fn projection_root_field_place(data: &Data, value: &Value) -> Option<(u16, u32)> {
    projection_walk(data, value, false).map(|w| (w.0, w.4))
}

/// [`projection_container_place`] with the element-read depth [`view_source_place_depth`]
/// describes — for naming the CONTAINER an op disturbs, which is not a nullable read.
#[must_use]
pub fn projection_place_depth(data: &Data, value: &Value) -> Option<((u16, u32), u8)> {
    projection_place_of(data, value, false).map(|(c, f, elems, _)| ((c, f), elems))
}

/// The place of a CAPTURED record or collection, read through the pointer the closure record
/// holds (`OpGetDbRef(__closure, slot)`): the closure record's variable, and an offset whose
/// high half is the pointer's slot, so the fields of two captures never read as one place.
/// `None` for every other value.  `LOFT_NO_CAPTURE_PLACE=1` answers `None` for all.
#[must_use]
pub fn captured_place(data: &Data, value: &Value) -> Option<(u16, u32)> {
    if let Value::Call(d, args) = value.unspan()
        && data.def(*d).name() == "OpGetDbRef"
        && let [record, slot] = args.as_slice()
        && let (Value::Var(c), Value::Int(slot)) = (record.unspan(), slot.unspan())
        && !crate::env_once!(std::env::var_os("LOFT_NO_CAPTURE_PLACE").is_some())
    {
        capture_place(*c, *slot)
    } else {
        None
    }
}

/// The place [`captured_place`] answers for the capture at `slot` of the record `closure`.
pub(crate) fn capture_place(closure: u16, slot: i32) -> Option<(u16, u32)> {
    Some((closure, (u32::try_from(slot).ok()? + 1) << 16))
}

/// The one walk behind all three readers, so *what is a projection* has a single answer.
///
/// `nullable_reads` says whether the two null-answering element reads count as projections.
/// The third element of the answer counts the ELEMENT reads the chain crosses (0 for a chain
/// of field reads only), and the fourth is [`root_element_index`]'s literal — carried in the return rather than through an out-parameter, because
/// every caller wants it or discards it explicitly, and two spellings of one walk is how this
/// function came to exist twice.
fn projection_place_of(
    data: &Data,
    value: &Value,
    nullable_reads: bool,
) -> Option<(u16, u32, u8, Option<(u32, i32)>)> {
    projection_walk(data, value, nullable_reads).map(|w| (w.0, w.1, w.2, w.3))
}

/// The temp, what it was read out of, and the tail of the block a member of a tuple's member is
/// lowered to: `t.0.1` is `{ w = t.0; w.1 }`, where the read is itself a member of a tuple.  A
/// tuple a call answers has no other name, so its members are no place of the program's.
pub(crate) fn nested_member_read(value: &Value) -> Option<(u16, &Value, &Value)> {
    let Value::Block(bl) = value.unspan() else {
        return None;
    };
    let [first, tail] = bl.operators.as_slice() else {
        return None;
    };
    let Value::Set(tmp, read) = first.unspan() else {
        return None;
    };
    let member = matches!(read.unspan(), Value::TupleGet(..)) || nested_member_read(read).is_some();
    (bl.name == "tuple_tmp" && member).then_some((*tmp, &**read, tail))
}

/// [`projection_place_of`] with a fifth answer: the offset of the field read NEAREST the root
/// alone, not summed with the run it sits in (`g.h.c` answers `off_h`).
///
/// Fallback (`None`, including `depth > 8` across recursive `-> &T` calls): a cyclic or non-projection
/// expression has no bounded static field path; every caller handles `None` conservatively (whole
/// container confinement/disturbance rather than narrowing to one field).
fn projection_walk(
    data: &Data,
    value: &Value,
    nullable_reads: bool,
) -> Option<(u16, u32, u8, Option<(u32, i32)>, u32)> {
    projection_walk_depth(data, value, nullable_reads, 0)
}

#[expect(
    clippy::too_many_lines,
    reason = "single projection loop across field, element, and place-return hops"
)]
fn projection_walk_depth(
    data: &Data,
    value: &Value,
    nullable_reads: bool,
    depth: u8,
) -> Option<(u16, u32, u8, Option<(u32, i32)>, u32)> {
    if depth > 8 {
        return None;
    }
    let mut cur = value;
    let mut field = ANY_FIELD;
    let mut nearest = ANY_FIELD;
    // How many ELEMENT reads the chain crosses.  Counted by the element-reading ops below and
    // never reset: one element read anywhere in the chain means the value lives at a position
    // the container can move, and each further one is a container inside an element.
    let mut elems: u8 = 0;
    // Whether the step walked last was a FIELD read.  Consecutive field reads stay inside ONE
    // record — a struct member is laid out inside its owner — so their offsets ADD, exactly as
    // the runtime's `OpGetField` adds them to the `DbRef`'s position: `o.inner.a` is the slot at
    // `off_inner + off_a` of `o`'s record, a different slot from `o.inner.b`.  Keeping only the
    // field nearest the root gave both `(o, off_inner)`, so disturbing one sibling ended the
    // places inside the other (`@FR-B-Disturb` leaves a sibling field untouched).  An element read starts a new record, and a field
    // run on the far side of it is not added to this one.
    let mut in_run = false;
    // The literal index of the element read walked LAST, which is the one nearest the root,
    // and the field run walked since it — which, at the root, is the run that read indexes.
    let mut root_index: Option<i32> = None;
    let mut run_since_elem = ANY_FIELD;
    // The temps a `nullable_slot_read` block on the chain binds, each read as the value it
    // was bound to.
    let mut slot_reads: Vec<(u16, &Value)> = Vec::new();
    // Set by a `!` unwrap's block peeled below: the read it bound is checked non-null.
    let mut discharged = false;
    loop {
        // `@FR-B-OutOfLine`, C18 step 5b — the tag read of a child slot below another
        // (`t.left.left.left`) names its slot into a temp first (`Parser::emit_nullable_slot_read`)
        // and reads the payload through it: the place is the one the temp was bound to, so the
        // walk goes on through the block's tail and, at the temp, through its binding.
        if let Value::Block(bl) = cur.unspan()
            && bl.name == "nullable_slot_read"
            && let [Value::Set(tmp, read), tail] = bl.operators.as_slice()
            && !crate::env_once!(std::env::var_os("LOFT_NO_SLOT_READ_PLACE").is_some())
        {
            slot_reads.push((*tmp, read));
            cur = tail;
            continue;
        }
        // `@FR-B-Copy` — a member of a member (`t.0.1`) reads the inner tuple into a temp first
        // (`tuple_tmp`): the place is a part of the tuple the temp was read out of (loft#3129).
        if let Some((tmp, read, tail)) = nested_member_read(cur) {
            slot_reads.push((tmp, read));
            cur = tail;
            continue;
        }
        if let Value::If(_, t, e) = cur.unspan()
            && let Some(v) = variant_check_subject(data, t, e)
        {
            return Some((
                v,
                field,
                elems,
                root_index.map(|i| (run_since_elem, i)),
                nearest,
            ));
        }
        // A tagged `__nullable<S>` slot's read is the slot's payload when present: the view
        // lives at that payload, a place inside the slot's holder (`@FR-L-Null-Tag`), so a
        // write to the slot disturbs it as it does any field (`@FR-B-Disturb`).
        if let Value::If(c, t, e) = cur.unspan()
            && let Some(payload) = tag_read_payload(data, c, t, e)
        {
            cur = payload;
            continue;
        }
        if let Some(inner) = Value::place_ref_call_inner(cur) {
            cur = inner;
            continue;
        }
        // @FR-B-RefType-Return — an `ncr` `!`-unwrap around a place-returning call
        // (`maybe_first(s)!` lowers to `{ _ncr = maybe_first(s); if ...; _ncr }`) yields the
        // call's own place on the surviving path.
        if let Value::Block(bl) = cur.unspan()
            && bl.name == "ncr"
            && let Some(Value::Set(tmp, rhs)) = bl.operators.first().map(Value::unspan)
            && matches!(bl.operators.last().map(Value::unspan), Some(Value::Var(v)) if v == tmp)
        {
            let inner_rhs = Value::place_ref_call_inner(rhs).unwrap_or(rhs);
            if matches!(inner_rhs.unspan(), Value::Call(d, _)
                if (*d as usize) < data.definitions.len() && data.def(*d).returned_ref)
            {
                cur = inner_rhs;
                continue;
            }
            // `@FR-B-View`, `@FR-B-Disturb` — any other `!` unwrap that BORROWS (its type carries
            // deps) is the read it bound: on the path that survives the check its value IS that
            // read, so `d[i]!.code[0]` names the place `d[i].code[0]` does, `h[k]!.f` the one
            // `h[k].f` does.  The nullable element read the block discharges is the dense one
            // there, so it counts as a projection on the strict walk too (`discharged`).
            // Unpeeled, a view bound or a write made through `!` named no container, so an
            // overwrite, a growth or a removal of the field never reached the view, and it read
            // the new value or a released one (loft#2932).  An unwrap with no deps took its
            // value into a store of its own (`t!.left!` of an out-of-line child): a fresh value,
            // not a place, and read as one its binding copied it a second time and the C
            // backend left the first copy unreleased.  `LOFT_NO_DISCHARGED_PLACE=1` leaves every
            // such block naming no place.
            if !bl.result.depend().is_empty()
                && !crate::env_once!(std::env::var_os("LOFT_NO_DISCHARGED_PLACE").is_some())
            {
                cur = rhs;
                discharged = true;
                continue;
            }
        }
        // `@FR-B-Copy` — a TUPLE local's member is a place inside the tuple, as a field is
        // inside a record: a chain that reaches `t.i` projects off `t` (`classify`'s `TupleGet`
        // arm answers the same `Borrowed { base: t }`).  Unanswered, `h = t.0` and
        // `c = t.0.v` named no container, so no write through them took the copy and the
        // binding stayed an alias of the member (loft#2880).  The member index is not added:
        // two members of one tuple read as one place, which can only take a copy more.
        if let Value::TupleGet(t, _) = cur.unspan()
            && !crate::env_once!(std::env::var_os("LOFT_NO_TUPLE_MEMBER_PLACE").is_some())
        {
            if let Some((_, read)) = slot_reads.iter().find(|(tmp, _)| tmp == t) {
                cur = read;
                continue;
            }
            return Some((
                *t,
                field,
                elems,
                root_index.map(|i| (run_since_elem, i)),
                nearest,
            ));
        }
        let Value::Call(d, args) = cur.unspan() else {
            return None;
        };
        let name = data.def(*d).name();
        // `@FR-B-Disturb` over `@FR-L-CapHeap` — a captured record is a container its fields are
        // places in, as a parameter is.  Unanswered, `x = h.v; h.v = h.w` in a closure left `x`
        // a view of what it overwrote.
        if (elems > 0 || field != ANY_FIELD)
            && let Some((c, base)) = captured_place(data, cur)
        {
            let at = |f: u32| if f == ANY_FIELD { ANY_FIELD } else { base + f };
            return Some((
                c,
                if field == ANY_FIELD { base } else { at(field) },
                elems,
                root_index.map(|i| {
                    (
                        if run_since_elem == ANY_FIELD {
                            base
                        } else {
                            at(run_since_elem)
                        },
                        i,
                    )
                }),
                at(nearest),
            ));
        }
        if name == "OpWalkVec" {
            match args
                .first()
                .map(|a| discharged_variable(a).unwrap_or(a.unspan()))
            {
                Some(Value::Var(c)) if elems > 0 || field != ANY_FIELD => {
                    return Some((
                        *c,
                        field,
                        elems,
                        root_index.map(|i| (run_since_elem, i)),
                        nearest,
                    ));
                }
                Some(Value::Var(_)) | None => return None,
                Some(inner) => {
                    cur = inner;
                    continue;
                }
            }
        }
        // Peel `OpRefFromChildRec` around an out-of-line `-> &Tree?` call (`returned_ref`), and
        // `OpSlotTag` around a non-null field projection; plain `OpRefFromChildRec(OpGetField(...))`
        // stays `None` here so `@FR-B-OutOfLine`'s dedicated child-record rules handle it.
        if name == "OpRefFromChildRec"
            && let Some(inner) = args.first()
            && matches!(inner.unspan(), Value::Call(cd, _)
                if (*cd as usize) < data.definitions.len() && data.def(*cd).returned_ref)
        {
            cur = inner;
            continue;
        }
        if name == "OpSlotTag"
            && let Some(inner) = args.first()
            && !holds_no_store(data, inner)
        {
            if !matches!(inner.unspan(), Value::Call(cd, _)
                if (*cd as usize) < data.definitions.len() && data.def(*cd).returned_ref)
            {
                elems = elems.saturating_add(1);
                in_run = false;
            }
            cur = inner;
            continue;
        }
        if data.def(*d).returned_ref {
            return place_return_walk(
                data,
                *d,
                args,
                nullable_reads,
                field,
                elems,
                in_run,
                root_index,
                run_since_elem,
                nearest,
                depth + 1,
            );
        }
        let projects = if nullable_reads || discharged {
            names_a_place(data, *d)
        } else {
            is_projection_op(data, *d)
        };
        discharged = false;
        if !projects {
            return None;
        }
        // Everything that projects and is not the FIELD read reads an element: `v[i]` in its
        // four spellings and a keyed point lookup.  Written as the complement of `OpGetField`
        // rather than as its own list, so an op added to `is_projection_op` counts as an
        // element read by DEFAULT — the conservative direction, because a place read as
        // indexed keeps today's answer, while one missed from an explicit list would be
        // treated as naming the container whole and spared a disturbance that reaches it.
        if name == "OpGetField" {
            if let Some(Value::Int(off)) = args.get(1).map(Value::unspan) {
                let off = *off as u32;
                nearest = off;
                field = if in_run && field != ANY_FIELD {
                    field + off
                } else {
                    off
                };
            }
            if let Some(Value::Int(off)) = args.get(1).map(Value::unspan) {
                run_since_elem = if run_since_elem == ANY_FIELD {
                    *off as u32
                } else {
                    run_since_elem + *off as u32
                };
            }
            in_run = true;
        } else {
            elems = elems.saturating_add(1);
            in_run = false;
            // `v[i]` in its four spellings carries the index LAST; a keyed lookup has keys.
            root_index = match (name, args.last().map(Value::unspan)) {
                ("OpGetRecord", _) => None,
                (_, Some(Value::Int(i))) => Some(*i),
                _ => None,
            };
            run_since_elem = ANY_FIELD;
        }
        match args
            .first()
            .map(|a| discharged_variable(a).unwrap_or(a.unspan()))
        {
            Some(Value::Var(c)) => {
                if let Some((_, read)) = slot_reads.iter().find(|(t, _)| t == c) {
                    cur = read;
                    continue;
                }
                return Some((
                    *c,
                    field,
                    elems,
                    root_index.map(|i| (run_since_elem, i)),
                    nearest,
                ));
            }
            Some(inner) => cur = inner,
            None => return None,
        }
    }
}

/// `@FR-B-RefType-Return` — compose the outer projection chain (`outer_field`, `outer_elems`, …)
/// with a place-returning call `fn_nr(args)` by resolving the callee's return projection(s) on
/// its borrowed parameter and substituting `args[param_idx]`.
#[expect(
    clippy::too_many_arguments,
    reason = "carries and composes projection_walk's 5-tuple accumulator"
)]
fn place_return_walk(
    data: &Data,
    fn_nr: u32,
    args: &[Value],
    nullable_reads: bool,
    outer_field: u32,
    outer_elems: u8,
    outer_in_run: bool,
    outer_root_idx: Option<i32>,
    outer_run_since_elem: u32,
    outer_nearest: u32,
    depth: u8,
) -> Option<(u16, u32, u8, Option<(u32, i32)>, u32)> {
    if depth > 8 {
        return None;
    }
    let def = data.def(fn_nr);
    let p = returned_param(def);
    let mut arg = args.get(p as usize)?.unspan();
    if let Value::Call(cs, cargs) = arg
        && data.def(*cs).name() == "OpCreateStack"
        && let Some(first) = cargs.first()
    {
        arg = first.unspan();
    }
    // Collect the callee's return projections rooted at parameter `p`.  Inside a `-> &T` body, a
    // `!`-discharged index read (`self.rows[r]!`) lowers to an `ncr` block over
    // `OpGetVectorNullable`, which is guaranteed non-null on the returning path.
    let callee_places = callee_return_places(data, fn_nr, true, depth);
    let (cal_field, cal_elems, cal_idx, cal_nearest) = if callee_places.is_empty() {
        // Whole parameter returned (`fn id(e: &Enemy) -> &Enemy { e }`), or body not yet parsed.
        (ANY_FIELD, 0u8, None, ANY_FIELD)
    } else {
        let first = callee_places[0];
        let same_field = callee_places.iter().all(|x| x.0 == first.0);
        let max_elems = callee_places.iter().map(|x| x.1).max().unwrap_or(0);
        let idx = if callee_places.len() == 1 {
            first.2
        } else {
            None
        };
        let f = if same_field { first.0 } else { ANY_FIELD };
        let nr = if callee_places.iter().all(|x| x.3 == first.3) {
            first.3
        } else {
            ANY_FIELD
        };
        (f, max_elems, idx, nr)
    };
    // Combine callee projection with outer projection: `first(s).hp` = `s.<cal>.hp`.
    let comb_elems = cal_elems.saturating_add(outer_elems);
    let comb_field = if cal_elems > 0 {
        cal_field
    } else {
        match (cal_field, outer_field) {
            (ANY_FIELD, o) => o,
            (c, ANY_FIELD) => c,
            (c, o) if outer_in_run => c + o,
            (c, _) => c,
        }
    };
    let comb_nearest = if cal_nearest != ANY_FIELD {
        cal_nearest
    } else if cal_elems == 0 {
        outer_nearest
    } else {
        ANY_FIELD
    };
    let comb_idx = if cal_elems > 0 {
        cal_idx
    } else {
        outer_root_idx.map(|i| {
            let r = match (cal_field, outer_run_since_elem) {
                (ANY_FIELD, o) => o,
                (c, ANY_FIELD) => c,
                (c, o) => c + o,
            };
            (r, i)
        })
    };
    // Now compose with `arg` in the caller's frame.
    let arg_unwrapped = discharged_variable(arg).unwrap_or(arg);
    if let Value::Var(c) = arg_unwrapped {
        return Some((*c, comb_field, comb_elems, comb_idx, comb_nearest));
    }
    let (base_c, base_f, base_elems, base_idx, base_nearest) =
        projection_walk_depth(data, arg_unwrapped, nullable_reads, depth + 1)?;
    let final_elems = base_elems.saturating_add(comb_elems);
    let final_field = if base_elems > 0 {
        base_f
    } else {
        match (base_f, comb_field) {
            (ANY_FIELD, o) => o,
            (b, ANY_FIELD) => b,
            (b, o) => b + o,
        }
    };
    let final_nearest = if base_nearest != ANY_FIELD {
        base_nearest
    } else if base_elems == 0 {
        comb_nearest
    } else {
        ANY_FIELD
    };
    let final_idx = if base_elems > 0 {
        base_idx
    } else {
        comb_idx.map(|(r, i)| {
            let nr = match (base_f, r) {
                (ANY_FIELD, o) => o,
                (b, ANY_FIELD) => b,
                (b, o) => b + o,
            };
            (nr, i)
        })
    };
    Some((base_c, final_field, final_elems, final_idx, final_nearest))
}

/// The parameter a place-returning function's answer lies in.
pub(crate) fn returned_param(def: &crate::data::Definition) -> u16 {
    if def.returned_ref_param == u16::MAX {
        def.returned().depend().first().copied().unwrap_or(0)
    } else {
        def.returned_ref_param
    }
}

/// [`collect_callee_param_projections`] for place-returning function `d`'s own answer, read from
/// its header where `d` is placed from one (@PLN249 B10).
pub(crate) fn callee_return_places(
    data: &Data,
    d: u32,
    nullable_reads: bool,
    depth: u8,
) -> Vec<(u32, u8, Option<(u32, i32)>, u32)> {
    if let Some(fact) = crate::scopes::placed_fact(data, d, crate::scopes::FACT_RETURN_PLACES) {
        return decode_return_places(fact.unwrap_or("/"), nullable_reads);
    }
    let def = data.def(d);
    let def_body = data.body(d);
    let mut out = Vec::new();
    collect_callee_param_projections(
        data,
        def_body.code(),
        returned_param(def),
        nullable_reads,
        depth,
        &mut out,
    );
    out
}

/// @PLN249 B10 — [`collect_callee_param_projections`]'s answer for place-returning loft function
/// `d`, which a caller composes with its own projection (`first(s).hp`): the leaves without and
/// with the nullable reads, `/`-separated, each `field,elems,idx,nearest`.  Taken at call depth
/// 1, the depth a caller's own projection asks at; the depth only caps a chain of nine.
pub(crate) fn return_places_fact(data: &Data, d: u32) -> Option<String> {
    let def = data.def(d);
    let def_body = data.body(d);
    if !def.returned_ref || !data.has_loft_body(d) {
        return None;
    }
    let p = returned_param(def);
    let side = |nullable: bool| {
        let mut v = Vec::new();
        collect_callee_param_projections(data, def_body.code(), p, nullable, 1, &mut v);
        v.iter()
            .map(|(f, e, i, n)| {
                let i = i.map_or_else(|| "-".to_string(), |(a, b)| format!("{a}:{b}"));
                format!("{f},{e},{i},{n}")
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    Some(format!("{}/{}", side(false), side(true)))
}

/// [`return_places_fact`] read back: the leaves for `nullable_reads`.
fn decode_return_places(
    fact: &str,
    nullable_reads: bool,
) -> Vec<(u32, u8, Option<(u32, i32)>, u32)> {
    let (dense, nullable) = fact.split_once('/').unwrap_or((fact, ""));
    let side = if nullable_reads { nullable } else { dense };
    side.split(' ')
        .filter_map(|e| {
            let mut it = e.split(',');
            let f = it.next()?.parse().ok()?;
            let el = it.next()?.parse().ok()?;
            let i = it.next()?;
            let i = if i == "-" {
                None
            } else {
                let (a, b) = i.split_once(':')?;
                Some((a.parse().ok()?, b.parse().ok()?))
            };
            Some((f, el, i, it.next()?.parse().ok()?))
        })
        .collect()
}

/// `@FR-B-RefType-Return` — collect `(field, elems, root_idx, nearest)` for every non-null return
/// leaf of `code` rooted at parameter slot `param_var`.
pub(crate) fn collect_callee_param_projections(
    data: &Data,
    code: &Value,
    param_var: u16,
    nullable_reads: bool,
    call_depth: u8,
    out: &mut Vec<(u32, u8, Option<(u32, i32)>, u32)>,
) {
    if call_depth > 8 {
        return;
    }
    let mut env: Vec<(u16, &Value)> = Vec::new();
    if let Value::Block(bl) = code.unspan() {
        for op in &bl.operators {
            if let Value::Set(v, rhs) = op.unspan() {
                env.push((*v, rhs));
            }
        }
        if let Some(tail) = bl
            .operators
            .iter()
            .rev()
            .find(|o| !matches!(o.unspan(), Value::Line(_)))
            && !matches!(tail.unspan(), Value::Return(_))
        {
            collect_leaf_param_proj(
                data,
                tail,
                param_var,
                nullable_reads,
                &env,
                call_depth,
                0,
                out,
            );
        }
    }
    code.walk(&mut |n| {
        if let Value::Return(inner) = n.unspan() {
            collect_leaf_param_proj(
                data,
                inner,
                param_var,
                nullable_reads,
                &env,
                call_depth,
                0,
                out,
            );
        }
    });
}

#[expect(
    clippy::too_many_lines,
    reason = "recursively collects callee return projections across branches and blocks"
)]
#[expect(
    clippy::too_many_arguments,
    reason = "keeps inter-frame call_depth separate from intra-frame AST wrapper step"
)]
fn collect_leaf_param_proj<'a>(
    data: &Data,
    val: &'a Value,
    param_var: u16,
    nullable_reads: bool,
    env: &[(u16, &'a Value)],
    call_depth: u8,
    step: u8,
    out: &mut Vec<(u32, u8, Option<(u32, i32)>, u32)>,
) {
    if step > 12 {
        return;
    }
    match val.unspan() {
        Value::Null => {}
        Value::If(_, t, e) => {
            collect_leaf_param_proj(
                data,
                t,
                param_var,
                nullable_reads,
                env,
                call_depth,
                step + 1,
                out,
            );
            collect_leaf_param_proj(
                data,
                e,
                param_var,
                nullable_reads,
                env,
                call_depth,
                step + 1,
                out,
            );
        }
        Value::Block(bl) => {
            let mut inner_env = env.to_vec();
            for op in &bl.operators {
                if let Value::Set(v, rhs) = op.unspan() {
                    inner_env.push((*v, rhs));
                }
            }
            if let Some(tail) = bl
                .operators
                .iter()
                .rev()
                .find(|o| !matches!(o.unspan(), Value::Line(_)))
            {
                collect_leaf_param_proj(
                    data,
                    tail,
                    param_var,
                    nullable_reads,
                    &inner_env,
                    call_depth,
                    step + 1,
                    out,
                );
            }
        }
        Value::Insert(ops) => {
            let mut inner_env = env.to_vec();
            for op in ops {
                if let Value::Set(v, rhs) = op.unspan() {
                    inner_env.push((*v, rhs));
                }
            }
            if let Some(tail) = ops
                .iter()
                .rev()
                .find(|o| !matches!(o.unspan(), Value::Line(_)))
            {
                collect_leaf_param_proj(
                    data,
                    tail,
                    param_var,
                    nullable_reads,
                    &inner_env,
                    call_depth,
                    step + 1,
                    out,
                );
            }
        }
        Value::Var(v) => {
            if *v == param_var {
                out.push((ANY_FIELD, 0, None, ANY_FIELD));
            } else if let Some((_, rhs)) = env.iter().rev().find(|(x, _)| x == v) {
                collect_leaf_param_proj(
                    data,
                    rhs,
                    param_var,
                    nullable_reads,
                    env,
                    call_depth,
                    step + 1,
                    out,
                );
            }
        }
        other => {
            // Handle `OpGetStackRef(OpVarRef(p), 0)` / `OpVarRef(p)` (`&` parameter or `_plink` forward).
            if let Value::Call(d, args) = other {
                let nm = data.def(*d).name();
                if matches!(nm, "OpVarRef" | "OpGetStackRef" | "OpGetSlotRef")
                    && let Some(first) = args.first()
                {
                    collect_leaf_param_proj(
                        data,
                        first,
                        param_var,
                        nullable_reads,
                        env,
                        call_depth,
                        step + 1,
                        out,
                    );
                    return;
                }
            }
            if let Some((c, f, el, idx, nr)) =
                projection_walk_depth(data, other, nullable_reads, call_depth + 1)
            {
                if c == param_var {
                    out.push((f, el, idx, nr));
                } else if let Some((_, rhs)) = env.iter().rev().find(|(x, _)| *x == c)
                    && let Some((bc, bf, bel, bidx, bnr)) =
                        projection_walk_depth(data, rhs, nullable_reads, call_depth + 1)
                    && bc == param_var
                {
                    let tf = if bel > 0 {
                        bf
                    } else {
                        match (bf, f) {
                            (ANY_FIELD, o) => o,
                            (b, ANY_FIELD) => b,
                            (b, o) => b + o,
                        }
                    };
                    out.push((
                        tf,
                        bel.saturating_add(el),
                        if bel > 0 { bidx } else { idx },
                        if bnr == ANY_FIELD { nr } else { bnr },
                    ));
                }
            }
        }
    }
}

/// The VARIABLE a bare-variable discharge answers — `x` in `x!`, `x ?? return`, `x ?? break` —
/// or `None` when `v` is not one.
///
/// The parser lowers such a discharge to an `ncr` block of exactly two statements,
/// `{ if <x is absent> { <exit> }; x }` (`null_coalesce_exit`, loft#2298: a variable is tested
/// and answered as itself, with no temp).  Every exit diverges, so the block's value is `x` on
/// every path that has one — the same `DbRef`, not a copy — and a projection through it reads
/// `x`'s place exactly as `x.f` does (`(B-View)`).  Read as anything else, `x!.f` named no
/// container: a reassignment of `x` while the view lived disturbed nothing, and the view kept
/// reading the record the reassignment released (loft#2447, both backends).
///
/// Recognised by what the builder BUILDS — the block's name, its two statements, the `if`
/// with no else — never by a looser shape: the temp form (`{ ncr_N = e; if …; ncr_N }`) binds
/// an owned value and is not a place of anything, and a value-`if` (`a?` on a nullable
/// parameter) has an arm that mints.
#[must_use]
pub(crate) fn discharged_variable(v: &Value) -> Option<&Value> {
    let Value::Block(bl) = v.unspan() else {
        return None;
    };
    match bl.operators.as_slice() {
        [test, tail]
            if bl.name == "ncr"
                && matches!(test.unspan(), Value::If(_, _, e) if matches!(e.unspan(), Value::Null))
                && matches!(tail.unspan(), Value::Var(_)) =>
        {
            Some(tail.unspan())
        }
        _ => None,
    }
}

/// The local a `?` on a whole local reads where it is present: `if <x is present> { x } else
/// { <a value of its own> }`.  On the other path the value lies in no place of the program.
#[must_use]
pub(crate) fn defaulted_local<'v>(data: &Data, v: &'v Value) -> Option<&'v Value> {
    let Value::If(test, present, _) = v.unspan() else {
        return None;
    };
    let (Value::Call(d, args), Value::Var(local)) = (test.unspan(), present.unspan()) else {
        return None;
    };
    (data.def(*d).name() == "OpConvBoolFromRef"
        && matches!(args.first().map(Value::unspan), Some(Value::Var(t)) if t == local))
    .then(|| present.unspan())
}

/// The present arm of a tagged nullable slot's read ([`crate::data::tag_read_payload`]).
pub(crate) use crate::data::tag_read_payload;

/// The subject of a VARIANT-CHECK `if` — the shape a struct-enum payload projection wraps its
/// base in: one arm is the subject variable, the other `OpNullRefSentinel()`.
///
/// BOTH arms are tested, and the sentinel one by the OP IT CALLS rather than by "not a
/// variable".  A loose reading claims user nodes: `a?` discharging a nullable parameter lowers
/// to `if a.rec != 0 { a } else { <mint> }`, which also has one `Var` arm — reading that as a
/// projection base changed a generic's return delivery from an adopt to a copy nobody freed,
/// one leaked record per call (caught by `tests/scripts/1026-generic-discharged-null-return`
/// under the wrap harness's leak gate).  Recognise a lowering by what
/// it BUILDS, never by node shape alone.
pub(crate) fn variant_check_subject(
    data: &Data,
    then_arm: &Value,
    else_arm: &Value,
) -> Option<u16> {
    let named = |v: &Value| match v.unspan() {
        Value::Var(c) => Some(*c),
        _ => None,
    };
    let sentinel = |v: &Value| {
        matches!(v.unspan(), Value::Call(d, args)
            if args.is_empty() && data.def(*d).name() == "OpNullRefSentinel")
    };
    match (named(then_arm), named(else_arm)) {
        (Some(v), None) if sentinel(else_arm) => Some(v),
        (None, Some(v)) if sentinel(then_arm) => Some(v),
        _ => None,
    }
}

/// loft#981 / loft#982 — may this call site set `OpCopyRecord`'s `0x8000` source-free
/// bit on the store a call returned?
///
/// Yes for a return that borrows nothing (unchanged: the callee minted it and nobody
/// else owns it), and yes for a BORROWED-VIEW return whose every ref argument this
/// site protects — see [`protectable_ref_args`] for why the bracket is what decides
/// the borrow/owned split at runtime. No otherwise.
#[must_use]
pub fn call_return_frees_source(data: &Data, d_nr: u32, call: &Value) -> bool {
    // loft#1245 — both spellings, for the reason on [`protectable_ref_args`]: this gate
    // and that witness set are two reads of ONE fact at opposite ends of the same emitted
    // sequence, so a spelling one of them cannot see is a spelling neither can.
    if !matches!(call.unspan(), Value::Call(_, _) | Value::CallRef(_, _)) {
        return false;
    }
    let Some(fn_nr) = callee_of(data, d_nr, call) else {
        return false;
    };
    // loft#1114 / loft#1245 — a CAPTURING fn-ref never source-frees.  `returns_borrowed_view`
    // reads a HIDDEN-only return dep as "the callee minted this, the caller adopts", which is
    // right for `ref_return`'s `__ref_N` and a text work buffer and WRONG for `__closure`:
    // that record is the caller's, so a lambda handing back what it CAPTURED hands back a
    // store the outer scope still owns.  Freeing it releases a live variable — the capture
    // reads poison on the next access, which is loft#1114's exact fault.
    //
    // The @P290 bracket cannot rescue this one: it witnesses ARGUMENTS, and a capture is not
    // an argument, so there is no witness to name.  Declining the free is therefore the
    // conservative answer and deliberately keeps the pre-existing leak on the minting arm of
    // a capturing lambda — a leak is recoverable where a premature free is not, and the bind
    // still COPIES, so `(B-Copy)` holds either way.
    //
    // loft#1485 — asked through [`callref_capture_blocks`] rather than the bare
    // [`callref_captures`], because *does this closure hold a store* stopped being the same
    // question as *can what comes back BE that store*.  A capture-viewing return now
    // materialises before it escapes (`classify_reference_delivery`'s capture leg), so the
    // callee hands back a copy and its return summary says so — names only hidden buffers,
    // never `__closure`.  The refined predicate already reads exactly that summary and was
    // written for the same distinction one shape over (a `??` over a captured collection,
    // whose chosen arm is copied into the caller's `__retbuf`).  Left on the crude one, the
    // copy is made and then owned by nobody: 70000 calls exhausted the store table on
    // `1248-a-capture-that-cannot-be-borrowed-from-does-not-decline-the-lift`.
    if callref_captures(data, d_nr, call) && capture_can_be_returned(data, d_nr, call) {
        return false;
    }
    // `@FR-O-Move`, @PLN239 P4 S6a — a callee that never mints answers a store a caller
    // holds on every path (`Own::Borrowed` of a visible parameter): the copy has nothing of
    // its own to free, so the bit is off and no bracket has a free to refuse.
    if never_mints(data, fn_nr) {
        return false;
    }
    !may_return_a_borrow(data, fn_nr) || protectable_ref_args(data, d_nr, call).1
}

/// Does `fn_nr` answer, on every path, a store its caller holds — never one it made
/// (`Own::Borrowed` of a visible parameter)?  `LOFT_NO_STATIC_SOURCE_FREE=1` answers no.
#[must_use]
pub fn never_mints(data: &Data, fn_nr: u32) -> bool {
    if crate::keys::static_source_free_off() {
        return false;
    }
    // @PLN249 B10 — a function placed from its header answers what its body answered where it
    // was compiled; its exits are not here to read.
    if data.bodied_elsewhere.contains(&fn_nr) {
        return data.never_mints_elsewhere.contains(&fn_nr);
    }
    let Own::Borrowed { base } = return_ownership(data, fn_nr) else {
        return false;
    };
    let def = data.def(fn_nr);
    let def_body = data.body(fn_nr);
    let attrs = def.attributes();
    // `u16::MAX`: one of several parameters, each exit its own (a value `if` over two is a join
    // the return copies, which the oracle reads as owned).
    if base != u16::MAX && (usize::from(base) >= attrs.len() || attrs[usize::from(base)].hidden) {
        return false;
    }
    // The oracle reads a returned local as what it was bound from, while the bind may have
    // copied into a store of the local's own (`@FR-B-Copy`: `__ret_tail_1 = pick(x)`, an
    // element materialised into a reassigned `result`).  So the exits are read as they are
    // written: each answers a visible parameter, a projection of one, or null, with no local
    // between — a native's canonical fact stands as it is.
    if !def.is_loft_defined(def_body) || matches!(def_body.code, Value::Null) {
        return true;
    }
    // `@FR-O-Move` — a walking tail local answers a view of the parameter it walks on every
    // path, the one local between an exit and a parameter that names no store of its own.
    if crate::copy_view::walks_into_return(data, fn_nr).is_some() {
        return true;
    }
    let mut direct = true;
    def_body.code.walk(&mut |n| {
        if let Value::Return(x) = n {
            direct = direct && answers_a_parameter(data, def, def_body, x);
        }
    });
    direct && answers_a_parameter(data, def, def_body, &def_body.code)
}

/// Does `fn_nr` answer its hidden return buffer on every exit?  Then a caller that hands a
/// local as that buffer (the S1 shape, `nrvo_collapse_tail_set`) gets back the store the local
/// held, re-initialised in place, or the one minted into it when it was null — never another
/// store.  This is the reuse summary `live_buffer::answers_live_buffer`, one home for
/// the fact: it finds the buffer by the attribute's name (so a result local renamed onto it
/// counts), follows an exit through a local or a chain call, and admits a mint without the null
/// guard only where no generator frame holds the store (`@FR-G-Arg-Rebind`) (@PLN239 P3 S5).
/// `LOFT_NO_S1_STASH=1` answers no; `LOFT_TRACE_ANSWERS=1` names each callee that does not,
/// with the reason.
#[must_use]
pub fn answers_its_buffer(data: &Data, fn_nr: u32) -> bool {
    if crate::keys::env_set("LOFT_NO_S1_STASH") {
        return false;
    }
    let verdict = crate::live_buffer::live_buffer_reason(data, fn_nr);
    if let Err(why) = verdict
        && crate::keys::env_set("LOFT_TRACE_ANSWERS")
    {
        crate::loft_eprintln!(
            "[answers] {} does not answer its buffer: {why}",
            data.def(fn_nr).name()
        );
    }
    verdict.is_ok()
}

/// Is `x`, an exit's value, a visible parameter the body never writes, a projection of one, or
/// null — through the arms of an `if` and the tail of a block?  The exit shape [`never_mints`]
/// trusts: a parameter whose slot the body writes (`p = S { … }; p`) names a store it made.
fn answers_a_parameter(
    data: &Data,
    def: &crate::data::Definition,
    def_body: &crate::data::Body,
    x: &Value,
) -> bool {
    answers_a_parameter_at(data, def, def_body, x, 0)
}

fn answers_a_parameter_at(
    data: &Data,
    def: &crate::data::Definition,
    def_body: &crate::data::Body,
    x: &Value,
    depth: u8,
) -> bool {
    let func = &def_body.variables;
    let untouched = |v: u16| {
        func.is_argument(v)
            && !func.is_compiler_generated(v)
            && !def_body
                .code
                .any_node(&mut |n| writes_slot_here(n, v, data, false))
    };
    let answers_a_parameter = |data: &Data, def: &crate::data::Definition, x: &Value| {
        answers_a_parameter_at(data, def, def_body, x, depth + 1)
    };
    match x.unspan() {
        _ if depth > 8 => false,
        Value::Null | Value::Return(_) | Value::Break(_) | Value::Continue(_) => true,
        Value::Call(d, a) if a.is_empty() && data.def(*d).name() == "OpNullRefSentinel" => true,
        Value::Var(v) if func.is_argument(*v) => untouched(*v),
        // A local typed as a view of parameters (`_ncr_1 = h.ds[i]` under `h.ds[i]!`): no bind
        // copies into a local with deps, so it answers what each of its binds answers.
        Value::Var(v) => {
            let deps = func.tp(*v).depend();
            !deps.is_empty() && deps.iter().all(|&d| d != u16::MAX && untouched(d)) && {
                let mut all = true;
                let mut any = false;
                def_body.code.walk(&mut |n| {
                    if let Value::Set(w, val) = n
                        && w == v
                    {
                        any = true;
                        all = all && answers_a_parameter(data, def, val);
                    }
                });
                any && all
            }
        }
        Value::If(_, t, e) => {
            answers_a_parameter(data, def, t) && answers_a_parameter(data, def, e)
        }
        Value::Block(bl) => bl
            .operators
            .last()
            .is_none_or(|l| answers_a_parameter(data, def, l)),
        Value::Insert(ops) => ops.last().is_none_or(|l| answers_a_parameter(data, def, l)),
        // The place the value reads out of, the nullable element reads (`h.ds[i]`) included.
        _ => view_source_place(data, x).is_some_and(|(v, _)| untouched(v)),
    }
}

/// @PLN239 P4 S6a — the arguments a copied call answer's source-free must be kept from: the
/// protect bracket's list (M8).  Empty where the copy frees nothing
/// ([`call_return_frees_source`]) and where the callee never answers a store its caller holds
/// ([`may_return_a_borrow`]): there what the copy frees is always the callee's own.  The rest —
/// a callee that mints on some paths and answers an argument on others — keep the run-time
/// bracket until their copy variant answers a fresh store on every path (S6b).  One list for
/// every emitter and the store records.
#[must_use]
pub fn bracketed_ref_args(data: &Data, d_nr: u32, call: &Value) -> Vec<u16> {
    if !crate::keys::static_source_free_off() {
        if !call_return_frees_source(data, d_nr, call) {
            return Vec::new();
        }
        if callee_of(data, d_nr, call).is_some_and(|f| !may_return_a_borrow(data, f)) {
            return Vec::new();
        }
    }
    protectable_ref_args(data, d_nr, call).0
}

/// Does `v = src` COPY `src` into a store `v` owns?  The one predicate the emitters copy a
/// whole-record bind on (`Function::record_copy_source`, at the first bind and the rebind, both
/// backends), asked by every reader that classifies such a bind — the oracle and its
/// flow-sensitive shadow — so a copy is owned in all of them (@FR-B-Copy).
#[must_use]
pub(crate) fn bind_copies(
    data: &Data,
    func: &crate::variables::Function,
    v: u16,
    src: u16,
) -> bool {
    func.tp(v).base().heap_def_nr().is_some() && func.record_copy_source(data, v, src).is_some()
}

/// May `fn_nr`'s result be a borrow of something the caller holds — the question both the
/// source-free bit ([`call_return_frees_source`]) and native's argument bracket ask, so they
/// ask it here and cannot answer it apart.
///
/// The return dep is the proxy (`@FR-O-Proxy`) and the oracle reads every return site
/// (`@FR-O-Oracle`); either saying "borrow" is a borrow.  A `return a` beside a copy the hoist
/// materialised into the buffer leaves a dep naming only the buffer, so the proxy alone set
/// the bit on the copy of `a` and the copy freed the caller's record.
#[must_use]
pub fn may_return_a_borrow(data: &Data, fn_nr: u32) -> bool {
    data.def(fn_nr).returns_borrowed_view() || may_hand_back_a_caller_store(data, fn_nr)
}

/// Does the oracle say `fn_nr` may hand back a store its CALLER holds — a borrow, on some
/// path, of a visible parameter, or of a base it cannot name?
///
/// A borrow of the callee's own LOCAL (`d = inner(n); v = d.value; return v`, promoted onto
/// its buffer) or of its hidden buffer is the callee's store going to the caller, which the
/// adopt exists for; read as a borrow it turned that adopt into a copy (one mint per call).
#[must_use]
pub fn may_hand_back_a_caller_store(data: &Data, fn_nr: u32) -> bool {
    let (Own::Borrowed { base } | Own::Join { base }) = return_ownership(data, fn_nr) else {
        return false;
    };
    let attrs = data.def(fn_nr).attributes();
    base == u16::MAX || (usize::from(base) < attrs.len() && !attrs[usize::from(base)].hidden)
}

/// loft#1550 — does `callee`'s return name MORE THAN ONE of its visible parameters?  Then a
/// borrow it hands back may be any of them, and no single caller argument witnesses it.
#[must_use]
pub fn returns_one_of_several_args(data: &Data, callee: u32) -> bool {
    if callee as usize >= data.definitions.len() {
        return false;
    }
    let def = data.def(callee);
    let attrs = def.attributes();
    def.returned()
        .depend()
        .iter()
        .filter(|&&d| attrs.get(d as usize).is_some_and(|a| !a.hidden))
        .count()
        > 1
}

/// `@FR-N-Road` — the shape a FIRST bind of a call's answer is lowered by.  A `τ?`
/// local is bound as its `τ` twin is: a record callee delivers through the same buffer in either
/// spelling ([`Type::ret_promo_base`](crate::data::Type::ret_promo_base)), so the copy-or-adopt
/// split is the same question, and the three sites that decide it (`scan_set`'s dep strips, the
/// interpreter's and `--native`'s bind arms) read it here.  Under `LOFT_NO_NULLABLE_RETBUF=1` a
/// `τ?` callee keeps no buffer, so this is the identity and the nullable spelling keeps its own
/// arm ([`nullable_join_first_bind`]).
#[must_use]
pub fn first_bind_shape(tp: &Type) -> &Type {
    match tp {
        Type::Optional(inner) if crate::keys::nullable_ret_buffer() => inner,
        other => other,
    }
}

/// loft#1106 — does a FIRST bind of a NULLABLE heap local from this call have to go
/// through the runtime join guard, the way its non-null twin already does?
///
/// `Some((record_def, base))` names the record type to allocate and the argument the
/// callee's return may borrow.  `None` leaves the bind exactly as it was.
///
/// `S?` is `Optional(Reference(S))` — the same storage as `S` behind a nullability
/// marker — and the heap first-bind dispatch on both backends asks its shape question
/// against the BARE type, so a nullable local never reached it.  It therefore got
/// neither of the two things that dispatch does: the (B-Copy) copy that keeps a bound
/// call result INDEPENDENT of the argument it may alias, and the @P290 bracket that
/// frees the callee's minted store on the arm where the return is not a borrow.  A
/// write through the bound result reached the caller's own variable, and the minting
/// arm leaked one record per call — the `-> S` twin of the same call did neither.
///
/// One home for the question, because three sites act on the answer and they must
/// agree: `scopes::scan_set` strips the local's deps so a free is emitted at all, and
/// the two backends emit the guard that makes that free correct.  A site that decided
/// this differently would either free a store the caller still names, or strip the
/// deps off a bind that stays a plain alias.
///
/// A base of `u16::MAX` answers a borrow of one of SEVERAL arguments (loft#1550): no run is
/// owned and no single witness exists, so the bind copies on every run — the interpreter
/// through its plain call copy, native through its copy-or-adopt split, which adopts only a
/// null answer.
///
/// A JOIN or a pure BORROW with a nameable witness — `@FR-F-Ret` says the value a call
/// answers is FRESH whichever arm produced it, so a callee that always hands its argument
/// back (`fn keep(s: Node) -> Node { s }`, an element view `v[0]` through `-> T?`, a
/// generic instance of either) is bound through the same guard: the store aliases the
/// witness on every run and is copied on every run, and a `null` answer has no store to
/// alias and stays null.  Asked for a JOIN alone, a nullable local bound from a
/// borrow-returning callee stayed a plain alias — a write through it reached the caller's
/// argument on both backends, and a witnessed local's witness then named the CALLER's
/// store and released it (`@FR-O-Witness`).  A call that borrows
/// nothing, or one whose witness the bracket cannot name, keeps today's plain adopt.
#[must_use]
pub fn nullable_join_first_bind(
    data: &Data,
    d_nr: u32,
    tp: &Type,
    value: &Value,
) -> Option<(u32, u16)> {
    if !crate::keys::join_own_enabled() {
        return None;
    }
    // The nullable local takes the dense bind (`first_bind_shape`) while `τ?` has a buffer.
    if !matches!(tp, Type::Optional(_)) || crate::keys::nullable_ret_buffer() {
        return None;
    }
    let (Type::Reference(rec, _) | Type::Enum(rec, true, _)) = tp.base() else {
        return None;
    };
    let Value::Call(fn_nr, _) = value.unspan() else {
        return None;
    };
    let callee = data.def(*fn_nr);
    if !data.loft_defined(*fn_nr) || callee.returned_ref || !callee.returns_borrowed_view() {
        return None;
    }
    // loft#1550 — a borrow of ONE OF SEVERAL arguments has no witness, and the bind copies on
    // every run; `u16::MAX` is the base each site reads as "copy always".
    if returns_one_of_several_args(data, *fn_nr) {
        return Some((*rec, u16::MAX));
    }
    let base = match ownership_of(data, d_nr, value) {
        Own::Join { base } => base,
        // @PLN155 phase 2 — no derivation, so no witness; this returns `None` (today's plain
        // adopt) exactly as the `Owned` arm below does.  A witness invented for an
        // underivable value would guard against the wrong store.
        Own::Unknown => return None,
        // A pure BORROW is guarded only where the witness is the one argument the return
        // deps name: a return that may borrow EITHER of two arguments has two bases and one
        // witness would adopt the other, and a base the oracle resolved to an argument the
        // deps do not name is a translation the deps contradict (`(O-Oracle)`: never upgrade
        // on a base that cannot be trusted) — both keep today's plain adopt.
        Own::Borrowed { base } => {
            let attrs = callee.attributes();
            let visible: Vec<u16> = callee
                .returned()
                .depend()
                .iter()
                .copied()
                .filter(|&d| attrs.get(d as usize).is_some_and(|a| !a.hidden))
                .collect();
            let [dep] = visible[..] else {
                return None;
            };
            let Value::Call(_, args) = value.unspan() else {
                return None;
            };
            match args.get(dep as usize).map(Value::unspan) {
                Some(Value::Var(arg)) if *arg == base => base,
                _ => return None,
            }
        }
        Own::Owned => return None,
    };
    if base == u16::MAX {
        return None;
    }
    Some((*rec, base))
}

/// loft#1248 — the `CallRef` sibling of [`nullable_join_first_bind`]: does a FIRST bind
/// from a CLOSURE call have to go through the runtime join guard?
///
/// `Some((record_def, base))` names the record type to allocate and the value the callee's
/// return may borrow.  `None` leaves the bind exactly as it was.
///
/// Apart from its sibling rather than folded into it, because the two answer for spellings
/// whose OTHER paths differ: a `Value::Call` that is not nullable is already served by the
/// heap first-bind dispatch's own call arm, so that sibling only has to cover the nullable
/// hole.  A `CallRef` reaches NEITHER — the dispatch arm and the `scan_set` deps strip are
/// both keyed on `Value::Call` — so this one covers both nullabilities.  Folding them would
/// mean one predicate whose answer means "the hole" for one spelling and "everything" for
/// the other.
///
/// Same three readers and the same obligation: `scopes::scan_set` strips the local's deps so
/// a free is emitted at all, and the two backends emit the guard that makes that free
/// correct.  A site deciding this differently would either free a store the caller still
/// names, or strip the deps off a bind that stays a plain alias.
///
/// Narrow for the same reason: only a JOIN with a nameable witness.  A closure that borrows
/// nothing is already owned and adopts; one whose witness the @P290 bracket cannot name keeps
/// today's conservative no-free, which costs the leak it already had.
#[must_use]
pub fn callref_join_first_bind(
    data: &Data,
    d_nr: u32,
    tp: &Type,
    value: &Value,
) -> Option<(u32, u16)> {
    if !crate::keys::join_own_enabled() {
        return None;
    }
    let (Type::Reference(rec, _) | Type::Enum(rec, true, _)) = tp.base() else {
        return None;
    };
    if !matches!(value.unspan(), Value::CallRef(_, _)) {
        return None;
    }
    let Own::Join { base } = ownership_of(data, d_nr, value) else {
        return None;
    };
    if base == u16::MAX {
        return None;
    }
    Some((*rec, base))
}

/// loft#1659 — does a bind of this value into an OWNING record local go through
/// `OpBindFnRefResult`, the runtime adopt-or-copy?  `Some(record_def)` names the record type
/// to allocate on the copy arm.
///
/// That is a `CallRef` whose target cannot be resolved (a fn-typed parameter, a slot two
/// lambdas were assigned to): `@FR-O-Unknown` — nothing was derived about its result, and the
/// reader must decide.  The one place the answer exists is the call's own return, which
/// compares the store handed back against the allocation counter as the call found it; the op
/// reads that verdict.  A store that predates the call is COPIED (`@FR-B-Copy`), any other is
/// ADOPTED and the binding becomes its one owner (`@FR-O-Owner`).
///
/// `tp` must say the binding OWNS (empty deps): a binding whose deps name an argument the
/// call may hand back is skip-free, and a copy into it would be a store nobody frees.  A
/// resolved target answers `None` — the heap first-bind dispatch's `CallRef` arms decide
/// those from the callee's own return summary, which is the stronger fact.
///
/// Nor for a function value that answers a PLACE (`fn(&S) -> &S`, `@FR-B-RefType-Return`): the
/// place is an argument's on every path, so there is nothing to adopt, and the bind copies.
#[must_use]
pub fn opaque_callref_bind(
    data: &Data,
    d_nr: u32,
    function: &Function,
    v: u16,
    value: &Value,
) -> Option<u32> {
    let tp = function.tp(v);
    if !tp.depend().is_empty() || callref_answers_a_place(function, value) {
        return None;
    }
    opaque_callref_record(data, d_nr, tp, value)
}

/// `@FR-B-RefType-Return` — is `value` a call through a function value that answers a place?
#[must_use]
pub fn callref_answers_a_place(function: &Function, value: &Value) -> bool {
    matches!(value.unspan(), Value::CallRef(fv, _)
        if function.tp(*fv).function_consts().is_some_and(crate::data::ConstParams::ret_ref))
}

/// The SHAPE half of [`opaque_callref_bind`]: a record `CallRef` whose target cannot be
/// resolved, whatever the binding's deps say.  The scopes pass asks this to make a plain
/// first bind of such a call an OWNER — `@FR-O-Opaque` types the result as borrowing every
/// heap argument, which left the local a skip-free ALIAS of the argument the closure handed
/// back, so `r = g(s); r.n = 99` wrote into the caller's `s` (loft#2078, `@FR-B-Copy`).  The
/// adopt-or-copy bind is right on every arm: an argument or a capture predates the call and
/// is copied, a store the call minted is adopted.
#[must_use]
pub fn opaque_callref_record(data: &Data, d_nr: u32, tp: &Type, value: &Value) -> Option<u32> {
    let (Type::Reference(rec, _) | Type::Enum(rec, true, _)) = tp.base() else {
        return None;
    };
    if !matches!(value.unspan(), Value::CallRef(_, _)) {
        return None;
    }
    if callee_of(data, d_nr, value).is_some() {
        return None;
    }
    Some(*rec)
}

/// @PLN157 § V-g — the record locals of `body` that are only ever READ: every occurrence of
/// the variable outside its one defining `Set` sits at arg 0 of a scalar getter
/// (`OpGetFloat`, `OpGetInt`, …, a `len`) or of a PROJECTION chain that itself ends in a
/// read.  Indexed by variable number.  Computed off the RAW body before the scan, like
/// `multi_assigned_in`, because the answer is positional and the variable table carries
/// only the last assignment.
///
/// The fallback is the conservative one, and it is the whole point: an occurrence in ANY
/// position not named here removes the variable from the set — a call argument (a
/// by-value struct parameter is written through, loft#894), a setter's target root
/// (through any depth of projection), a bare copy source (`b = a`), a literal element
/// (`out += [a]` carries the append's source-free bit), a return, a fn-ref, a loop or
/// iteration subject, a tuple put.  So the set can only SHRINK on a shape the walk does not
/// understand, never grow, and a variable that never occurs at all is read-only vacuously
/// (its bind is then the only thing that happens to it).
///
/// The plain form of [`read_only_uses`]: no call is marked and neither extension is on, so
/// the answer is exactly the walk above.
pub(crate) fn read_only_record_locals(body: &Value, n_vars: usize, data: &Data) -> Vec<bool> {
    read_only_uses(body, n_vars, data, &|_| false, false).locals
}

/// What [`read_only_uses`] answers: the read-only locals, and the marked calls in a
/// read-only position.
pub(crate) struct ReadOnly {
    /// Per variable number: only ever read, as [`read_only_record_locals`] defines it.
    pub locals: Vec<bool>,
    /// The MARKED call nodes, by the address of their `Value`, whose result is only ever
    /// read: the call sits at arg 0 of a scalar getter or of a projection chain that ends
    /// in one, or it is the value of the single `Set` of a local that is read-only.
    pub calls: HashSet<usize>,
}

/// `@FR-R-Const` — the walk behind [`read_only_record_locals`], generalised to answer the
/// same question about a CALL's result: a call `marked(callee)` whose value lands only in
/// read positions can answer a view of a value that already exists instead of building one.
///
/// `through` switches on two extensions the plain form keeps off, so that the plain form's
/// answers never move:
///
/// * a block in argument position hands its TAIL on in that position (`OpGetVectorNullable(
///   { __ref_p2_1 = f(…); __ref_p2_1 }, 8, i)` reads the block's result), its other
///   statements being statements as before;
/// * a bare copy `w = v` is an ALIAS of `v` rather than a reach: `v` is read-only only if
///   `w` is, which is how `for x in c` (lowered to `_vector_N = c`) reads `c` — every use
///   of the alias is classified by the same rules, so nothing reaches `v` through `w` that
///   would not have removed `w` from the set.
///
/// The fallback is the plain form's: any position not named here reaches the value, and
/// a marked call it does not admit stays the call the program already pays for.
#[expect(clippy::too_many_lines, reason = "inherited")]
pub(crate) fn read_only_uses(
    body: &Value,
    n_vars: usize,
    data: &Data,
    marked: &dyn Fn(u32) -> bool,
    through: bool,
) -> ReadOnly {
    #[derive(Clone, Copy, PartialEq)]
    enum Pos {
        /// A pure read: the value is observed and nothing can reach the record.
        Read,
        /// The root of a setter, or a projection handed to something that may write.
        Reach,
    }
    fn is_scalar_getter(name: &str) -> bool {
        matches!(
            name,
            "OpGetBoolean"
                | "OpGetByte"
                | "OpGetByteNullable"
                | "OpGetCharacter"
                | "OpGetEnum"
                | "OpGetFloat"
                | "OpGetInt"
                | "OpGetShort"
                | "OpGetShortFull"
                | "OpGetShortRaw"
                | "OpGetSingle"
                | "OpGetText"
                | "OpGetTextSub"
                | "OpGetStackText"
                | "OpLengthVector"
                | "t_6vector_len"
                | "OpWalkBegin"
                | "OpWalkStep"
                | "OpWalkIsLast"
                | "OpWalkReordered"
        )
    }
    struct Cx<'a> {
        data: &'a Data,
        marked: &'a dyn Fn(u32) -> bool,
        through: bool,
        ok: Vec<bool>,
        sets: Vec<u32>,
        /// Marked calls met in a pure-read position.
        calls: HashSet<usize>,
        /// Marked calls that are the value of a `Set`, with the local set.
        bound: Vec<(usize, u16)>,
        /// `w = v` binds, as (w, v).
        aliases: Vec<(u16, u16)>,
        /// `c = <child view of v>` binds, as (c, v): `v` is read-only only while `c` is.
        children: Vec<(u16, u16)>,
        /// The parameters each loft callee writes through ([`callee_written_params`]).
        memo: HashMap<u32, HashSet<u16>>,
        /// [`hands_to_a_value_call`]'s answer per (callee, argument): a query begun with
        /// nothing visited walks every path below it, so its answer is final.
        value_calls: HashMap<(u32, u16), bool>,
    }
    /// Does `op`, a loft function, only READ what its argument `i` hands it: it writes nothing
    /// through that parameter at any depth (`callee_written_params`, which errs toward
    /// written), it is not a `&` parameter, and its return does not borrow it — so nothing
    /// the call answers can reach the record either.
    fn reads_param(cx: &mut Cx, op: u32, i: usize) -> bool {
        let def = cx.data.def(op);
        let def_body = cx.data.body(op);
        if !def.loft_named() || def.name().starts_with("Op") || cx.data.is_native_callee(op) {
            return false;
        }
        if matches!(
            def.attributes.get(i).map(|a| a.typedef.base()),
            None | Some(Type::RefVar(_))
        ) || def.returned.depend().contains(&(i as u16))
        {
            return false;
        }
        // A body taken out for its own rewrite reads as writing nothing; only the program's
        // summary answers for it then.
        if *def_body.code() == Value::Null
            && !cx.data.bodied_elsewhere.contains(&op)
            && summarised_written_params(cx.data, op).is_none()
        {
            return false;
        }
        !callee_written_params(cx.data, op, &mut cx.memo, &mut Vec::new()).contains(&(i as u16))
            && !*cx.value_calls.entry((op, i as u16)).or_insert_with(|| {
                hands_to_a_value_call(cx.data, op, i as u16, &mut Vec::new())
                    || tells_copy(cx.data, op, i as u16)
            })
    }
    /// The local a child view `rhs` is taken of: `OpRefFromChildRec(OpGetField(v, …))` or a
    /// record-valued `OpGetField(v, …)` — a view into `v`'s record that owns nothing.
    fn child_root(cx: &Cx, rhs: &Value) -> Option<u16> {
        let inner = match rhs.unspan() {
            Value::Call(op, a)
                if cx.data.def(*op).name() == "OpRefFromChildRec" && a.len() == 1 =>
            {
                a[0].unspan()
            }
            other => other,
        };
        match inner {
            Value::Call(op, a) if cx.data.def(*op).name() == "OpGetField" => {
                match a.first()?.unspan() {
                    Value::Var(v) => Some(*v),
                    _ => None,
                }
            }
            _ => None,
        }
    }
    fn deny(cx: &mut Cx, v: u16) {
        if let Some(slot) = cx.ok.get_mut(v as usize) {
            *slot = false;
        }
    }
    /// `val` is an argument of the op whose classification gave it `pos`.
    fn arg(cx: &mut Cx, val: &Value, pos: Pos, under_getter: bool) {
        match val.unspan() {
            Value::Var(v) => {
                if !(under_getter && pos == Pos::Read) {
                    deny(cx, *v);
                }
            }
            call @ Value::Call(op, args) if (cx.marked)(*op) => {
                if under_getter && pos == Pos::Read {
                    cx.calls.insert(std::ptr::from_ref(call) as usize);
                }
                for a in args {
                    arg(cx, a, Pos::Reach, false);
                }
            }
            Value::Block(bl) if cx.through => {
                let n = bl.operators.len();
                for (i, op) in bl.operators.iter().enumerate() {
                    if i + 1 == n {
                        arg(cx, op, pos, under_getter);
                    } else {
                        walk(cx, op, Pos::Read);
                    }
                }
            }
            other => walk(cx, other, pos),
        }
    }
    fn walk(cx: &mut Cx, node: &Value, pos: Pos) {
        match node.unspan() {
            Value::Call(op, args) => {
                let name = cx.data.def(*op).name().to_string();
                let writer = is_first_arg_write_name(&name);
                let scalar = is_scalar_getter(&name);
                let projection = (!scalar && name.starts_with("OpGet"))
                    || matches!(name.as_str(), "OpVectorRef" | "OpVectorRefNullable");
                for (i, a) in args.iter().enumerate() {
                    if i == 0 && writer {
                        arg(cx, a, Pos::Reach, false);
                    } else if i == 0 && scalar {
                        arg(cx, a, Pos::Read, true);
                    } else if i == 0 && projection {
                        // A projection hands its result on: a read stays a read, a reach
                        // (the root of a setter, an argument) reaches the record.
                        arg(cx, a, pos, pos == Pos::Read);
                    } else if reads_param(cx, *op, i) {
                        // Handed to a parameter the callee only reads: a pure read.
                        arg(cx, a, Pos::Read, true);
                    } else {
                        // Any other argument position — including a user call's — may
                        // write through what it is given.
                        arg(cx, a, Pos::Reach, false);
                    }
                }
            }
            Value::Set(v, rhs) => {
                if let Some(n) = cx.sets.get_mut(*v as usize) {
                    *n += 1;
                }
                if let Some(root) = child_root(cx, rhs) {
                    cx.children.push((*v, root));
                    return;
                }
                match rhs.unspan() {
                    Value::Var(u) if cx.through => cx.aliases.push((*v, *u)),
                    call @ Value::Call(op, args) if (cx.marked)(*op) => {
                        cx.bound.push((std::ptr::from_ref(call) as usize, *v));
                        for a in args {
                            arg(cx, a, Pos::Reach, false);
                        }
                    }
                    _ => arg(cx, rhs, Pos::Reach, false),
                }
            }
            Value::Var(v) => deny(cx, *v),
            Value::Iter(v, a, b, c) => {
                deny(cx, *v);
                for x in [a, b, c] {
                    arg(cx, x, Pos::Reach, false);
                }
            }
            Value::TupleGet(v, _) | Value::FnRefDnr(v) => deny(cx, *v),
            Value::TuplePut(v, _, val) => {
                deny(cx, *v);
                arg(cx, val, Pos::Reach, false);
            }
            Value::CallRef(v, args) => {
                deny(cx, *v);
                for a in args {
                    arg(cx, a, Pos::Reach, false);
                }
            }
            Value::Return(x) | Value::Drop(x) | Value::Yield(x) => arg(cx, x, Pos::Reach, false),
            Value::Insert(items) | Value::Tuple(items) | Value::Parallel(items) => {
                for a in items {
                    arg(cx, a, Pos::Reach, false);
                }
            }
            Value::If(c, t, e) => {
                arg(cx, c, Pos::Reach, false);
                walk(cx, t, Pos::Read);
                walk(cx, e, Pos::Read);
            }
            // Blocks, loops, spans: every child is a statement in read position; a bare
            // `Var` there is denied by the `Var` arm above.
            _ => node.for_each_child(&mut |c| walk(cx, c, Pos::Read)),
        }
    }
    let mut cx = Cx {
        data,
        marked,
        through,
        ok: vec![true; n_vars],
        sets: vec![0; n_vars],
        calls: HashSet::default(),
        bound: Vec::new(),
        aliases: Vec::new(),
        children: Vec::new(),
        memo: HashMap::default(),
        value_calls: HashMap::default(),
    };
    walk(&mut cx, body, Pos::Read);
    // A child view is an alias of its root's record: a use of it that may write denies the
    // root (chains settle in a few rounds).  Its own set count does not: a match binding is
    // set to null before its arm binds it, and neither set reaches the root.
    let mut moved = true;
    while moved {
        moved = false;
        for &(c, v) in &cx.children {
            let c_ok = cx.ok.get(c as usize).copied().unwrap_or(false);
            if !c_ok && cx.ok.get(v as usize).copied().unwrap_or(false) {
                cx.ok[v as usize] = false;
                moved = true;
            }
        }
    }
    for (v, ok) in cx.ok.iter_mut().enumerate() {
        if cx.sets[v] != 1 {
            *ok = false;
        }
    }
    // An alias that is not read-only reaches what it copies; chains settle in a few rounds.
    let mut moved = true;
    while moved {
        moved = false;
        for &(w, v) in &cx.aliases {
            let w_ok = cx.ok.get(w as usize).copied().unwrap_or(false);
            if !w_ok && cx.ok.get(v as usize).copied().unwrap_or(false) {
                cx.ok[v as usize] = false;
                moved = true;
            }
        }
    }
    for (addr, v) in cx.bound {
        if cx.ok.get(v as usize).copied().unwrap_or(false) {
            cx.calls.insert(addr);
        }
    }
    ReadOnly {
        locals: cx.ok,
        calls: cx.calls,
    }
}

/// `@FR-G-Hold` — does an inline generator handle passed to `fn_nr` need a holder of its own?
///
/// A handle passed straight to a call (`first(gen())`) is held by nothing but the argument.
/// Every holder releases its hold once and the frame dies with the last, so the
/// caller's temp is that holder and releases it after the call; a callee that KEEPS the
/// handle — in a field, an element, a local — takes a hold of its own.  A GENERATOR callee is
/// the exception: its frame is the holder and takes the fresh handle's one hold as it is, to
/// its end or its abandonment.  Without a holder an abandoned frame and every heap local it
/// allocated stayed to program exit, one per call.
#[must_use]
pub fn inline_handle_needs_holder(data: &Data, fn_nr: u32) -> bool {
    if (fn_nr as usize) >= data.definitions.len() {
        return false;
    }
    let def = data.def(fn_nr);
    let name = def.name();
    if name == "OpCoroutineNext" || name == "OpCursorPeek" || name == "OpCoroutineExhausted" {
        return true;
    }
    data.loft_defined(fn_nr)
        && !def.name().starts_with("Op")
        && !matches!(def.returned.base(), Type::Iterator(..))
}

/// @PLN164 B1 — does the bind `v = value` ADOPT the record the callee minted?  True when
/// `value` is a direct call to a loft-defined callee whose return names EXACTLY its own
/// hidden return buffer (`fn mk() -> P { o = P { … }; …; o }` reports `["o"]`, the buffer
/// attribute the parser renamed the local onto), and `v` is a PLAIN local: not a parameter
/// (a local promoted onto a buffer is one), not a caller-side hidden buffer, and not handed
/// to the call as that buffer.
///
/// The rule it keeps is `@FR-O-Move` — *a returned heap value's ownership transfers to the
/// caller's binding* — where `@FR-O-Buffer`'s fresh leg says what the callee returned: the
/// buffer the caller passed is the null sentinel for this callee shape, so the callee minted
/// the store it hands back, and nothing else names it.  `Definition::return_adopts_fresh_store`
/// declines such a return on purpose — adopting is unsound where the DESTINATION is itself a
/// return buffer (`render(p) -> Canvas { cv = alloc_canvas(…); cv }`: the inner adoption would
/// replace the caller's reused buffer, `143-plan51-cluster3-mixed-lit-call`), which is why the
/// answer is per SITE and reads the destination.  A return that borrows a visible parameter
/// (`returns_borrowed_view`), a closure returning a capture (the dep names `__closure`, not
/// the buffer) and a nullable return (a synthetic enum with its own delivery, no buffer
/// attribute) all decline.
///
/// A call through a function value is the same call in its other spelling where the one function
/// it can hold is known ([`callee_of`]).  Both dispatchers hand that callee a null record buffer,
/// so it mints what it answers.  Copied and released instead, a reference the answer holds into
/// itself named the released record (`@FR-H-RefHome`).  An unknown target declines
/// (`@FR-O-Opaque`: empty deps cannot license an adopt).
///
/// ONE home for the three readers: `scopes::scan_set` pairs the
/// local with the call's buffer so its free is guarded by store identity, and the two backends'
/// bind arms deliver the call's result directly instead of minting a store and copying.
///
/// The ADOPT is the rewrite, and `LOFT_NO_ADOPT_FIRST_BIND` turns it off.  Whether the local
/// OWNS what the call answers is not: see [`binds_the_callees_minted_store`].
#[must_use]
pub fn adopts_minted_at_bind(
    data: &Data,
    d_nr: u32,
    function: &crate::variables::Function,
    v: u16,
    value: &Value,
) -> bool {
    crate::keys::adopt_first_bind_enabled()
        && binds_the_callees_minted_store(data, d_nr, function, v, value)
}

/// The SHAPE half of [`adopts_minted_at_bind`], without its switch: the callee returns the
/// local it promoted onto its buffer, and `v` is a plain local that is not that buffer.
///
/// `v`'s dep on the call's buffer is then not a borrow whichever way the bind is lowered: the
/// adopt takes the callee's store, and the `@FR-R-Switch` off form copies it into a store `v`
/// owns.  So a reader asking "is `v` an owner to be freed" asks this, never the switched
/// predicate; asked through the switch, the off form left an inline container's temp with no
/// scope to be freed from.
#[must_use]
pub fn binds_the_callees_minted_store(
    data: &Data,
    d_nr: u32,
    function: &crate::variables::Function,
    v: u16,
    value: &Value,
) -> bool {
    let (fn_nr, args) = match value.unspan() {
        Value::Call(fn_nr, args) if (*fn_nr as usize) < data.definitions.len() => {
            (*fn_nr, Some(args))
        }
        // Below, a return that names its buffer alone is neither a capture nor a borrow.
        Value::CallRef(..) if crate::keys::fn_value_adopts() => {
            match callee_of(data, d_nr, value) {
                Some(fn_nr) => (fn_nr, None),
                None => return false,
            }
        }
        _ => return false,
    };
    let def = data.def(fn_nr);
    // `@FR-N-Shape` — read the nullability marker rather than fall through a missing arm: a
    // `-> S?` return is a synthetic enum with its own delivery and no buffer attribute.
    // Asked FIRST: the ownership reads below are defined for a heap return only, and a callee
    // returning a closure carries callee-frame deps that `returns_borrowed_view` refuses to
    // read (a lifted `use(mk_closure(), …)` reaches here through `lift_set`).
    // And a `-> S?` that takes the buffer its dense twin takes
    // (`Type::ret_promo_peels`) is the dense case exactly: it may return its promoted local,
    // and its bind adopts that minted store as the twin's does.
    let (shape, nullable) = def.returned().peel_optional();
    if (nullable && !def.returned().ret_promo_peels())
        || !matches!(shape, Type::Reference(_, _) | Type::Enum(_, true, _))
    {
        return false;
    }
    if !data.loft_defined(fn_nr) || def.return_adopts_fresh_store() || def.returns_borrowed_view() {
        return false;
    }
    let Some(buf) = def.hidden_return_buffer_attr() else {
        return false;
    };
    let deps = def.returned().depend();
    if deps.len() != 1 || usize::from(deps[0]) != buf {
        return false;
    }
    // The dep says every return is the buffer; the oracle reads every return SITE
    // (`@FR-O-Oracle`).  A `return a` beside a copy materialised into the buffer keeps a dep
    // naming only the buffer, and adopted plainly the caller freed its own record on the run
    // that answered `a`.  A borrow on any path is the copy-or-adopt split's.
    if may_hand_back_a_caller_store(data, fn_nr) {
        return false;
    }
    if function.is_argument(v) || function.is_caller_hidden_buf(v) || function.is_skip_free(v) {
        return false;
    }
    // The compiler's BUFFER names.  An inline container's `__ref_p2_N` shares the prefix and
    // is not one: it is the plain owner of the call's result (`Parser::bind_inline_container`),
    // and declined here it kept no pairing, so nothing released the store it adopted.
    let name = function.label(v);
    let buffer_name = (name.starts_with("__ref_") && !name.starts_with("__ref_p2_"))
        || name.starts_with("__rref_")
        || name.starts_with("__retbuf");
    if buffer_name {
        return false;
    }
    !args
        .and_then(|args| args.get(buf))
        .is_some_and(|a| matches!(a.unspan(), Value::Var(w) if *w == v))
}

/// @PLN157 § V-g — the three facts about a function BODY that [`view_elision_bind`] reads,
/// each computed once off the raw body before the scan (`scopes` holds them).
#[derive(Clone, Copy)]
pub struct BodyFacts<'a> {
    /// `read_only_record_locals`: the record locals only ever read, by variable number.
    pub read_only: &'a [bool],
    /// `scopes::multi_assigned_in`: variables with two or more `Set`s.
    pub multi_assigned: &'a HashSet<u16>,
    /// `scopes::assigned_in`: variables with any `Set` — a parameter's rebind test.
    pub assigned: &'a HashSet<u16>,
    /// [`written_through_locals`]: the locals something in this frame writes through.
    pub written_through: &'a HashSet<u16>,
}

/// @PLN157 § V-g — is `v = value` a record bind whose copy can be ELIDED: the callee's
/// return borrows a nameable argument (`Own::Borrowed` / `Own::Join`) that is bound once (so
/// it names the same store at every later free), the frame writes no record it was handed
/// ([`writes_a_handed_record`]), and `v` is a dense record local — a struct or a
/// struct-enum — bound once, never captured, and only ever read, its child views too
/// (`read_only_record_locals`)?  Then `(O-Move)`'s copy is unobservable: `v` keeps the
/// dep — a view — and the join's per-execution minted store is released by identity
/// against the base at scope exit, the route a COLLECTION join already takes
/// (loft#1257).  Answers the base to witness against.
///
/// ONE home for the three readers: `scopes::scan_set` decides
/// and marks the variable (`Function::mark_view_elided`); the two backends' copy arms
/// read the mark.  A `CallRef` is not admitted — a closure's join has its own route
/// (`callref_join_first_bind`) and its witness is not the argument's store.
///
/// The rule it keeps is @FR-O-Move — *the caller COPIES to obtain its own store* — as an
/// elision of the copy where no program can observe it, and @FR-O-Borrow for what the
/// local then is: a value aliasing the argument, carrying it in its deps, skip-free.
#[must_use]
pub fn view_elision_bind(
    data: &Data,
    d_nr: u32,
    function: &crate::variables::Function,
    v: u16,
    value: &Value,
    facts: &BodyFacts<'_>,
) -> Option<u16> {
    let BodyFacts {
        read_only,
        multi_assigned,
        assigned,
        written_through,
    } = *facts;
    if !crate::keys::view_elision_enabled() {
        return None;
    }
    // Bare, not `base()`: a nullable local's slot may hold the sentinel and takes the
    // nullable join's own copy (`nullable_join_first_bind`).  A struct-enum is a record of the
    // same storage, and both copy arms read the mark for it (`bind_lowering::first_arm`).
    if !matches!(
        function.tp(v),
        Type::Reference(_, _) | Type::Enum(_, true, _)
    ) {
        return None;
    }
    if function.is_argument(v)
        || function.is_skip_free(v)
        || function.is_captured(v)
        || multi_assigned.contains(&v)
        || !read_only.get(v as usize).copied().unwrap_or(false)
    {
        return None;
    }
    let Value::Call(fn_nr, args) = value.unspan() else {
        return None;
    };
    if !data.loft_defined(*fn_nr) {
        return None;
    }
    let base = match ownership_of(data, d_nr, value) {
        Own::Borrowed { base } | Own::Join { base } => base,
        // @PLN155 phase 2 — the elision is licensed by a POSITIVE fact: the return borrows
        // an argument this frame can name, and that argument stands witness at the local's
        // scope exit.  `Unknown` is "derived nothing", which supplies no base at all, so it
        // declines exactly as `Owned` does and the bind keeps the copy `(O-Move)` asks for.
        Own::Owned | Own::Unknown => return None,
    };
    // An ARGUMENT outlives every local of the frame, so it can stand witness at the local's
    // scope exit.  The view reads what the copy would have only where the frame writes NO
    // record it was handed: two parameters may name one record (`f(p, p)`), so a write
    // through ANY parameter — a field or element write rooted at it or at a local borrowing
    // it, a call writing either, a closure capturing one — may land in the base's record, a
    // `const` base included.  One that is ASSIGNED at all would name a different store at the
    // free, so it is declined outright rather than snapshotted (none is by `=`, which a
    // parameter never takes).
    if base == u16::MAX
        || !function.is_argument(base)
        || writes_a_handed_record(function, written_through)
        || multi_assigned.contains(&base)
        || assigned.contains(&base)
    {
        return None;
    }
    // The witness is the STORE the borrowed record lives in: each argument the return borrows
    // is the base itself or a place inside its store ([`in_store_of`]).  A `reference<T>`
    // field's record is in a store of its own (`OpGetDbRef`), so the free by identity against
    // the base would release the record the local still names.
    if !crate::keys::view_witness_store_off()
        && data.def(*fn_nr).returned.depend().iter().any(|&j| {
            args.get(j as usize)
                .is_some_and(|a| !in_store_of(data, a, base))
        })
    {
        return None;
    }
    Some(base)
}

/// Is `arg` variable `base` or a place inside `base`'s store: a projection chain rooted at it
/// ([`is_projection_op`], or a tuple element `TupleGet`)?  Anything else — a read through a
/// stored reference, a temporary bound from one, a call's answer — may name a record in
/// another store, and answers no, the answer that keeps the copy.
fn in_store_of(data: &Data, arg: &Value, base: u16) -> bool {
    match arg.unspan() {
        Value::Var(v) | Value::TupleGet(v, _) => *v == base,
        Value::Call(op, a) if is_projection_op(data, *op) => {
            a.first().is_some_and(|x| in_store_of(data, x, base))
        }
        _ => false,
    }
}

/// Does the frame write a record it was HANDED: is a local in `written_through` a parameter,
/// or does its dep chain reach one, or is a parameter captured by a closure (whose writes
/// `written_through_locals` does not see)?  `view_elision_bind`'s question; it errs toward
/// yes, the answer that keeps the copy.
fn writes_a_handed_record(
    function: &crate::variables::Function,
    written_through: &HashSet<u16>,
) -> bool {
    let n = function.count();
    if (0..n).any(|a| function.is_argument(a) && function.is_captured(a)) {
        return true;
    }
    written_through.iter().any(|&w| {
        let mut seen: Vec<u16> = Vec::new();
        let mut todo = vec![w];
        while let Some(x) = todo.pop() {
            if x >= n || seen.contains(&x) {
                continue;
            }
            if function.is_argument(x) {
                return true;
            }
            seen.push(x);
            todo.extend(function.tp(x).depend().iter().copied());
        }
        false
    })
}

/// The caller variable a fn-ref's COLLECTION `??` return may still be aliasing — the base a
/// bind of that call frees by store IDENTITY against (loft#1257, loft#1320).
///
/// The collection sibling of [`callref_join_first_bind`], and it answers the OPPOSITE way:
/// that one strips the local's deps so a plain free is emitted and `OpBindOrCopy` makes the
/// local own a store either way; a collection has no per-execution copy, so here the dep is
/// KEPT — it names the witness — and the free is `OpFreeRefIfDistinct(local, base)`.  Same
/// store as the base ⇒ still borrowing ⇒ decline; distinct ⇒ the closure minted ⇒ free.
///
/// Narrow for the same reasons: a `Join` with a NAMEABLE base only, and never through a
/// fn-ref that captures a store — a capture reaches the return through `__closure`, which
/// no caller variable names, so the identity test would have nothing true to compare with.
/// The caller variable a fn-ref call's DECLARED return borrows, or `None` where the type
/// names none.
///
/// The oracle's `CallRef` arm answers `Own::Owned` for a base it cannot NAME, and that
/// fallback is not a verdict: a forwarding lambda (`fwd = fn(q) { inner(q) }`) reaches its
/// own return through `__closure`, so its summary reads `Owned` while the type it declares
/// says `vector<T>["q"]` — the return borrows a visible parameter.  A site that frees on the
/// oracle alone therefore releases the caller's store.
///
/// The DECLARED dep is the fact the summary lost, and this maps it the same way
/// [`Ownership::caller_arg_base`] maps a resolved one, so the base a guarded free witnesses
/// against and the base the bracket protects cannot disagree.  Answers `None` for a hidden
/// attribute (a delivery buffer is not a borrow) and for an argument no caller variable
/// names, which is the conservative direction: no witness, no free.
#[must_use]
pub fn callref_declared_borrow_base(data: &Data, d_nr: u32, call: &Value) -> Option<u16> {
    let Value::CallRef(v_nr, args) = call.unspan() else {
        return None;
    };
    let defs = function_defs(data, d_nr);
    let callee = defs
        .fnref_targets
        .get(v_nr)
        .copied()
        .filter(|d| *d != u32::MAX)?;
    let def = data.def(callee);
    if !def.returns_borrowed_view() {
        return None;
    }
    let attrs = def.attributes();
    let dep = *def
        .returned()
        .depend()
        .iter()
        .find(|&&d| attrs.get(d as usize).is_some_and(|a| !a.hidden))?;
    let func = &data.body(d_nr).variables;
    let base = Ownership::new(data).caller_arg_base(callee, dep, args, func, &defs);
    (base != u16::MAX).then_some(base)
}

#[must_use]
pub fn callref_collection_join_base(
    data: &Data,
    d_nr: u32,
    tp: &Type,
    value: &Value,
) -> Option<u16> {
    if !crate::keys::join_own_enabled() {
        return None;
    }
    let base_tp = tp.base();
    if !(matches!(base_tp, Type::Vector(_, _)) || crate::parser::vectors::is_keyed(base_tp)) {
        return None;
    }
    if !matches!(value.unspan(), Value::CallRef(_, _)) {
        return None;
    }
    if callref_capture_blocks(data, d_nr, value) {
        return None;
    }
    match ownership_of(data, d_nr, value) {
        Own::Join { base } if base != u16::MAX => Some(base),
        // `Own::Owned` is also this arm's FALLBACK for a base the summary could not name —
        // a forwarding lambda reaches its own return through `__closure` — so the DECLARED
        // dep is asked next.  It names the same kind of witness (a visible parameter mapped
        // to the caller's argument), which is why both answers feed one identity free rather
        // than two mechanisms.
        //
        // @PLN155 phase 2 — **the second reader the empty-diff prediction found, and the
        // sentence above is its own description of the defect.**  "The base the summary could
        // not name" IS `Own::Unknown` now, so this arm's real trigger has a name; letting it
        // fall to `_ => None` dropped the witness and with it the `OpFreeRefIfDistinct`, one
        // leak per evaluation.  Kept joined for 2a — but `Unknown` is the SHARPER trigger
        // here, and separating them (asking the declared dep only where the summary genuinely
        // had no answer) is a phase-2b candidate with a real question behind it: how often is
        // a plain `Owned` reaching this arm a derivation rather than the fallback?
        // @PLN155 phase 2b — DECLINE means asking the declared dep ONLY where the summary
        // genuinely had no answer, which is what the comment above describes; a plain `Owned`
        // then stops reaching the dep, and the question that measures it is how often such an
        // `Owned` is a real derivation rather than the fallback.
        // Measured INERT on the 1412-file corpus (2026-09-08): no file's emit moves either
        // way, so nothing here can fail and nothing is proved.  Kept as the A/B for the shape
        // that does reach it — a `CallRef` whose summary answers a plain `Owned` at a site
        // that also has a declared dep — which phase 3's matrix has to build by hand.
        Own::Owned if crate::keys::own_declines("collection") => None,
        Own::Owned | Own::Unknown => callref_declared_borrow_base(data, d_nr, value),
        _ => None,
    }
}

/// The closure-record offsets a callee's return may hand back — every `OpGetDbRef(__closure,
/// off)` in its body whose result is not consumed on the spot by an op that answers no store
/// (`OpGetInt(OpGetDbRef(__closure, 12), 0)` reads a field of a capture; it cannot hand the
/// capture back).  Empty means the return borrows no capture at all.
#[must_use]
pub fn capture_return_offsets(data: &Data, callee_d: u32) -> Vec<i32> {
    let get_dbref = data.def_nr("OpGetDbRef");
    let def_body = data.body(callee_d);
    let vars = def_body.variables();
    let closure_read = |v: &Value| -> Option<i32> {
        let Value::Call(d, args) = v.unspan() else {
            return None;
        };
        if *d != get_dbref || args.len() < 2 {
            return None;
        }
        let (Value::Var(base), Value::Int(off)) = (args[0].unspan(), args[1].unspan()) else {
            return None;
        };
        (vars.label(*base) == "__closure").then_some(*off)
    };
    fn walk(
        node: &Value,
        data: &Data,
        closure_read: &dyn Fn(&Value) -> Option<i32>,
        out: &mut Vec<i32>,
    ) {
        if let Some(off) = closure_read(node) {
            if !out.contains(&off) {
                out.push(off);
            }
            return;
        }
        if let Value::Call(d, args) = node.unspan()
            && !crate::data::is_dbref(data.def(*d).returned().base())
            && let Some(first) = args.first()
            && closure_read(first).is_some()
        {
            // A capture read consumed by a non-store op: skip it, walk the rest.
            for a in &args[1..] {
                walk(a, data, closure_read, out);
            }
            return;
        }
        node.for_each_child(&mut |c| walk(c, data, closure_read, out));
    }
    let mut out = Vec::new();
    walk(&def_body.code, data, &closure_read, &mut out);
    out
}

/// Must a site that would FREE this fn-ref call's result decline?  True where the callee may
/// hand back a capture and no caller variable can witness which store that is.  False where the return borrows no
/// capture, or where the oracle names the capture's variable (one slot, assigned once), which
/// the identity and `OpBindOrCopy` routes then treat exactly like an argument witness.
#[must_use]
pub fn callref_capture_blocks(data: &Data, d_nr: u32, call: &Value) -> bool {
    let Value::CallRef(v_nr, _) = call.unspan() else {
        return false;
    };
    if !callref_captures(data, d_nr, call) {
        return false;
    }
    let targets =
        crate::scopes::collect_fnref_targets(&data.body(d_nr).code, data.body(d_nr).variables());
    let Some(callee) = targets.get(v_nr).copied().filter(|d| *d != u32::MAX) else {
        return true;
    };
    // The callee's return summary says whether what comes back can BE a capture: its deps
    // name `__closure` when the return hands a capture's store back (a record's `??` subject,
    // a capture returned directly, a captured struct's collection field), and only hidden
    // buffers when the chosen arm was COPIED into the caller's `__retbuf` — which is how a
    // `??` over a captured collection is delivered, so nothing there is borrowed.
    let def = data.def(callee);
    let closure_attr = def
        .attributes()
        .iter()
        .position(|a| a.label() == "__closure")
        .map_or(u16::MAX, |i| i as u16);
    if !def.returned().depend().contains(&closure_attr) {
        return false;
    }
    if capture_return_offsets(data, callee).is_empty() {
        return true;
    }
    !matches!(ownership_of(data, d_nr, call), Own::Join { base } if base != u16::MAX)
}

/// loft#1485 — CAN what this call returns be one of the closure's captures?
///
/// The narrow half of [`callref_capture_blocks`], and the only half the source-free gate wants.
/// `callref_captures` asks whether the closure HOLDS a store, which stopped being the same
/// question once a capture-viewing return began to materialise before it escapes: the callee then
/// hands back a copy, and its return summary says so by naming only hidden buffers.
///
/// Deliberately NOT the full `callref_capture_blocks`, which also answers on
/// `capture_return_offsets` and on an `Own::Join` base.  Those legs are right for the sites that
/// ask them and licensed frees this gate must keep declining — five corpus files, four of them
/// `--native` only, when the whole predicate was substituted here.  One question per site: this
/// one asks only whether the RETURN can be the capture.
#[must_use]
pub fn capture_can_be_returned(data: &Data, d_nr: u32, call: &Value) -> bool {
    let Value::CallRef(v_nr, _) = call.unspan() else {
        return false;
    };
    let targets =
        crate::scopes::collect_fnref_targets(&data.body(d_nr).code, data.body(d_nr).variables());
    // An unresolved target keeps the conservative answer, for the reason `callref_captures`
    // gives about a capture that cannot be read.
    let Some(callee) = targets.get(v_nr).copied().filter(|d| *d != u32::MAX) else {
        return true;
    };
    let def = data.def(callee);
    let closure_attr = def
        .attributes()
        .iter()
        .position(|a| a.label() == "__closure")
        .map_or(u16::MAX, |i| i as u16);
    def.returned().depend().contains(&closure_attr)
}

/// Does this call go through a fn-ref that captures something a RETURN COULD BORROW FROM?
///
/// The question matters wherever a site is about to decide that a returned store is the
/// caller's to free.  A capture is reached through `__closure`, a HIDDEN attribute, and two
/// otherwise-reliable readings both get it wrong: `Def::returns_borrowed_view` treats a
/// hidden-only return dep as *"the callee minted this"*, and [`protectable_ref_args`] reports
/// its witness set COMPLETE for a call whose arguments are all scalars — vacuously, because
/// there was nothing to witness.  Together those say *"owned, and fully bracketed"* about a
/// value that is neither: the store belongs to the enclosing scope, and no argument names it.
///
/// So such a fn-ref keeps the conservative answer at every such site.  It costs the leak that
/// was already there; the alternative is releasing a live variable, which is what loft#1114
/// was.
///
/// **What makes a capture dangerous is that it HOLDS A STORE**, and that is narrower than
/// having a capture at all.  The hazard above is a returned value that borrows from the
/// enclosing scope; a captured SCALAR holds no store, so nothing can be borrowed from it, and
/// declining on its account buys nothing.  Read as mere presence this leaked one store per
/// call for `m = 7; g = fn(k) -> P { P { n: m } }` — a closure over an integer returning a
/// freshly minted struct, with no discharge and nothing borrowable anywhere in it
/// (loft#1248).
///
/// The fn-ref type's deps name the CLOSURE RECORD rather than the captured variables, so the
/// question is asked one level in: the record's FIELDS are the captures, and `is_dbref` is
/// the one home for whether a field holds a store.  A dep that is not a resolvable record
/// keeps the conservative answer, because a capture that cannot be read is exactly the one
/// that must not be assumed harmless.
#[must_use]
pub fn callref_captures(data: &Data, d_nr: u32, call: &Value) -> bool {
    let Value::CallRef(v_nr, _) = call.unspan() else {
        return false;
    };
    let vars = data.body(d_nr).variables();
    let Type::Function(_, _, deps, ..) = vars.tp(*v_nr).base() else {
        return false;
    };
    deps.iter().any(|&v| {
        let Type::Reference(clos, _) = vars.tp(v).base() else {
            return true;
        };
        data.def(*clos)
            .attributes()
            .iter()
            .any(|a| crate::data::is_dbref(a.typedef.base()))
    })
}

/// Which definition does this call reach, in EITHER spelling?
///
/// `Call(d, …)` names its callee in the node; `CallRef(v, …)` holds it in a variable, and
/// a reader that matches only the first is blind to the second with nothing to grep for.
/// That blindness is loft#1245: the heap first-bind dispatch on both backends opened with
/// `let Value::Call(..) = … else`, so a fn-ref bind never reached the copy-or-adopt split
/// and fell through to a plain adopt — it ALIASED a borrowed return (against B-Copy) and
/// left a minted one with no owner.
///
/// `None` for anything that is not a call, and for a fn-ref whose target is unresolved or
/// ambiguous — callers read that as "keep the pre-existing conservative emit".
#[must_use]
pub fn callee_of(data: &Data, d_nr: u32, value: &Value) -> Option<u32> {
    if let Some(inner) = Value::place_ref_call_inner(value) {
        return callee_of(data, d_nr, inner);
    }
    match value.unspan() {
        Value::Call(fn_nr, _) => Some(*fn_nr),
        // ⚠ A `-> τ?` fn-ref answers `None`, so every reader above keeps its pre-existing
        // emit for the nullable spelling.  `Optional(Reference)` is the same storage behind
        // a marker, but none of the machinery that handles it for a DIRECT call is wired
        // for a fn-ref: the heap first-bind dispatch matches `Reference` / `Enum(_, true)`
        // and reaches `τ?` only through `nullable_join_first_bind`, which is itself
        // `Call`-only and wants a JOIN with a nameable witness.  Admitting the nullable
        // spelling without that twin frees a store the caller still holds — measured on
        // `1114-a-nullable-heap-capture-…`'s `fn(q: P2s?) -> P2s? { q }`, which became a
        // use-after-free on the interpreter.  loft#1106's `CallRef` twin is what would
        // close it; until then the nullable spelling keeps the leak it already had.
        //
        // Asked through `Data::nullable_struct_payload`, which is the one home for the
        // question in BOTH spellings — the `Optional(Reference(S))` the author writes and
        // the `Enum(__nullable<S>, true)` the field rewrite produces (loft#1114).  Reading
        // `Optional` alone matched nothing here: by the time a return type reaches this,
        // the rewrite has already run.
        //
        // loft#1353 — the nullable spelling IS admitted where the return borrows a VISIBLE
        // argument: the reassign copy the readers emit brackets every ref argument
        // (`protectable_ref_args`, both spellings since loft#1245), so the source-free that
        // follows the copy cannot reach the caller's store, and the copy is what `(B-Copy)`
        // asks of `j = if c { hr(b) } else { d }` — a nullable record from a fn-ref chosen
        // by an `if` aliased the argument's field on the interpreter while `--native`
        // copied.  A return that borrows the CLOSURE (a captured store: the `1114` shape
        // above) is still declined — no caller variable names that store, so the bracket
        // cannot protect it and the freed-source bit would reach it.
        Value::CallRef(v, _) => fnref_target_of(
            function_defs(data, d_nr)
                .rhs
                .get(v)
                .map_or(&[], Vec::as_slice),
        )
        .filter(|d| {
            let def = data.def(*d);
            data.nullable_struct_payload(def.returned()).is_none()
                || !fnref_return_borrows_closure(def)
        }),
        _ => None,
    }
}

/// The parameters and return a call through a function value declares, when no definition
/// behind the value is known (a `fn(…)` parameter) and the answer is a keyed collection.
///
/// A function value reaches a store only through its arguments, its captures and what it
/// mints.  A keyed lambda's answered capture is copied (`Parser::capture_read_root`), so the
/// arguments are every store its answer can share, and the witness set they make is complete:
/// the keyed bind frees a minted answer and spares an argument's.  Without it the set read
/// incomplete and a minted answer was never freed, one store per call (@PLN239 P4 S7, probe
/// `a4-keyed-mint-through-a-parameter`).  `LOFT_NO_VALUE_CALL_WITNESS=1` answers none.
pub(crate) fn value_call_signature(
    data: &Data,
    d_nr: u32,
    call: &Value,
) -> Option<(Vec<Type>, Type)> {
    if crate::env_once!(std::env::var_os("LOFT_NO_VALUE_CALL_WITNESS").is_some()) {
        return None;
    }
    keyed_value_call(data, d_nr, call)
}

/// The declared parameters and answer of a call through a function value whose answer is a
/// keyed collection; `None` for any other call.  The store records read it whatever the
/// lowering switches say, since they judge what the lowering did.
pub(crate) fn keyed_value_call(data: &Data, d_nr: u32, call: &Value) -> Option<(Vec<Type>, Type)> {
    let Value::CallRef(v, _) = call.unspan() else {
        return None;
    };
    let Type::Function(params, ret, _, _) = data.body(d_nr).variables.tp(*v).base() else {
        return None;
    };
    crate::parser::vectors::is_keyed(ret.base()).then(|| (params.clone(), (**ret).clone()))
}

/// The witnesses a keyed answer of an unresolved value call is guarded by — the slots of its
/// arguments, every store it can share ([`value_call_signature`]) — or `None` where the call
/// is no such call or an argument names no slot.  Every keyed lift of such a call reads this.
pub(crate) fn value_call_witnesses(data: &Data, d_nr: u32, call: &Value) -> Option<Vec<u16>> {
    value_call_signature(data, d_nr, call)?;
    let (bases, complete) = protectable_ref_args(data, d_nr, call);
    complete.then_some(bases)
}

/// Does this lambda's return borrow its CLOSURE — a captured store no caller variable
/// names?
///
/// A return dep that names no visible parameter names the closure record
/// (`fnref_result_type` reads the same fact at the call: an index past the visible
/// arguments is the fn-ref slot's own record).  The visible parameters are the leading
/// non-hidden attributes; a hidden one (a text work buffer, the `__closure` record) is
/// not a caller-supplied store.
fn fnref_return_borrows_closure(def: &crate::data::Definition) -> bool {
    let visible = def.attributes().iter().filter(|a| !a.hidden).count();
    // The hidden RETURN BUFFER is past the visible parameters too, and it is the caller's,
    // not the closure's: a `-> S?` lambda took one once nullable records took the buffer
    // (`@FR-N-Road`), and read as a closure borrow its call was declined and aliased.
    let buffer = def.hidden_return_buffer_attr();
    def.returned()
        .depend()
        .iter()
        .any(|&a| a == u16::MAX || (a as usize >= visible && buffer != Some(a as usize)))
}

/// See [`HeapDelivery`].
#[must_use]
pub fn heap_return_delivery(data: &Data, d_nr: u32) -> HeapDelivery {
    // A function placed from its header answers as its body did (@PLN249's gate): a name
    // the body read off a variable — the ret buffer's placeholder keeps `__retbuf` where
    // `RetPromotion::Rename` gave the attribute the returned local's name — is not in the
    // declaration.
    if let Some(&(_, _, code)) = data.returns_elsewhere.get(&d_nr)
        && let Some(delivery) = delivery_of_code(code)
    {
        return delivery;
    }
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let Some(deps) = def.returned.heap_dep() else {
        return HeapDelivery::NotHeap;
    };
    if deps.is_empty() {
        return HeapDelivery::Owned;
    }
    let vars = &def_body.variables;
    // A parameter's variable carries its attribute's name; a function placed from a header
    // (@PLN249) has only the attributes, and the attribute says whether the compiler made it.
    let label = |d: u16| {
        if usize::from(d) < usize::from(vars.count()) {
            vars.label(d)
        } else {
            def.attributes
                .get(usize::from(d))
                .filter(|a| a.name_made)
                .map_or("", |a| a.name.as_str())
        }
    };
    if deps
        .iter()
        .any(|&d| d != u16::MAX && is_synth_buffer(label(d)))
    {
        HeapDelivery::RetBuf
    } else {
        HeapDelivery::View
    }
}

/// @PLN104 — the loft#568 interpreter-orphan predicate, in ONE place so the promotion
/// oracle (`report_tret_promotions`) and the `--show-ownership` overlay name the same
/// class.  Returns the risk kind when a text-returning fn hands owned text back BY VALUE:
/// its return is backed FRAME-LOCALLY (`Owned`, or a `Borrowed`/`Join` of a LOCAL — not an
/// argument the caller owns and outlives the frame) AND is not already delivered through a
/// hidden `&text` retbuf.  The interpreter orphans such a return (the `String` dies with
/// the frame); native RAII drops it.  `None` = safe: already buffered, borrows an argument,
/// or not a text return.
#[must_use]
pub fn text_return_orphan_risk(data: &Data, d_nr: u32) -> Option<&'static str> {
    use crate::data::Type;
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if !matches!(def.returned().base(), Type::Text(_)) {
        return None;
    }
    // Only a HIDDEN `&text` buffer delivers a return.  A user-written `&text` parameter
    // is the caller's variable — counting it here left `fn f(s: &text, c) -> text { if c
    // { return mk() } … }` unbuffered, and `--native` then wrote the returned text INTO
    // `s` (loft#1338).  `text_work_buffers` is the one home for the count.
    if def.text_work_buffers() > 0 {
        return None;
    }
    // An argument REBOUND in the body to a value of this frame (`v = o` copies `o` into a store
    // the frame owns and frees: `v: vector<text>["__vdb_1"]`) does not hold only the caller's
    // store, so a text read out of it is frame-local text, not a borrow of the argument
    // (loft#2645).  `LOFT_NO_REBOUND_ARG_TEXT_COPY=1` reads it as the argument again.
    let rebound_to_frame = |base: u16| {
        !crate::env_once!(std::env::var_os("LOFT_NO_REBOUND_ARG_TEXT_COPY").is_some())
            && def_body
                .variables
                .tp(base)
                .depend()
                .iter()
                .any(|&w| w != base && !def_body.variables.is_argument(w))
    };
    let borrows_arg = |base: u16| {
        base != u16::MAX && def_body.variables.is_argument(base) && !rebound_to_frame(base)
    };
    // A returned TEXT LOCAL is a view of this frame whatever bound it: a text `Set` copies
    // bytes into the local's own `String` (`OpAppendText`), so `t = text_src(i, s); return t`
    // hands up `t`'s buffer, not the argument `text_src` borrowed.  The ownership oracle
    // follows the binding to `s` — the right answer for the STORE question it exists for,
    // and one that left this local orphaned on every call.  A `&text` place
    // (`RefVar`) and an argument are the caller's.
    let mut returns_text_local = false;
    let vars = &def_body.variables;
    // The value may stand at the end of a block or in an arm: `return s[i..] ?? ""` answers the
    // temporary of the `??`, which is a local of that value's own block (loft#3144).
    // So does a call that fills a hidden buffer: the buffer is this frame's, though the callee
    // may answer an argument on another path.
    fn yields(e: &Value, data: &Data, local: &dyn Fn(u16) -> bool) -> bool {
        match e.unspan() {
            Value::Var(v) => local(*v),
            Value::Call(d, _) => data.def(*d).text_work_buffers() > 0,
            Value::Block(b) => b.operators.last().is_some_and(|x| yields(x, data, local)),
            Value::Insert(ops) => ops.last().is_some_and(|x| yields(x, data, local)),
            Value::If(_, a, b) => yields(a, data, local) || yields(b, data, local),
            _ => false,
        }
    }
    let is_text_local = |e: &Value| {
        yields(e, data, &|v| {
            !vars.is_argument(v)
                && !matches!(vars.tp(v), Type::RefVar(_))
                && matches!(vars.tp(v).base(), Type::Text(_))
        })
    };
    if let Some(tail) = fn_body_tail(&def_body.code) {
        returns_text_local |= is_text_local(tail);
    }
    def_body.code.walk(&mut |v| {
        if let Value::Return(inner) = v {
            returns_text_local |= is_text_local(inner);
        }
    });
    if returns_text_local {
        return Some("view-of-local");
    }
    // The tail first, then every early `return`: each is a delivery site, and one that
    // hands back frame-local text is enough to orphan (loft#1338).  The kind named is the
    // first risky site's, which is what the promotion needs to know — it re-routes ALL of
    // them through the one buffer.
    let mut own = Ownership::new(data);
    let tail = own.return_ownership(d_nr);
    std::iter::once(tail)
        .chain(own.early_return_ownerships(d_nr))
        .find_map(|o| match o {
            // @PLN155 phase 2 — **the reader the empty-diff prediction found.**  `Unknown` fell
            // to the `_ => None` below, and `None` here means *no risky delivery site*, so the
            // text return lost its caller buffer and went back to a frame-local `__ret_N`.
            // That is a promotion decision changing on a verdict nobody chose: the arm was
            // written when `Owned` was the only answer this shape could give.  Kept joined —
            // an underivable tail is at least as risky as an owned one, never less.
            Own::Owned | Own::Unknown => Some("owned-by-value"),
            Own::Borrowed { base } if !borrows_arg(base) => Some("view-of-local"),
            Own::Join { base } if !borrows_arg(base) => Some("join-of-local"),
            _ => None,
        })
}

/// Public, test-facing entry: the owned-slot reassignment sites of function `d_nr`.
#[must_use]
pub fn reassign_sites(data: &Data, d_nr: u32) -> Vec<ReassignSite> {
    Ownership::new(data).reassign_sites(d_nr)
}

/// The `local_source` over-free fix's input: the heap slots that hold an OWNED
/// store displaced by a later `Borrowed`/`Join` reassignment (`prior=Owned`). The
/// scope pass strips these slots' deps so the owned path deep-copies + frees them
/// (the displaced store would otherwise be orphaned — the `chosen = dflt(); … chosen
/// = pool[wj]` leak). Operates on the pre-scope `(code, function)` directly.
#[must_use]
pub fn displaced_owned_slots(code: &Value, function: &Function, data: &Data) -> HashSet<u16> {
    Ownership::new(data)
        .reassign_sites_of(code, function)
        .into_iter()
        .filter(|s| {
            // @PLN155 phase 2 — spelled, not inherited: the slot's PRIOR verdict decides
            // whether a displaced store needs the strip, and an underivable prior kept the
            // `Owned` answer it had.  Reading a bare `Own::Owned` would silently stop
            // stripping there, which orphans the displaced store rather than protecting it.
            matches!(s.prior, Own::Owned | Own::Unknown)
                && matches!(s.rhs, Own::Borrowed { .. } | Own::Join { .. })
                // A retbuf-promoted PARAM slot is NOT this fix's territory: the
                // dep-strip would disable the dep-carrying explicit reassign-free
                // (the p462 `_rb_w_` witness partner) while codegen's dep-empty
                // pre-Set free excludes arguments — the displaced first store
                // then leaks one per call (p462_cond_reassign_retbuf under
                // gate-ON, M×N).  Param-slot displaced frees stay with the
                // witness mechanism.
                && !function.is_argument(s.var)
        })
        .map(|s| s.var)
        .collect()
}

/// Public, test-facing entry: the over-free free SITES of function `d_nr` (the
/// append element source-frees + return-buffer-aliasing deliveries, with class +
/// borrow base) — the Gap-A/B context the Stage-3 fix reads.
#[must_use]
pub fn free_sites(data: &Data, d_nr: u32) -> Vec<FreeSite> {
    Ownership::new(data).free_sites(d_nr)
}

/// THE own-vs-borrow oracle: the ownership of `value` as produced in function
/// `d_nr`, with the borrow `base` resolved (interprocedurally for a call — the
/// callee's borrowed param mapped to the caller's argument). This is the ONE fact
/// every own-vs-borrow chokepoint READS instead of re-deriving — the unification
/// entry point (the OWNERSHIP_MODEL north star).
#[must_use]
/// Answers @FR-O-Owner for one value: which single thing owns this store.  Every heap store
/// has exactly one owner at any moment, and this is where that is decided.
///
/// This IS @FR-O-Oracle — the one own-vs-borrow derivation, taken from the IR (a store mint
/// is `Owned`, a projection is `Borrowed(base)`, a call resolves through the callee's return
/// summary).  ⚠ It does NOT read `deps`: the dep list is a separate, cheaper stand-in for
/// the same question (@FR-O-Proxy) that is unsound alone.  A chokepoint should read here.
pub fn ownership_of(data: &Data, d_nr: u32, value: &Value) -> Own {
    if let Some(defs) = memoised_defs(data, d_nr) {
        return ownership_of_with(data, d_nr, value, &defs);
    }
    ownership_of_with(data, d_nr, value, &function_defs(data, d_nr))
}

/// The one function whose [`function_defs`] may be reused, the value once asked, and its view
/// binds once asked ([`view_binds`]); kept in its program's `Data` (`Data::defs_memo`), set only
/// inside a [`DefsMemoScope`].
pub(crate) type DefsMemo = (
    u32,
    Option<std::sync::Arc<Defs>>,
    Option<std::sync::Arc<Vec<(u16, u16)>>>,
    Option<std::sync::Arc<std::collections::HashSet<u16>>>,
    Option<std::sync::Arc<std::collections::HashMap<u16, SoleUse>>>,
    Option<std::sync::Arc<ReleasedBinds>>,
);

/// Per local, each bind with whether its slot holds no live store there
/// (`bind_lowering::released_binds`).
pub(crate) type ReleasedBinds = std::collections::HashMap<u16, Vec<(Value, bool)>>;

/// Where a local's store leaves its slot (`bind_lowering::sole_uses`): how many places, and for
/// the first, the `Set` that holds it, that `Set`'s value and whether a loop encloses it.
#[derive(Clone)]
pub(crate) struct SoleUse {
    pub count: u32,
    pub bind: Option<u16>,
    pub value: Value,
    pub in_loop: bool,
}

/// A span in which ONE function's body cannot change, so its [`function_defs`] is computed on
/// the first [`ownership_of`] about it and reused for every later one (loft#1697).
///
/// `ownership_of` re-derives the whole function's definitions per question, and the native
/// emitter asks per assignment and per rewrite candidate — so emitting a function cost the
/// square of its size: a 1 500-function program spent 2 s in codegen where it had spent
/// 33 ms.  The memo is held only inside this span, because the scope pass REWRITES bodies
/// (the reason given on `function_defs`): it is entered where nothing rewrites one — the
/// emission of a single function — for this `Data` and this function, and it restores whatever
/// it replaced when dropped, so a nested span leaves the outer one intact.
pub(crate) type DefsMemoScope = crate::data::ScopedSpan;

pub(crate) fn defs_memo_scope(data: &Data, d_nr: u32) -> DefsMemoScope {
    data.defs_memo
        .open::<DefsMemo>((d_nr, None, None, None, None, None))
}

/// The callee facts every ownership question in one span shares: per function, the round's
/// definitions walk and the return class.  Both are functions of that function's body (and
/// its callees') alone, so they hold while no body changes — the span is opened only where
/// `Data` is borrowed SHARED for its whole length (the scope scan of one function, the
/// native emission of one), which the borrow checker keeps true.
///
/// Without it every question started from nothing: the scope pass asks per assignment
/// (`ownership_of`, `binds_the_callees_minted_store`) and each re-derived the return class
/// of every callee down the chain, so a check of a 167-module program spent most of its
/// cold minute there (loft#2620).  A class is shared only when its derivation met no
/// recursion cut above its own frame ([`Ownership::return_ownership`]): such a class is the
/// one a question about that function alone derives.
pub(crate) struct SpanMemo {
    round_defs: HashMap<u32, std::sync::Arc<Defs>>,
    ret: HashMap<u32, Own>,
    /// The scope pass's callee facts, each a function of bodies alone: which `&` parameters a
    /// callee reassigns (`scopes::view_walk::reassigned_ref_params`), and whether a callee's
    /// parameter is dead where it disturbs a place (`scopes::reshape_refusals::
    /// param_dead_at_disturbance`, keyed with the addresses of the maps and store it was asked
    /// against).  Every view walk asks them at each call it meets, and a walk runs nested in
    /// another, so a callee's body was walked again per walk and per call site.
    reassigned: HashMap<u32, HashSet<u16>>,
    dead: HashMap<DeadKey, bool>,
    /// Whether a field of a record can hold another record, as (the record, the field's byte
    /// offset, the other record) — `scopes::reshape_refusals::place_holds`, asked of every
    /// place a callee disturbs at every call a walk judges.  A fact of types alone.
    holds: HashMap<(u32, u32, u32), bool>,
}

/// A `param_dead_at_disturbance` question: the callee, the place, the parameter, and the
/// addresses of the removed and disturbed maps and the store it is asked against.
pub(crate) type DeadKey = (u32, (u16, u32), u16, usize, usize, usize);

/// The open span's answer to a callee-fact question, `None` when none is open or it was not
/// asked yet.  The caller computes a missing answer OUTSIDE the span's lock (its walk may ask
/// the span again) and stores it with [`span_put_reassigned`] / [`span_put_dead`].
pub(crate) fn span_reassigned(data: &Data, d_nr: u32) -> Option<HashSet<u16>> {
    data.span_memo
        .with(|m: Option<&mut SpanMemo>| m.as_ref()?.reassigned.get(&d_nr).cloned())
}

pub(crate) fn span_put_reassigned(data: &Data, d_nr: u32, got: &HashSet<u16>) {
    data.span_memo.with(|m: Option<&mut SpanMemo>| {
        if let Some(s) = m {
            s.reassigned.insert(d_nr, got.clone());
        }
    });
}

pub(crate) fn span_dead(data: &Data, key: &DeadKey) -> Option<bool> {
    data.span_memo
        .with(|m: Option<&mut SpanMemo>| m.as_ref()?.dead.get(key).copied())
}

pub(crate) fn span_put_dead(data: &Data, key: DeadKey, dead: bool) {
    data.span_memo.with(|m: Option<&mut SpanMemo>| {
        if let Some(s) = m {
            s.dead.insert(key, dead);
        }
    });
}

pub(crate) fn span_holds(data: &Data, key: (u32, u32, u32)) -> Option<bool> {
    data.span_memo
        .with(|m: Option<&mut SpanMemo>| m.as_ref()?.holds.get(&key).copied())
}

pub(crate) fn span_put_holds(data: &Data, key: (u32, u32, u32), holds: bool) {
    data.span_memo.with(|m: Option<&mut SpanMemo>| {
        if let Some(s) = m {
            s.holds.insert(key, holds);
        }
    });
}

pub(crate) type OwnershipMemoScope = (crate::data::ScopedSpan, crate::data::ScopedSpan);

/// Open a span in which no body of `data` changes: see [`SpanMemo`].  Restores whatever span
/// it replaced when dropped, so a nested one leaves the outer one intact.
pub(crate) fn ownership_memo_scope(data: &Data) -> OwnershipMemoScope {
    let facts = data.span_memo.open(SpanMemo {
        round_defs: HashMap::default(),
        ret: HashMap::default(),
        reassigned: HashMap::default(),
        dead: HashMap::default(),
        holds: HashMap::default(),
    });
    (facts, data.open_droppable_memo())
}

fn span_return_class(data: &Data, d_nr: u32) -> Option<Own> {
    data.span_memo
        .with(|m: Option<&mut SpanMemo>| m.as_ref()?.ret.get(&d_nr).copied())
}

fn span_put_return_class(data: &Data, d_nr: u32, class: Own) {
    data.span_memo.with(|m: Option<&mut SpanMemo>| {
        if let Some(s) = m {
            s.ret.insert(d_nr, class);
        }
    });
}

/// The round's definitions walk of `d_nr` ([`collect_defs`] over its body), from the open
/// span, computed there on first use; `None` with no span open for this `Data`.
fn span_round_defs(data: &Data, d_nr: u32) -> Option<std::sync::Arc<Defs>> {
    let open = data
        .span_memo
        .with(|m: Option<&mut SpanMemo>| Some(m.as_ref()?.round_defs.get(&d_nr).cloned()))?;
    if let Some(defs) = open {
        return Some(defs);
    }
    let mut defs = Defs::default();
    collect_defs(&data.body(d_nr).code, &FillOps::of(data), &mut defs);
    let defs = std::sync::Arc::new(defs);
    data.span_memo.with(|m: Option<&mut SpanMemo>| {
        if let Some(s) = m {
            s.round_defs.insert(d_nr, defs.clone());
        }
    });
    Some(defs)
}

/// The memoised definitions of `d_nr`, computed on first use, when a [`DefsMemoScope`] for this
/// `Data` and this function is open; `None` otherwise.
fn memoised_defs(data: &Data, d_nr: u32) -> Option<std::sync::Arc<Defs>> {
    let open = data.defs_memo.with(|m: Option<&mut DefsMemo>| match m {
        Some((n, got, _, _, _, _)) if *n == d_nr => Some(got.clone()),
        _ => None,
    })?;
    if let Some(defs) = open {
        return Some(defs);
    }
    let defs = std::sync::Arc::new(function_defs(data, d_nr));
    data.defs_memo.with(|m: Option<&mut DefsMemo>| {
        if let Some((n, got, _, _, _, _)) = m
            && *n == d_nr
        {
            *got = Some(defs.clone());
        }
    });
    Some(defs)
}

/// Each local's binds with whether its slot is released there (`bind_lowering::released_binds`),
/// memoised as [`view_binds`] is.
pub(crate) fn released_binds(
    data: &Data,
    d_nr: u32,
    collect: impl FnOnce() -> ReleasedBinds,
) -> std::sync::Arc<ReleasedBinds> {
    let held = data.defs_memo.with(|m: Option<&mut DefsMemo>| match m {
        Some((n, _, _, _, _, rel)) if *n == d_nr => Some(rel.clone()),
        _ => None,
    });
    match held {
        Some(Some(rel)) => rel,
        Some(None) => {
            let rel = std::sync::Arc::new(collect());
            data.defs_memo.with(|m: Option<&mut DefsMemo>| {
                if let Some((n, _, _, _, _, held)) = m
                    && *n == d_nr
                {
                    *held = Some(rel.clone());
                }
            });
            rel
        }
        None => std::sync::Arc::new(collect()),
    }
}

/// Where each local of `d_nr`'s store leaves its slot (`bind_lowering::sole_uses`), memoised as
/// [`view_binds`] is: once per [`DefsMemoScope`] over this function, on every call outside one.
pub(crate) fn sole_uses(
    data: &Data,
    d_nr: u32,
    collect: impl FnOnce() -> std::collections::HashMap<u16, SoleUse>,
) -> std::sync::Arc<std::collections::HashMap<u16, SoleUse>> {
    let held = data.defs_memo.with(|m: Option<&mut DefsMemo>| match m {
        Some((n, _, _, _, uses, _)) if *n == d_nr => Some(uses.clone()),
        _ => None,
    });
    match held {
        Some(Some(uses)) => uses,
        Some(None) => {
            let uses = std::sync::Arc::new(collect());
            data.defs_memo.with(|m: Option<&mut DefsMemo>| {
                if let Some((n, _, _, _, held, _)) = m
                    && *n == d_nr
                {
                    *held = Some(uses.clone());
                }
            });
            uses
        }
        None => std::sync::Arc::new(collect()),
    }
}

/// The locals of `d_nr` whose slot receives ONE store in the body ([`bound_once_locals`]),
/// memoised as [`view_binds`] is: once per [`DefsMemoScope`] over this function, on every call
/// outside one.
pub(crate) fn bound_once(
    data: &Data,
    d_nr: u32,
    collect: impl FnOnce() -> std::collections::HashSet<u16>,
) -> std::sync::Arc<std::collections::HashSet<u16>> {
    let held = data.defs_memo.with(|m: Option<&mut DefsMemo>| match m {
        Some((n, _, _, once, _, _)) if *n == d_nr => Some(once.clone()),
        _ => None,
    });
    match held {
        Some(Some(once)) => once,
        Some(None) => {
            let once = std::sync::Arc::new(collect());
            data.defs_memo.with(|m: Option<&mut DefsMemo>| {
                if let Some((n, _, _, held, _, _)) = m
                    && *n == d_nr
                {
                    *held = Some(once.clone());
                }
            });
            once
        }
        None => std::sync::Arc::new(collect()),
    }
}

/// The binds `w = <projection of root>` in `d_nr`'s body, as `(w, root)`: `collect` walks the
/// body for them once per [`DefsMemoScope`] over this function, and on every call outside one.
/// They are a function of the body alone, which cannot change while the scope is open, and the
/// scope drops them with itself (@PLN229: the bind lowering asked for them per reassignment, a
/// walk of the whole body each time).
pub(crate) fn view_binds(
    data: &Data,
    d_nr: u32,
    collect: impl FnOnce() -> Vec<(u16, u16)>,
) -> std::sync::Arc<Vec<(u16, u16)>> {
    let held = data.defs_memo.with(|m: Option<&mut DefsMemo>| match m {
        Some((n, _, binds, _, _, _)) if *n == d_nr => Some(binds.clone()),
        _ => None,
    });
    match held {
        Some(Some(binds)) => binds,
        Some(None) => {
            let binds = std::sync::Arc::new(collect());
            data.defs_memo.with(|m: Option<&mut DefsMemo>| {
                if let Some((n, _, held, _, _, _)) = m
                    && *n == d_nr
                {
                    *held = Some(binds.clone());
                }
            });
            binds
        }
        None => std::sync::Arc::new(collect()),
    }
}

/// WHY the oracle answers what it answers about a BINDING — @PLN155 phase 0.
///
/// [`ownership_of`] returns a verdict and hides how much evidence is under it, and the two
/// are not the same fact.  Its `Value::Var` arm answers `Own::Owned` for a var with no local
/// definition and no mint, which is a FALLBACK and not a derivation: nothing about that
/// binding was read, and the permissive value was taken because it is the permissive value.
/// A free licensed by such an answer rests on the deps PROXY alone.
///
/// The census that counts those cannot tell them apart from the verdict, and re-deriving
/// "does this var have a definition" at the census site would be a second spelling of the
/// question this function already owns — which is the defect @PLN155 exists to remove, so
/// the evidence is published here instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OwnEvidence {
    /// The verdict is joined from the binding's own defining right-hand sides.
    Derived,
    /// `OpDatabase` minted a store into this var — a positive fact, no `Set` needed.
    Minted,
    /// A parameter with no local definition: the caller owns it, so `Borrowed` of itself.
    Parameter,
    /// No definition and no mint, but the var IS a SYNTHESIZED delivery buffer
    /// ([`is_synth_buffer`]) — a `__vdb`/`__ref`/`_mvcopy`/`__retbuf` whose store was minted
    /// to back this var alone.  A POSITIVE fact reached without a `Set`: the callee mints
    /// into the caller's buffer, so the caller's frame sees no definition, and reading that
    /// silence as "nothing is known" is what made these two-thirds of @PLN155 phase 0's
    /// `proxy-alone` population.
    SynthBuffer,
    /// No definition, no mint, not a parameter, not a delivery buffer — `Owned` because that
    /// is the default.  This is the fail-open the plan's phase 2 is about.
    Fallback,
}

/// [`ownership_of`] for a BINDING, with the evidence its verdict rests on, against an
/// already-computed [`function_defs`].
///
/// Only the `_with` form exists: every caller asks about MANY bindings of one function (that
/// is what a census is), and a one-shot spelling beside it would be the quadratic trap
/// [`function_defs`] documents, sitting there waiting to be reached for.
#[must_use]
pub(crate) fn ownership_evidence_with(
    data: &Data,
    d_nr: u32,
    v: u16,
    defs: &Defs,
) -> (Own, OwnEvidence) {
    let own = ownership_of_with(data, d_nr, &Value::Var(v), defs);
    // The same three questions the `Value::Var` arm asks, in the same order, read off the
    // same `defs` — so the evidence cannot describe a branch the verdict did not take.
    let has_def = defs
        .rhs
        .get(&v)
        .is_some_and(|rhss| rhss.iter().any(|r| !holds_no_store(data, r)));
    let minted = defs.db_vars.contains(&v);
    let evidence = if has_def {
        OwnEvidence::Derived
    } else if minted {
        OwnEvidence::Minted
    } else if data.body(d_nr).variables.is_argument(v) {
        OwnEvidence::Parameter
    } else if is_synth_buffer(data.body(d_nr).variables.label(v)) {
        // Asked AFTER the parameter test on purpose: a promoted `__retbuf` is an argument and
        // the caller owns that store, so the parameter answer must win.  Only a frame-local
        // delivery buffer reaches here.
        OwnEvidence::SynthBuffer
    } else {
        OwnEvidence::Fallback
    };
    (own, evidence)
}

/// The whole-function half of [`ownership_of`]: every var's defining right-hand
/// sides, the `OpDatabase` vars, and the vars a branch fills in place.
///
/// Split out because it depends on the FUNCTION, not on the value being asked
/// about, while `ownership_of` recomputes it per question. That is quadratic
/// wherever one function is asked many times: a vector literal is one
/// `Set` per element, `scopes::scan_set` asks about each, and each answer walked
/// (and CLONED the right-hand side of) the whole function. 86 400 elements took
/// over 13 minutes at 99 % CPU, reading as a hang.
///
/// A caller that asks repeatedly about ONE function computes this once and passes
/// it to [`ownership_of_with`]. It is deliberately not cached on `Data`: the
/// result is a function of `Definition::code`, which the scope pass REWRITES
/// (`scopes.rs` assigns `definitions[d_nr].code` at four points), so a cache
/// living as long as `Data` would answer from a body that no longer exists —
/// silently, and in the direction that mis-classifies ownership. The memo belongs
/// where a `&Data` borrow already proves the body cannot change underneath it.
#[must_use]
pub(crate) fn function_defs(data: &Data, d_nr: u32) -> Defs {
    let mut defs = Defs::default();
    let def_body = data.body(d_nr);
    collect_defs(&def_body.code, &FillOps::of(data), &mut defs);
    defs.fnref_targets = crate::scopes::collect_fnref_targets(&def_body.code, &def_body.variables);
    defs.fnref_captures =
        crate::scopes::collect_fnref_captures(&def_body.code, &def_body.variables, data);
    defs.multi_assigned = crate::scopes::multi_assigned_in(&def_body.code);
    defs
}

/// [`ownership_of`] against an already-computed [`function_defs`] for `d_nr`.
///
/// The caller owns the obligation the borrow cannot express: `defs` must be the
/// defs of THIS `d_nr`, collected from the body `data` holds now.
#[must_use]
pub(crate) fn ownership_of_with(data: &Data, d_nr: u32, value: &Value, defs: &Defs) -> Own {
    let def_body = data.body(d_nr);
    match Ownership::new(data).classify(value, &def_body.variables, defs) {
        // A TUPLE carries no store of its own: what the value may borrow is one of its
        // members (`@FR-O-Oracle`, loft#2471): its heap members are the witnesses every reader
        // compares against ([`join_witness_members`]).  One no member can witness is the
        // unnameable join every reader copies.
        Own::Join { base }
            if base != u16::MAX
                && join_witness_members(&def_body.variables, base)
                    .is_some_and(|m| m.is_empty()) =>
        {
            Own::Join { base: u16::MAX }
        }
        own => own,
    }
}

/// `LOFT_NO_JOIN_ARG_COPY=1` — a call whose argument is a choice that may view one variable or be
/// a store of its own is witnessed by that one variable: the answer is adopted on the runs that
/// hand the other store back, and it is released twice.
fn join_argument_unwitnessed() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_JOIN_ARG_COPY").is_some())
}

/// `LOFT_NO_TUPLE_JOIN_WITNESS=1` — the writers compare a join's answer against a tuple base's
/// slot, as before loft#2471: the C and rustc writers do not compile it, and the interpreter
/// reads the slot's first bytes as the record, adopting a member that is not first (the
/// re-free the store records report).
pub fn tuple_join_witness_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_TUPLE_JOIN_WITNESS").is_some())
}

/// The members a join's TUPLE base is witnessed by: each heap member, any of which a callee or
/// an arm can hand back of it (loft#2471, loft#2472).  `None` for a base that is no tuple (the
/// base itself is the witness); `Some(empty)` for a tuple no member of which can witness (a heap
/// member inside a nested tuple), which the oracle answers as a join with no witness at all.
/// Every reader of an [`Own::Join`] base asks this, so the three writers compare against the
/// same places: the answer is copied where its store is ANY of them.
#[must_use]
pub fn join_witness_members(vars: &Function, base: u16) -> Option<Vec<u16>> {
    if base == u16::MAX || tuple_join_witness_off() {
        return None;
    }
    let Type::Tuple(elems) = vars.tp(base).base() else {
        return None;
    };
    let mut found = Vec::new();
    for (i, e) in elems.iter().enumerate() {
        if crate::data::tuple_heap_leaves(e) == 0 {
            continue;
        }
        if matches!(e.base(), Type::Tuple(_)) {
            return Some(Vec::new());
        }
        found.push(u16::try_from(i).ok()?);
    }
    Some(found)
}

/// True when `classify` resolves a `Call(d, …)` STRUCTURALLY — a store mint
/// (`OpDatabase`/`OpNewRecord` → `Owned`) or a projection (`OpGetField` &c → the
/// `Borrowed(base)` view into arg 0) — rather than through the callee's
/// interprocedural return summary (`call_ownership`). The @PLN94 oracle's transfer
/// routes only NON-structural (genuine user/native) calls through its independent
/// `call_own`; these primitives carry fixed ownership semantics both analyses share,
/// so it must delegate them to `ownership_of` instead of the summary path (else a
/// projection local is mis-classed `Owned` — the over-free/unsound direction).
///
/// It lists EVERY `Call` arm of `Ownership::classify` that does not reach
/// `call_ownership`: the mint, the projection and `OpSlotTag`, which `classify` reads
/// through to the field it tags.  A slot-tagged projection (`_slot_s_1 = OpSlotTag(
/// OpGetField(s, …))`, a link walked with `s = &s.e`) has no loft body, so the summary path
/// answers `Owned` for a view of `s`.  A new structural arm in `classify` belongs here too.
#[must_use]
pub fn classifies_structurally(data: &Data, d: u32) -> bool {
    d == data.def_nr("OpDatabase")
        || d == data.def_nr("OpNewRecord")
        || d == data.def_nr("OpSlotTag")
        || data.op_sets().projections.contains(&d)
}

/// Does this value hold NO STORE at all — a `null` literal, or the reference null sentinel
/// `Parser::convert` lowers it to in a reference-typed position?  Such a value neither needs
/// protecting nor can be borrowed from, and in a join it is the identity: the other arm's
/// class is the pair's.  The one spelling of that fact for the classifier, the argument
/// witness and the view-root walk.
#[must_use]
pub(crate) fn holds_no_store(data: &Data, value: &Value) -> bool {
    match value.unspan() {
        Value::Null => true,
        Value::Call(d, args) => args.is_empty() && data.def(*d).name() == "OpNullRefSentinel",
        _ => false,
    }
}

/// The value a two-arm `if` DELIVERS when one arm holds no store: the other arm.  A tagged
/// nullable slot is read as `if <present> { <payload projection> } else { nullref }`
/// (`Parser::emit_nullable_slot_read`), and for every question about ownership — does this
/// bind a view, what does it own, may it be freed at a rebind — the pair answers as its
/// present arm does.  Any other value answers as itself, so a caller can read through
/// unconditionally.
#[must_use]
pub(crate) fn through_null_arm<'v>(data: &Data, value: &'v Value) -> &'v Value {
    if let Value::If(_, then, els) = value.unspan() {
        if holds_no_store(data, els) {
            return through_null_arm(data, then);
        }
        if holds_no_store(data, then) {
            return through_null_arm(data, els);
        }
    }
    value
}

/// The bare verdict name (no base) — for the free-site dump's `class=` field.
fn own_kind(own: Own) -> &'static str {
    match own {
        Own::Owned => "Owned",
        Own::Borrowed { .. } => "Borrowed",
        Own::Join { .. } => "Join",
        // A dump, so it says what the verdict IS rather than folding it onto a neighbour —
        // this is the one family of readers where `Unknown` must be visible on sight.
        Own::Unknown => "Unknown",
    }
}

/// A readable `Owned` / `Borrowed(base=<name>)` / `Join(base=<name>)`, resolving the
/// base var to its name in `func`'s space (`?` when unresolved).
pub fn fmt_own(own: Own, func: &Function) -> String {
    let base = |b: u16| {
        if b == u16::MAX {
            "?".to_string()
        } else {
            func.name(b).to_string()
        }
    };
    match own {
        Own::Owned => "Owned".to_string(),
        Own::Unknown => "Unknown".to_string(),
        Own::Borrowed { base: b } => format!("Borrowed(base={})", base(b)),
        Own::Join { base: b } => format!("Join(base={})", base(b)),
    }
}

/// @PLN103 P1.4 — is `name` a SYNTHESIZED owned buffer (a var whose store the var
/// itself owns: the vector-delivery / NRVO / materialise-copy / return buffers)?
/// A `Borrowed` verdict whose base is one of these (or the var itself) is really an
/// OWNED store held via that buffer, not an alias of a live sibling (P0.2 finding).
#[must_use]
pub fn is_synth_buffer(name: &str) -> bool {
    name.starts_with("__vdb")
        || name.starts_with("__ref")
        || name.starts_with("_mvcopy")
        || name == "__retbuf"
}

/// @PLN107 value-struct completeness — is `ty` a `value struct` local (a `Type::Reference`
/// whose record is marked in `Data.value_structs`)? Such a local always OWNS its store: a
/// value struct read out of a field/element is COPIED (§ `scopes::value_struct_copy`), never
/// aliased, so a never-read mutation of it is a lost write. A plain reference struct is also a
/// `Type::Reference` but NOT value-marked → aliases → not owned here. `&value struct` is a
/// `RefVar` (excluded upstream), so only the bare value-struct binding reaches this.
fn is_value_struct_local(ty: &crate::data::Type, data: &Data) -> bool {
    matches!(ty, crate::data::Type::Reference(d, _) if data.is_value_struct(*d))
}

/// Does another variable resolve to the same synthesized backing buffer as `v`?
///
/// A synth base normally reads as "owns its store, held via that delivery buffer": the
/// buffer was minted to back `v` alone, so `v` is a private copy and a write into it is
/// lost.  `w = &v` on a local vector mints nothing — `w` takes `v`'s existing buffer — so
/// BOTH resolve to it and the write through `w` reaches `v`.  Sharing is what separates
/// the two, and it is the same fact `--show-ownership` renders when two rows come back
/// `Owned (backing=__vdb_1)`.
///
/// Without this the dead-store lint fired on `w = &v` — the write-through cure its own
/// message recommends — and a warning gates a library's CI (loft#670).
fn is_shared_backing(data: &Data, d_nr: u32, func: &Function, v: u16, base: u16) -> bool {
    (0..func.var_count())
        .map(|u| u as u16)
        .filter(|&u| u != v && u != base)
        .any(|u| {
            matches!(
                ownership_of(data, d_nr, &Value::Var(u)),
                Own::Borrowed { base: b } | Own::Join { base: b } if b == base
            )
        })
}

/// @PLN103 P1.4 — render `own` for the ownership overlay (the P0.2 rendering rule,
/// corrected in P1): `ownership_of` reports a bare argument as `Borrowed{base=self}`
/// (self-base) and an owned delivery buffer as `Borrowed{base=<buffer>}`, neither of
/// which is a dangerous alias — so translate them:
/// - **self-base** (`base == v`): the var is an argument with no local def → it borrows
///   the CALLER's value → `Borrowed(caller-arg)`.
/// - **synthesized-buffer base** (`base != v`, [`is_synth_buffer`]): the var OWNS its
///   store, held via that delivery buffer → `Owned (backing=<name>)`.
/// - any other `Borrowed{base=X}` → a genuine ALIAS of a live sibling `X` (the dangerous
///   case) → `Borrowed(base=<name>)`.
///
/// `Join` is NEVER translated (a real runtime split). RENDERER-ONLY — `ownership_of`
/// stays faithful (Out-of-scope §1); `v` is the var being classified (for self-base).
#[must_use]
pub fn render_own(own: Own, func: &Function, v: u16) -> String {
    let name = |b: u16| {
        if b == u16::MAX {
            "?".to_string()
        } else {
            func.name(b).to_string()
        }
    };
    match own {
        Own::Owned => "Owned".to_string(),
        Own::Unknown => "Unknown".to_string(),
        Own::Borrowed { base: b } if b == v => "Borrowed(caller-arg)".to_string(),
        Own::Borrowed { base: b } if b != u16::MAX && is_synth_buffer(func.label(b)) => {
            format!("Owned (backing={})", name(b))
        }
        Own::Borrowed { base: b } => format!("Borrowed(base={})", name(b)),
        Own::Join { base: b } => format!("Join(base={})", name(b)),
    }
}

/// Print every function's verdicts when `LOFT_MATERIALIZE_DUMP` is set. Called from
/// `scopes::check`; a no-op otherwise. Behaviour-neutral — diagnostics only.
pub fn dump_all(data: &Data) {
    if crate::env_once!(std::env::var_os("LOFT_MATERIALIZE_DUMP").is_none()) {
        return;
    }
    let mut own = Ownership::new(data);
    // @PLN90 — the tally: `avoidable` is the north-star elimination worklist; `implicit`
    // is model-inherent ownership (silent, not a copy-to-fix); `forced` is informational;
    // `internal` is a copy of a compiler-generated source — a developer-worklist copy we may
    // eliminate, but excluded from the user-facing report (item 1).
    let (mut avoidable_copies, mut implicit_copies, mut forced_copies, mut internal_copies) =
        (0u32, 0u32, 0u32, 0u32);
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) {
            continue;
        }
        for r in analyze_fn(d_nr, &def_body.code, &def_body.variables, data, env_tier()).0 {
            let bucket = match r.class {
                CopyClass::Eliminated => "eliminated",
                CopyClass::Avoidable => {
                    avoidable_copies += 1;
                    "AVOIDABLE"
                }
                CopyClass::Implicit => {
                    implicit_copies += 1;
                    "implicit"
                }
                CopyClass::Forced => {
                    forced_copies += 1;
                    "forced"
                }
                CopyClass::Internal => {
                    internal_copies += 1;
                    "internal"
                }
            };
            // @PLN90 item 2 — the copy-site location, when the emitting op carried a span.
            // Makes a `<record>` element-set copy (no named target) actionable.
            let at = r
                .loc
                .as_ref()
                .map_or_else(String::new, |p| format!(" at {p}"));
            eprintln!(
                "MAT fn={} v={}({}) src={} verdict={:?} bucket={} [{}]{}",
                def.name, r.var_nr, r.var_name, r.source, r.verdict, bucket, r.reason, at
            );
        }
        // The ownership fact (inert): the return class + the owned-slot
        // reassignments, each with its borrow base. The over-free leak shape is a
        // `prior=Owned rhs=Join(...)` row.
        let fvars = &def_body.variables;
        eprintln!(
            "OWN fn={} return={}",
            def.name,
            fmt_own(own.return_ownership(d_nr), fvars)
        );
        for s in own.reassign_sites(d_nr) {
            eprintln!(
                "OWN fn={} reassign v={}({}) prior={} rhs={}",
                def.name,
                s.var,
                s.var_name,
                fmt_own(s.prior, fvars),
                fmt_own(s.rhs, fvars)
            );
        }
        // The free SITES (Gap A) + borrow base (Gap B), now interprocedurally
        // resolved (a call source's base is the CALLER's argument), still inert.
        for s in own.free_sites(d_nr) {
            eprintln!(
                "OWN fn={} free kind={:?} slot={}({}) class={} base={}",
                def.name,
                s.kind,
                s.slot,
                s.slot_name,
                own_kind(s.class),
                s.base_name.as_deref().unwrap_or("-")
            );
        }
    }
    // @PLN90 — the worklist headline: avoidable = the north-star target (teach the analysis
    // to borrow these so they auto-eliminate); implicit = model-inherent ownership (silent);
    // forced = must own by circumstance (informational); internal = compiler-generated source
    // (developer worklist, excluded from the user-facing report).
    eprintln!(
        "MAT-WORKLIST avoidable_copies={avoidable_copies} implicit_copies={implicit_copies} forced_copies={forced_copies} internal_copies={internal_copies}"
    );
}

/// @PLN107 S4a — the ENFORCED dead-store lint (`LOFT_DEAD_STORES`). Warns when a non-escaping
/// local is mutated via an `OpSet*` (`d[i]=x`, `d.f=x`) yet its value is never read AND it OWNS
/// its store — the copy-mutate footgun (`d = self.data; d[i]=x` COPIES, so the write is lost).
///
/// Runs POST-`scopes::check` (called from `main` after the program loads) so the copy-idiom /
/// value-struct-copy rewrites are in place and [`ownership_of`] is reliable: a `Borrowed`/`Join`
/// var aliases a source it borrows (a `&`-reference, a reference-struct field alias, a
/// vector-element view), so its write PROPAGATES and is NOT a dead store — only `Owned` copies
/// warn. The read/write split is [`dead_store_accesses`]; exclusions mirror `test_used`
/// (`_`/`#` temporaries, arguments, closure-captured, global shadows). The `reads==0 &&
/// write_targets>0` signal implies `uses>0`, so this lint and `test_used` (`uses==0`) are
/// disjoint. Populates `diags`; the caller renders them. Sibling of [`warn_copies`].
/// loft#985 — the post-scope-check lint family, in ONE place so every path that loads a
/// program runs the same set.
///
/// These five share a precondition — they read the ownership verdicts and the materialised
/// copies that only exist once `scopes::check` has run — so they cannot live with the
/// parse-time diagnostics, and they had come to live in `main.rs`'s program path alone.
/// `loft test` / `--tests`, which is the path a LIBRARY's CI takes, ran none of them: a
/// library could ship a `#superseded` steer pointing at nothing (a hard ERROR on the
/// program path) and writes that land in a copy, with a green suite. That is exactly the
/// hole @PLN107's lint was written for — its motivating case is a published `graphics`
/// canvas whose every drawing primitive was a no-op through the copy-mutate shape.
///
/// Call it ONCE per loaded program, after `scopes::check`. Not once per test: each test
/// compiles its own bytecode from the same `Data`, so a per-test call would report every
/// finding N times.
///
/// The error gate is part of the fact, not the caller's business (loft#883): every lint
/// below reads RESOLVED types, and an aborting error means resolution did not finish — an
/// unresolved type carries empty deps, `ownership_of` reads empty deps as OWNED, and a
/// borrowing `for` variable in an unrelated library then reads as a lost write. The gate is
/// the whole set rather than the lint that was reported, because they share the
/// precondition.
pub fn post_scope_lints(
    data: &Data,
    diags: &mut crate::diagnostics::Diagnostics,
    fallback_file: &str,
) {
    if diags.level() >= crate::diagnostics::Level::Error {
        return;
    }
    // `data` is borrowed shared for every lint: the callee facts each one asks are computed once
    // for the program (loft#2620) — the copy lint's survival walk asked them per function.
    let _param_writes = crate::parser::param_writes_summary_lazy(data);
    let _written_params = written_params_summary_lazy(data);
    let _own_memo = ownership_memo_scope(data);
    // @PLN90 W5 — the enforced copy lint (gated `LOFT_WARN_COPIES`).
    crate::timeout::checkpoint_phase("lints/copies");
    warn_copies(data, diags, fallback_file);
    // @PLN107 S4a — the dead-store / lost-write lint (gated `LOFT_DEAD_STORES`).
    crate::timeout::checkpoint_phase("lints/dead-stores");
    warn_dead_stores(data, diags, fallback_file);
    // @PLN139 stage G — the double-move lint.
    crate::timeout::checkpoint_phase("lints/double-move");
    warn_double_move(data, diags, fallback_file);
    // loft#894 — the lost-temporary-write lint.
    crate::timeout::checkpoint_phase("lints/lost-temp-writes");
    warn_lost_temp_writes(data, diags, fallback_file);
    // @PLN102 arc C step 4 — the `#superseded` fold lint, including its hard ERROR for a
    // steer whose successor does not resolve.
    crate::timeout::checkpoint_phase("lints/superseded-fold");
    superseded_fold_diagnostics(data, diags, fallback_file);
    crate::timeout::checkpoint_phase("lints/linked-group");
    warn_linked_group_append(data, diags, fallback_file);
    // @PLN163 P0/P3 — the census of copies of a record with a release (gated
    // `LOFT_DROP_COPY_CENSUS`), and the errors the same verdicts raise (on by default;
    // `LOFT_NO_LEASE_REFUSE=1` switches them off).
    crate::timeout::checkpoint_phase("lints/drop-copy-census");
    drop_copy_census(data, diags, fallback_file);
}

/// `@FR-G-Hold` — a program with no hook gives the copy census nothing to judge, but a
/// generator moved into a field, an element or a tuple member is still spent (`@FR-H-Spent`),
/// and the walk recorded its reads (`spent::record_all`).
fn raise_generator_spent_reads(
    data: &Data,
    diags: &mut crate::diagnostics::Diagnostics,
    fallback_file: &str,
) {
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        if matches!(def.def_type, DefType::Function) {
            raise_spent_reads(data, def, diags, fallback_file);
        }
    }
}

/// Lists every place the program deep-copies a record that has a release to run — the copies the
/// copy-lease rules decide about (@PLN163): a type without `OpCopy` refuses them, a type with one
/// runs it on the new structure.
///
/// Two spellings are a copy here:
///
/// - an `OpCopyRecord` whose type has a cascade or a hook of its own, the test
///   [`copied_record_releases`] makes;
/// - a whole-value bind `v = src` between two variables whose type owns a droppable, which the
///   generators turn into a copy when they emit it (`copy_manifest` records that side).
///
/// A call result bound to a variable is not listed: it duplicates nothing that a live structure
/// still holds.  The walk runs after the scope pass, so the copies that pass placed (a branch arm's
/// lift, a return buffer) are listed beside the ones the author wrote.
///
/// A whole-tuple bind `u = t`, which the parser lowers into one member copy per member, is one
/// `bind` site from `t`.  A `return` of a parameter, or of a place reached through one, copies
/// nothing in the callee and is a `return` site of its own.
///
/// One line per site on stderr — function, line, destination kind, copied type, the source's root
/// variable (`-` when the source names none), the destination, the `(H-Move)` verdict
/// (`src/lease.rs`), and `frees-source` when the op frees its source — then the count, which is
/// printed even when it is zero.
#[expect(
    clippy::too_many_lines,
    reason = "one pass over the IR printing a line per copy site; its columns are read in place"
)]
pub fn drop_copy_census(
    data: &Data,
    diags: &mut crate::diagnostics::Diagnostics,
    fallback_file: &str,
) {
    let census = crate::keys::drop_copy_census_enabled();
    let refuse = crate::keys::lease_refuse_enabled();
    if !census && !refuse {
        return;
    }
    if census {
        crate::copy_manifest::clear_lease(data);
    }
    let mut sites = 0;
    if data.any_release() {
        let copy_d = data.def_nr("OpCopyRecord");
        for d_nr in 0..data.definitions() {
            let def = data.def(d_nr);
            let def_body = data.body(d_nr);
            if !matches!(def.def_type, DefType::Function) {
                continue;
            }
            crate::data::checkpoint_def("lints/drop-copy-census", data, d_nr);
            let mut cx = Census {
                data,
                d_nr,
                func: &def_body.variables,
                frame: crate::lease::Frame::new(data, def, def_body),
                fname: &def.name,
                copy_d,
                op_append: data.def_nr("OpAppendVector"),
                returned: (!def.returned_ref
                    && data.type_owns_droppable_anywhere(def.returned.base()))
                .then(|| data.display_type_name(&def.returned)),
                whole_tuple: None,
                rhs_of: None,
                placement: crate::lease::Placement::Structure,
                blocks: Vec::new(),
                line: 0,
                pos: None,
                refusals: Vec::new(),
                sites: 0,
                pending_site: None,
                pending_fresh: false,
                pending_tail: None,
                lease_sites: Vec::new(),
                quiet: false,
            };
            cx.scan(&def_body.code);
            // `x = x` leaves no IR (the parser erases it), but it places an existing droppable
            // where it was without a copy — a line the rules judge like any other bind.
            let func = cx.func;
            for (var, line) in crate::copy_manifest::self_binds(data, d_nr) {
                if !data.type_owns_droppable_anywhere(func.tp(var).base()) {
                    continue;
                }
                cx.line = line;
                cx.pos = None;
                let lease = cx
                    .frame
                    .written_var_verdict(var, crate::lease::Placement::Structure);
                let tp = data.display_type_name(func.tp(var));
                cx.emit(
                    "bind",
                    &tp,
                    &[var],
                    func.name(var),
                    (Some(&lease), "-"),
                    false,
                );
            }
            // A whole-value bind the borrow elision deleted is a copy the line WROTE: the
            // elision is `@FR-H-Elide`'s to make after the verdict, never a reason to skip it.
            for (var, src) in crate::copy_manifest::elided_copies(data, d_nr) {
                if !data.type_owns_droppable_anywhere(func.tp(var).base()) {
                    continue;
                }
                // A type whose copies lease may have one elided together with the drop of the
                // structure it would have made — `@FR-H-Elide`, which is what the elision did.
                let reach = crate::lease::copy_reach(data, func.tp(var));
                if reach.leases && !reach.refused {
                    continue;
                }
                cx.line = func.var_source(var).0;
                cx.pos = None;
                let lease = cx
                    .frame
                    .written_var_verdict(src, crate::lease::Placement::Structure);
                let tp = data.display_type_name(func.tp(var));
                cx.emit(
                    "bind",
                    &tp,
                    &[src],
                    func.name(var),
                    (Some(&lease), "-"),
                    false,
                );
            }
            sites += cx.sites;
            if refuse {
                raise_copy_refusals(&mut cx, def, diags, fallback_file);
                raise_spent_reads(data, def, diags, fallback_file);
            }
        }
    } else if refuse && data.any_generator_member() {
        raise_generator_spent_reads(data, diags, fallback_file);
    }
    if census {
        eprintln!(
            "drop-copy census: {sites} site{}",
            if sites == 1 { "" } else { "s" }
        );
    }
}

/// @PLN163 P3 — the census's refusals, raised as the compile-time error `(H-Copy-Refuse)` states.
///
/// The verdicts are the ones P2r proved complete as a report; this only decides where each is
/// reported and in what words.  One error per copy, de-duplicated by position and by the value it
/// names: several sites can share a line (the corpus's 355 refusals fall on 227 lines), and the
/// same sentence twice on one line is noise, while two DIFFERENT copies there are two findings.
///
/// @C121 — a copy of a droppable takes its own lease or is refused.
fn raise_copy_refusals(
    cx: &mut Census<'_>,
    def: &crate::data::Definition,
    diags: &mut crate::diagnostics::Diagnostics,
    fallback_file: &str,
) {
    // The file comes from the DEFINITION, never the entry file: pairing a dependency's line
    // number with the consumer's path is a real line in the wrong file.
    let def_file = if def.position.file.is_empty() {
        fallback_file
    } else {
        def.position.file.as_str()
    };
    let mut seen = HashSet::default();
    for (pos, line, refusal, tp) in std::mem::take(&mut cx.refusals) {
        // `Later` is the superseded liveness reading.  P2r settled that liveness decides an
        // ELISION and never validity, so it must not fail a build — and `written_verdict` cannot
        // produce one, which this keeps true rather than assumes.
        if matches!(refusal, crate::lease::Refusal::Later { .. }) {
            continue;
        }
        let (file, line, col) = match &pos {
            Some(p) if !p.file.is_empty() => (p.file.as_str(), p.line, p.pos),
            Some(p) => (def_file, p.line, p.pos),
            None => (def_file, line, 0),
        };
        let who = cx.frame.author_name(&refusal).map(str::to_string);
        if !seen.insert((line, col, refusal.var(), who.clone())) {
            continue;
        }
        diags.add_at_coded(
            crate::diagnostics::Level::Error,
            Some("copy-of-droppable"),
            &refusal.message(who.as_deref(), &tp),
            file,
            line,
            col,
        );
        // Both ways out are Conditional: the rule proves this line writes a copy, not which of
        // the two shapes the author meant.  Neither spells an `edit` — the rewrite is a
        // restructure of the construction site, not a replacement at this span, which is the
        // reason `avoidable-copy` already carries in `EDIT_BLOCKED`.
        diags.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "build the value where it belongs".to_string(),
            condition: Some("the new structure is meant to hold a value of its own".to_string()),
            edit: None,
            concept: "move",
            concept_ref: "@F106",
        });
        diags.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "use the value where it is, or pass it as an argument".to_string(),
            condition: Some(
                "the value is only being READ here — an argument binds without copying".to_string(),
            ),
            edit: None,
            concept: "move",
            concept_ref: "@F106",
        });
    }
}

/// `(H-Spent)` — a read of a name whose value an earlier statement MOVED, raised beside the copy
/// refusals from the reads `crate::spent` found in the parser's body.  The error names the line
/// the value moved on and the cure the rule gives: read it through the structure it moved into,
/// or give the name a new value first.
fn raise_spent_reads(
    data: &Data,
    def: &crate::data::Definition,
    diags: &mut crate::diagnostics::Diagnostics,
    fallback_file: &str,
) {
    let def_file = if def.position.file.is_empty() {
        fallback_file
    } else {
        def.position.file.as_str()
    };
    for read in crate::spent::take(def) {
        if read.tp != u32::MAX && data.drop_cascade_nr(read.tp) == u32::MAX {
            continue;
        }
        let (file, line, col) = match &read.pos {
            Some(p) if !p.file.is_empty() => (p.file.as_str(), p.line, p.pos),
            Some(p) => (def_file, p.line, p.pos),
            None => (def_file, read.line, 0),
        };
        diags.add_at_coded(
            crate::diagnostics::Level::Error,
            Some("read-after-move"),
            &format!(
                "`{}` is read after its value moved at line {} — the structure it moved into \
                 releases it now",
                read.name, read.moved_line
            ),
            file,
            line,
            col,
        );
        diags.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "read it through the structure it moved into".to_string(),
            condition: Some("the value is still needed after it moved".to_string()),
            edit: None,
            concept: "move",
            concept_ref: "@F106",
        });
        diags.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("give `{}` a new value before this read", read.name),
            condition: Some("this line means a new value of its own".to_string()),
            edit: None,
            concept: "move",
            concept_ref: "@F106",
        });
    }
}

/// The tuple local a `synthetic_tuple_return` block copies member by member, when it copies
/// straight from the local rather than through a hold: the one root every member copy
/// (`OpCopyRecord(TupleGet(t, i), …)`) reads.  `None` when the copies read no member or more
/// than one tuple.
fn tuple_returned_by_members(ops: &[Value], copy_d: u32) -> Option<u16> {
    let mut roots: Vec<u16> = Vec::new();
    for op in ops {
        op.walk(&mut |n| {
            let t = match n.unspan() {
                // A member copied straight, or written through the stash a nullable member takes.
                Value::Call(d, args) if *d == copy_d => match args.first().map(Value::unspan) {
                    Some(Value::TupleGet(t, _)) => *t,
                    _ => return,
                },
                Value::Set(_, rhs) => match rhs.unspan() {
                    Value::TupleGet(t, _) => *t,
                    _ => return,
                },
                _ => return,
            };
            if !roots.contains(&t) {
                roots.push(t);
            }
        });
    }
    match roots.as_slice() {
        [t] => Some(*t),
        _ => None,
    }
}

/// The walk behind [`drop_copy_census`] for one function.
struct Census<'a> {
    data: &'a Data,
    d_nr: u32,
    func: &'a Function,
    /// The copy-lease verdicts for this function (`src/lease.rs`).
    frame: crate::lease::Frame<'a>,
    fname: &'a str,
    copy_d: u32,
    /// `OpAppendVector` — the op a copy of a whole COLLECTION is written with, where a record's
    /// copy is an `OpCopyRecord`.
    op_append: u32,
    /// The function's result type name, when that type owns a droppable.
    returned: Option<String>,
    /// The tuple a whole-tuple bind being scanned copies: its member copies are that bind's.
    whole_tuple: Option<u16>,
    /// The right-hand side of the assignment being scanned, and the variable it assigns — so a
    /// whole-tuple copy that IS that right-hand side is recorded against its destination.
    rhs_of: Option<(*const Value, u16)>,
    /// Where a value copied here goes: out of the function, out of a block, into a read through a
    /// temporary, or — by default — into a new structure.
    placement: crate::lease::Placement,
    /// The blocks enclosing the node being scanned, innermost last.
    blocks: Vec<*const Value>,
    /// The nearest line seen before the node being visited.
    line: u32,
    /// The nearest full position seen before the node being visited, when one carries a column.
    /// A bare `Value::Line` marker has no column, so it clears this and the refusal falls back to
    /// the line alone — a caret at column 0 rather than one pointing at the wrong token.
    pos: Option<crate::lexer::Position>,
    /// The refusals this function's sites produced, for @PLN163 P3's error: where each was
    /// written, the nearest line, the verdict, and the type copied.
    refusals: Vec<(
        Option<crate::lexer::Position>,
        u32,
        crate::lease::Refusal,
        String,
    )>,
    sites: usize,
    /// The site `emit` is about to judge, where a leasing copy can be rewritten: the copy's node,
    /// the new structure it makes, and that structure's type definition.  Set by the arms whose
    /// copy is one statement the rewrite can follow; an arm that sets none keeps refusing.
    pending_site: Option<(Value, Value, u32)>,
    /// The record copy at hand copies a value that is not a variable — a constructor's block, a
    /// call — so a `Move` verdict there places a fresh value and owes no `OpCopy` (loft#2442).
    pending_fresh: bool,
    /// The site an APPEND is about to be judged at: the node, the collection appended to, the
    /// appended source, and the collection's element definition.  The lease runs over the
    /// appended tail only.
    pending_tail: Option<(Value, Value, Value, Type, u32)>,
    /// `(H-Copy-Lease)` — the copies of a type that declares `OpCopy`: the copy's node and the call
    /// to insert after it ([`crate::lease::copy_cascade_nr`], or a collection's tail walk).
    lease_sites: Vec<(Value, Value)>,
    /// Print no census line — the lease pass walks every function a second time.
    quiet: bool,
}

impl Census<'_> {
    /// Judge the copy of tuple `base` whole at `node`, once for all its members, and answer the
    /// tuple it is a view of.
    fn judge_whole_tuple(&mut self, node: &Value, base: u16) -> u16 {
        use crate::lease::{Lease, Refusal};
        let (root, through_member) = self.frame.resolve_view(base);
        if self.whole_tuple != Some(root)
            && crate::lease::copy_observed(self.data, self.func.tp(base).base())
        {
            let (lease, liveness) = if through_member {
                let refused = Lease::Refuse(Refusal::Container(root));
                let column = lease_column(self.func, refused.clone());
                (refused, column)
            } else {
                (
                    self.frame.written_var_verdict(root, self.placement),
                    lease_column(self.func, self.frame.liveness_var_verdict(node, root)),
                )
            };
            let tp = self.data.display_type_name(self.func.tp(base));
            self.emit("tuple", &tp, &[root], "-", (Some(&lease), &liveness), false);
        }
        if let Some((rhs, v)) = self.rhs_of
            && std::ptr::eq(rhs, node)
        {
            crate::copy_manifest::note_lease_site(self.data, self.d_nr, v);
        }
        root
    }

    /// Is `src` one member of the whole tuple being copied (`whole_tuple`) — read straight
    /// (`t.0`), or through the stash a nullable member is written through (`__ref_2 = t.1`)?
    /// That tuple's copy is ONE site, judged as the whole; its member copies are its parts, a
    /// record's by `OpCopyRecord` and a vector's by an append.
    fn member_of_whole_tuple(&self, src: &Value) -> bool {
        let Some(whole) = self.whole_tuple else {
            return false;
        };
        match src.unspan() {
            Value::TupleGet(b, _) => self.frame.resolve_view(*b).0 == whole,
            Value::Var(v) => {
                self.frame.resolve_view(*v) == (whole, true)
                    || self.frame.stashes_member_of(*v, whole)
            }
            _ => false,
        }
    }

    /// Record for the copy-manifest check (@PLN163 P2b) that the copy into `dest` has a lease
    /// verdict — and, when `dest` is one of the function's return buffers, that its result does.
    fn note_destination(&self, dest: &Value) {
        let root = match dest.unspan() {
            Value::Var(v) => Some(*v),
            other => place_root(other, self.data),
        };
        if let Some(v) = root {
            crate::copy_manifest::note_lease_site(self.data, self.d_nr, v);
            if self.frame.is_buffer(v) {
                crate::copy_manifest::note_lease_return(self.data, self.d_nr);
            }
        }
    }

    /// The place the record a copy wrote stands at: `dest`, or the record of its own that the field
    /// `dest` names (`OpSetChildRec`).
    fn copied_place(&self, op: u32, dest: &Value) -> Value {
        if op == self.copy_d {
            return dest.clone();
        }
        Value::Call(self.data.def_nr("OpRefFromChildRec"), vec![dest.clone()])
    }

    /// The type of the elements that `OpAppendVector(dst, …, tp)` adds: of the variable `dst`, or
    /// where `dst` is a place of a variable, of the type the op names.
    fn append_element(&self, dst: &Value, tp: Option<&Value>) -> Option<Type> {
        if let Value::Var(v) = dst.unspan() {
            return match self.func.tp(*v).base() {
                Type::Vector(elm, _) => Some((**elm).clone()),
                _ => None,
            };
        }
        place_root(dst, self.data)?;
        let d = copied_record_def(self.data, tp?)?;
        Some(self.data.def(d).returned.clone())
    }

    /// Is `src` a list its own block builds (`q += [x]` on a place)?  Its elements are new, and
    /// one of them that copies a value is judged at that copy.  The list's name may stand for the
    /// destination first, so the name's other bindings say nothing of what is appended.
    fn built_here(&self, src: &Value) -> bool {
        let Value::Block(bl) = src.unspan() else {
            return false;
        };
        let Some(Value::Var(v)) = bl.operators.last().map(Value::unspan) else {
            return false;
        };
        self.func.is_compiler_generated(*v)
            && bl
                .operators
                .iter()
                .rev()
                .find_map(|op| match op.unspan() {
                    Value::Set(to, from) if to == v => Some(from),
                    _ => None,
                })
                .and_then(|from| place_root(from, self.data))
                .is_some_and(|root| self.func.label(root).starts_with("__vdb_"))
    }

    /// The hook of each element the append `node` added to `dst`, or `None` where the type has
    /// no walk.
    fn tail_lease(
        &self,
        node: Value,
        dst: Value,
        src: Value,
        elm: &Type,
    ) -> Option<(Value, Value)> {
        let walk = crate::lease::copy_tail_nr(self.data, self.data.collection_def_nr(elm));
        let len = self.data.def_nr("OpLengthVector");
        (walk != u32::MAX && len != u32::MAX).then(|| {
            (
                node,
                Value::Call(walk, vec![dst, Value::Call(len, vec![src])]),
            )
        })
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn scan(&mut self, node: &Value) {
        use crate::lease::{Lease, Placement, Refusal};
        if let Some(p) = node.span_pos() {
            self.line = p.line;
            self.pos = Some(*p);
        } else if let Value::Line(n) = node {
            self.line = *n;
            self.pos = None;
        }
        let node = node.unspan();
        let mut whole = None;
        let outer_placement = self.placement;
        if let Value::Block(bl) = node {
            match bl.name {
                // A value leaving its block through a materialised copy: out of the function when
                // the block returns, and otherwise out of the enclosing block as its result.
                "materialized_view_return" | "materialized_view_return_armed" => {
                    self.placement = if bl
                        .operators
                        .iter()
                        .any(|o| o.any_node(&mut |n| matches!(n, Value::Return(_))))
                    {
                        Placement::Return
                    } else {
                        self.blocks
                            .last()
                            .map_or(Placement::Structure, |&b| Placement::BlockResult(b))
                    };
                }
                // A returned tuple, written member by member into the return buffer through a
                // hold of the tuple (`__ref_3 = t`): one whole-tuple copy of `t`.
                "synthetic_tuple_return" => {
                    self.placement = Placement::Return;
                    // The tuple is reached through a hold of it (`__ref_3 = t`) or, where the
                    // return names the local itself (`a = (1, mk(1)); a`, `return t`), straight
                    // from the member copies: every one reads a member of that one local.
                    let hold = bl
                        .operators
                        .iter()
                        .find_map(|o| match o.unspan() {
                            Value::Set(h, rhs)
                                if matches!(rhs.unspan(), Value::Var(_))
                                    && matches!(self.func.tp(*h).base(), Type::Tuple(_)) =>
                            {
                                Some(*h)
                            }
                            _ => None,
                        })
                        .or_else(|| tuple_returned_by_members(&bl.operators, self.copy_d))
                        // `@FR-H-Copy-Refuse` — a tuple with no release in it is copied freely.
                        .filter(|h| crate::lease::copy_observed(self.data, self.func.tp(*h)));
                    if let Some(hold) = hold {
                        let (root, through_member) = self.frame.resolve_view(hold);
                        let (lease, liveness) = if through_member {
                            let refused = Lease::Refuse(Refusal::Container(root));
                            let column = lease_column(self.func, refused.clone());
                            (refused, column)
                        } else {
                            (
                                self.frame.written_var_verdict(root, Placement::Return),
                                lease_column(
                                    self.func,
                                    self.frame.liveness_var_verdict(node, root),
                                ),
                            )
                        };
                        let tp = self.data.display_type_name(self.func.tp(hold));
                        self.emit("tuple", &tp, &[root], "-", (Some(&lease), &liveness), false);
                        crate::copy_manifest::note_lease_return(self.data, self.d_nr);
                        whole = Some(root);
                    }
                }
                _ => {}
            }
        }
        // A member read through a copy the compiler makes only to read it (`mk().h.id`): nothing
        // outlives the expression, so the copy is not one the author wrote.
        let read_through = matches!(node, Value::Call(op, args)
            if self.data.def(*op).name().starts_with("OpGet")
                && matches!(args.first().map(Value::unspan),
                    Some(Value::Block(b)) if b.name == "inline ref copy"));
        match node {
            Value::Call(d, args)
                if let Some([source, dest, tp_arg]) =
                    crate::scopes::record_copy(*d, args, self.data)
                    && copied_record_releases(self.data, tp_arg)
                    && !self.member_of_whole_tuple(source) =>
            {
                let (kind, into) = match dest.unspan() {
                    Value::Var(v) => {
                        let name = self.func.name(*v);
                        let label = self.func.label(*v);
                        // `__disp_N` is the scope pass's snapshot of a record a reassignment
                        // displaces (`Scopes::displaced_drop`): a copy made so the hook can run
                        // after the statement, not one the author's program asks for.
                        let kind = if label.starts_with("__disp_") {
                            "snapshot"
                        } else if label.starts_with("__ref") {
                            "buffer"
                        } else if label.starts_with("_elm_") {
                            "element"
                        } else {
                            "record"
                        };
                        (kind, name.to_string())
                    }
                    other => (
                        "place",
                        place_root(other, self.data)
                            .map_or_else(|| "-".to_string(), |r| self.func.name(r).to_string()),
                    ),
                };
                let frees = matches!(tp_arg.unspan(), Value::Int(tp) if tp & 0x8000 != 0);
                let tp = copied_record_name(self.data, tp_arg);
                let mut from = Vec::new();
                copy_source_roots(source, self.data, self.func, &mut from);
                // Only a value copied straight into a variable leaves with the block or function it
                // leaves; a copy into a place of a structure being built is a copy into that
                // structure.
                let placement = if self.placement == Placement::ReadThrough
                    || matches!(dest.unspan(), Value::Var(_))
                {
                    self.placement
                } else {
                    Placement::Structure
                };
                let (lease, liveness) = if kind == "snapshot" {
                    (None, "-".to_string())
                } else {
                    let copy_op = *d;
                    self.pending_site = copied_record_def(self.data, tp_arg)
                        .map(|d| (node.clone(), self.copied_place(copy_op, dest), d));
                    self.pending_fresh = !matches!(source.unspan(), Value::Var(_));
                    self.note_destination(dest);
                    (
                        Some(self.frame.written_verdict(source, placement)),
                        lease_column(self.func, self.frame.liveness_verdict(node, source)),
                    )
                };
                self.emit(kind, &tp, &from, &into, (lease.as_ref(), &liveness), frees);
            }
            // A whole COLLECTION placed in another one, which the parser writes as an APPEND and
            // never as a bind: `d = v` mints a backing and fills it (`d = OpGetField(__vdb_N, 0)`
            // then `OpAppendVector(d, v)`, `vectors.rs` *"deep-COPY a's elements into v's own
            // store"*), a concat `v += w` fills the vector it already has, and `v += v` appends
            // `v`'s own elements back into it.  Each places an EXISTING value in a second
            // structure, which is what `(H-Copy-Refuse)` judges.
            //
            // The SOURCE decides, not the op: one parts loop emits this node both for a copy
            // (`v = a + b`) and for a fresh literal (`v += [mk()]`), and `written_verdict` answers
            // `move` for the literal because `leaves` reads it as `Leaf::Fresh`.  A FIELD that
            // receives the elements (`OpAppendVector(OpGetField(rec, fld), src)`) is judged as a
            // variable is (loft#3507): the record holds the new structure, wherever it goes.
            Value::Call(d, args)
                if *d == self.op_append
                    && args.len() >= 2
                    && !self.member_of_whole_tuple(&args[1])
                    && (matches!(args[0].unspan(), Value::Var(_)) || !self.built_here(&args[1]))
                    // `__vsnap_N` sets aside what a `&vector` write displaces (loft#3004).
                    && !matches!(args[0].unspan(), Value::Var(v)
                        if self.func.label(*v).starts_with("__vsnap_"))
                    && self
                        .append_element(&args[0], args.get(2))
                        .is_some_and(|elm| crate::lease::copy_observed(self.data, &elm)) =>
            {
                let elm = self
                    .append_element(&args[0], args.get(2))
                    .expect("matched above");
                let mut from = Vec::new();
                copy_source_roots(&args[1], self.data, self.func, &mut from);
                let (tp, into, placement, itself) = if let Value::Var(dest) = args[0].unspan() {
                    (
                        self.data.display_type_name(self.func.tp(*dest)),
                        self.func.name(*dest).to_string(),
                        self.placement,
                        from.contains(dest),
                    )
                } else {
                    (
                        format!("vector<{}>", self.data.display_type_name(&elm)),
                        place_root(&args[0], self.data)
                            .map_or_else(|| "-".to_string(), |r| self.func.name(r).to_string()),
                        Placement::Structure,
                        args[0].unspan() == args[1].unspan(),
                    )
                };
                let lease = self.frame.written_verdict(&args[1], placement);
                let liveness = lease_column(self.func, self.frame.liveness_verdict(node, &args[1]));
                // A self-append (`v += v`) re-reads the grown collection, so its tail length is not
                // the source's: it is not given a lease site, and stays refused.
                if !itself && let Some(ed) = elm.heap_def_nr() {
                    self.pending_tail = Some((
                        node.clone(),
                        args[0].clone(),
                        args[1].clone(),
                        elm.clone(),
                        ed,
                    ));
                }
                self.note_destination(&args[0]);
                self.emit(
                    "append",
                    &tp,
                    &from,
                    &into,
                    (Some(&lease), &liveness),
                    false,
                );
            }
            // A bind whose type depends on its own source is a VIEW of it — a destructure's
            // `__ref_2 = u`, a nested copy's `_tuphold_1 = inner` — and copies nothing.  So is a
            // hold of the whole tuple a returned tuple is written from.
            Value::Set(v, rhs)
                if matches!(rhs.unspan(), Value::Var(src)
                    if src != v
                        && !self.func.tp(*v).depend().contains(src)
                        // @FR-O-Proxy asks copy — a loop step's view is copied only into a
                        // destination with no deps (an owner).
                        && (!self.func.is_loop_step_view(*src)
                            || self.func.tp(*v).depend().is_empty())
                        && self.whole_tuple != Some(*src))
                    && crate::lease::copy_observed(self.data, self.func.tp(*v).base()) =>
            {
                let Value::Var(src) = rhs.unspan() else {
                    unreachable!("matched above")
                };
                // @FR-O-Proxy asks oracle — only the census's label for the site; drives no emission
                let kind = if self.func.tp(*v).depend().is_empty() {
                    "bind"
                } else {
                    "bind-view"
                };
                let tp = self.data.display_type_name(self.func.tp(*v));
                let into = self.func.name(*v).to_string();
                let lease = self.frame.written_var_verdict(*src, self.placement);
                let liveness = lease_column(self.func, self.frame.liveness_var_verdict(node, *src));
                self.pending_site = self
                    .func
                    .tp(*v)
                    .base()
                    .heap_def_nr()
                    .map(|d| (node.clone(), Value::Var(*v), d));
                crate::copy_manifest::note_lease_site(self.data, self.d_nr, *v);
                self.emit(kind, &tp, &[*src], &into, (Some(&lease), &liveness), false);
            }
            // A join whose arm is a variable as it is (`a = a ?? mk(122)`) places that variable
            // without a copy; the rules judge the line all the same.  An arm that is a view — the
            // destination's type depends on it, or on what the arm views (`x = s.h ?? mk()` binds
            // the member's view temp) — places nothing.  The join a `return` lowers into a
            // `__ret_N` temp places its arms out of the function.
            Value::Set(v, rhs)
                if matches!(rhs.unspan(), Value::If(..))
                    && crate::lease::copy_observed(self.data, self.func.tp(*v).base()) =>
            {
                let mut arms = Vec::new();
                join_var_arms(rhs, &mut arms);
                let into = self.func.name(*v).to_string();
                let tp = self.data.display_type_name(self.func.tp(*v));
                let dest_deps = self.func.tp(*v).depend();
                let placement = if self.func.label(*v).starts_with("__ret_") {
                    Placement::Return
                } else {
                    self.placement
                };
                for src in arms {
                    if dest_deps.contains(&src)
                        || self
                            .func
                            .tp(src)
                            .depend()
                            .iter()
                            .any(|d| dest_deps.contains(d))
                        || !crate::lease::copy_observed(self.data, self.func.tp(src).base())
                    {
                        continue;
                    }
                    let lease = self.frame.written_var_verdict(src, placement);
                    self.emit("bind", &tp, &[src], &into, (Some(&lease), "-"), false);
                }
            }
            // A tuple literal that reads every member of one tuple, in order, copies that tuple
            // whole — `u = t`, or a nested member copied through a hold.  Listed once, and the
            // member copies inside it are not listed again.
            Value::Tuple(items) => {
                if let Some(base) = crate::lease::whole_tuple_source(self.func, node) {
                    whole = Some(self.judge_whole_tuple(node, base));
                } else if let Some((rhs, v)) = self.rhs_of
                    && std::ptr::eq(rhs, node)
                    // The snapshot a tuple rebuilt from its own members reads is no line of the
                    // author's: a member it leaves in place is read there, not copied.
                    && !self.func.label(v).starts_with("_tsnap_")
                {
                    // An item that places an existing droppable in a tuple literal is written as a
                    // copy whether the compiler copies it or views it (`(p, 1)`, `(s.h, 1)`): the
                    // rule judges the line.  A member copy the parser built is judged at its own
                    // `OpCopyRecord`.
                    let func = self.func;
                    if let Type::Tuple(elms) = func.tp(v).base() {
                        for (item, elm) in items.iter().zip(elms) {
                            if !crate::lease::copy_observed(self.data, elm)
                                || matches!(item.unspan(),
                                    Value::Block(b) if matches!(b.name, "tuple_member_copy" | "tuple_member_move"))
                            {
                                continue;
                            }
                            let lease = self.frame.written_verdict(item, self.placement);
                            let mut from = Vec::new();
                            copy_source_roots(item, self.data, func, &mut from);
                            let tp = self.data.display_type_name(elm);
                            self.emit("item", &tp, &from, func.name(v), (Some(&lease), "-"), false);
                        }
                    }
                }
            }
            // A tuple collected whole into an element (`[for t in g() { t }]`) is written there
            // member by member, and moves as `u = t` does.
            Value::Block(b)
                if b.name == "tuple_member_move" && matches!(b.result.base(), Type::Void) =>
            {
                if let Some(base) = crate::lease::moved_tuple(node) {
                    whole = Some(self.judge_whole_tuple(node, base));
                }
            }
            // Every `return` of a droppable is judged here: refused when it hands out a value the
            // caller holds, and otherwise a move of what the function made — which is what a
            // caller's copy of the result copies.
            Value::Return(value) => {
                if let Some(returned) = self.returned.clone() {
                    crate::copy_manifest::note_lease_return(self.data, self.d_nr);
                    if let Some(refusal) = self.frame.return_refusal(value) {
                        let var = refusal.var();
                        let lease = Lease::Refuse(refusal);
                        let column = lease_column(self.func, lease.clone());
                        self.emit(
                            "return",
                            &returned,
                            &[var],
                            "-",
                            (Some(&lease), &column),
                            false,
                        );
                    }
                }
            }
            _ => {}
        }
        let outer = self.whole_tuple;
        let outer_rhs = self.rhs_of;
        if whole.is_some() {
            self.whole_tuple = whole;
        }
        if let Value::Set(v, rhs) = node {
            self.rhs_of = Some((std::ptr::from_ref(rhs.unspan()), *v));
        }
        if read_through {
            self.placement = Placement::ReadThrough;
        }
        let is_block = matches!(node, Value::Block(_));
        if is_block {
            self.blocks.push(std::ptr::from_ref(node));
        }
        // A member of a call result handed to a FUNCTION as an argument is lowered as a copy
        // into a temporary the call reads (`take(mk().h)`, an `inline ref copy` block): passing
        // binds without copying (calls.md F-ParamHeap), so nothing the author wrote places the
        // value in a new structure.  Only that argument reads through; another argument that
        // builds a structure (`take(S { h: p })`) is judged as written.
        let user_call = matches!(node, Value::Call(op, _)
            if !self.data.def(*op).name().starts_with("Op"));
        node.for_each_child(&mut |c| {
            if user_call && matches!(c.unspan(), Value::Block(b) if b.name == "inline ref copy") {
                let saved = self.placement;
                self.placement = Placement::ReadThrough;
                self.scan(c);
                self.placement = saved;
            } else {
                self.scan(c);
            }
        });
        if is_block {
            self.blocks.pop();
        }
        self.whole_tuple = outer;
        self.rhs_of = outer_rhs;
        self.placement = outer_placement;
    }

    /// `from` lists the root of every value the copy may take — one per arm of a join — joined
    /// with commas, or `-` when no arm names a variable.  `verdicts` is the rule read off the line
    /// and the liveness answer, as `lease=` and `liveness=`.
    fn emit(
        &mut self,
        kind: &str,
        tp: &str,
        from: &[u16],
        into: &str,
        verdicts: (Option<&crate::lease::Lease>, &str),
        frees: bool,
    ) {
        let (lease, liveness) = verdicts;
        self.sites += 1;
        // @PLN163 P3 — every site funnels through here, so this is where the rules' refusal is
        // taken: one chokepoint rather than eight arms that can drift apart.  A `snapshot` is the
        // scope pass's own copy and carries no verdict (`None`), so it can never be refused —
        // which the corpus agrees with, 0 refusals across 666 snapshot rows.
        let site = self.pending_site.take();
        let tail = self.pending_tail.take();
        let fresh = std::mem::take(&mut self.pending_fresh);
        // `@FR-H-Copy-Lease` with `@FR-B-Copy`: `(H-Move)` moves only a value that holds a lease
        // (`@FR-H-Lease`: its type owns a droppable).  A type with `OpCopy` and no droppable holds
        // none, so the positions that would move such a value — a bind of an owned local, its
        // append, a literal's field — COPY it, and the copy runs the hook on the new structure
        // (loft#2442).  Never refused: nothing is released twice.  A FRESH value — a record
        // copied from a constructor or a call, not from a variable, or from the `__lift_N` the
        // scope pass hoists an inline call into — is placed, not copied, and owes no hook.
        let fresh = fresh
            || from.is_empty()
            || from
                .iter()
                .all(|&v| self.func.label(v).starts_with("__lift_"));
        if matches!(lease, Some(crate::lease::Lease::Move)) && !fresh {
            let unleased =
                |d: u32| crate::lease::leases_whole(self.data, d) && !self.data.owns_droppable(d);
            if let Some((node, dst, src, elm, ed)) = tail.clone()
                && unleased(ed)
            {
                self.lease_sites
                    .extend(self.tail_lease(node, dst, src, &elm));
            } else if let Some((node, dst, d)) = site.clone()
                && unleased(d)
            {
                let cascade = crate::lease::copy_cascade_nr(self.data, d);
                if cascade != u32::MAX {
                    self.lease_sites
                        .push((node, Value::Call(cascade, vec![dst])));
                }
            }
        }
        if let Some(crate::lease::Lease::Refuse(r)) = lease {
            // `(H-Copy-Lease)`: a copy of a type whose every droppable declares `OpCopy` is not
            // refused — the new structure takes its own lease.  Only at a site the rewrite can
            // reach; anywhere else the copy stays refused rather than silently unleased.
            let tail_call = tail.and_then(|(node, dst, src, elm, ed)| {
                crate::lease::leases_whole(self.data, ed)
                    .then(|| self.tail_lease(node, dst, src, &elm))
                    .flatten()
            });
            match site {
                _ if tail_call.is_some() => {
                    self.lease_sites.extend(tail_call);
                }
                Some((node, dst, d)) if crate::lease::leases_whole(self.data, d) => {
                    let cascade = crate::lease::copy_cascade_nr(self.data, d);
                    if cascade != u32::MAX {
                        self.lease_sites
                            .push((node, Value::Call(cascade, vec![dst])));
                    }
                }
                _ if crate::keys::lease_refuse_enabled() => {
                    self.refusals
                        .push((self.pos, self.line, r.clone(), tp.to_string()));
                }
                _ => {}
            }
        }
        if self.quiet || !crate::keys::drop_copy_census_enabled() {
            return;
        }
        let lease = lease.map_or_else(|| "-".to_string(), |l| lease_column(self.func, l.clone()));
        let from = if from.is_empty() {
            "-".to_string()
        } else {
            from.iter()
                .map(|&v| self.func.name(v))
                .collect::<Vec<_>>()
                .join(",")
        };
        eprintln!(
            "drop-copy fn={} line={} kind={kind} type={tp} from={from} into={into} lease={lease} liveness={liveness}{}",
            self.fname,
            self.line,
            if frees { " frees-source" } else { "" }
        );
    }
}

/// The census's `lease=` spelling of an `(H-Move)` verdict.
/// The arms of the join `value` that are a bare variable, through nested joins and block tails.  An
/// arm of any other shape — a call, a copy block, a projection — is not collected: the census judges
/// it at the copy it makes, or it makes a fresh value.
pub(crate) fn join_var_arms(value: &Value, out: &mut Vec<u16>) {
    match value.unspan() {
        Value::Var(v) => out.push(*v),
        Value::If(_, then, els) => {
            join_var_arms(then, out);
            join_var_arms(els, out);
        }
        Value::Block(bl) => {
            if let Some(tail) = bl.operators.last() {
                join_var_arms(tail, out);
            }
        }
        _ => {}
    }
}

fn lease_column(func: &Function, verdict: crate::lease::Lease) -> String {
    match verdict {
        crate::lease::Lease::Move => "move".to_string(),
        crate::lease::Lease::Refuse(r) => format!("refuse:{}", r.describe(func)),
        crate::lease::Lease::Unreached => "unreached".to_string(),
    }
}

/// The root variables of every value a copy source may produce: a variable or a projection's
/// root, the tail of a block, and each arm of a join (`a ?? mk()` reaches a copy as an `if` whose
/// arms are `a` and a block ending in the call's buffer).  A source that names no variable adds
/// nothing.
fn copy_source_roots(src: &Value, data: &Data, func: &Function, out: &mut Vec<u16>) {
    match src.unspan() {
        Value::If(_, then, els) => {
            copy_source_roots(then, data, func, out);
            copy_source_roots(els, data, func, out);
        }
        Value::Block(bl) => {
            if let Some(tail) = bl.operators.last() {
                copy_source_roots(tail, data, func, out);
            }
        }
        Value::Insert(ops) => {
            if let Some(tail) = ops.last() {
                copy_source_roots(tail, data, func, out);
            }
        }
        other => {
            if let Some(root) = place_root(other, data) {
                push_copy_root(root, func, out, &mut Vec::new());
            }
        }
    }
}

/// Adds `v` to the roots, or — for a compiler-generated view temp — the variables it depends on.
/// `s.h ?? d` holds the projection in a temp typed `ref(H)["s"]` before the join reads it, and the
/// structure the copy duplicates is `s`'s member, not the temp.
fn push_copy_root(v: u16, func: &Function, out: &mut Vec<u16>, seen: &mut Vec<u16>) {
    if seen.contains(&v) {
        return;
    }
    seen.push(v);
    let deps = func.tp(v).depend();
    if func.is_compiler_generated(v) && !deps.is_empty() {
        for d in deps {
            push_copy_root(d, func, out, seen);
        }
    } else if !out.contains(&v) {
        out.push(v);
    }
}

/// The name of the record type an `OpCopyRecord`'s type argument names, or `?` when it names none.
/// The definition an `OpCopyRecord`'s type operand names — [`copied_record_name`]'s lookup.
fn copied_record_def(data: &Data, tp: &Value) -> Option<u32> {
    let Value::Int(tp) = tp.unspan() else {
        return None;
    };
    let known = u16::try_from(*tp & i32::from(crate::keys::COPY_TP_MASK)).ok()?;
    (0..data.definitions()).find(|&d| data.def(d).known_type == known)
}

fn copied_record_name(data: &Data, tp: &Value) -> String {
    let Value::Int(tp) = tp.unspan() else {
        return "?".to_string();
    };
    let Ok(known) = u16::try_from(*tp & i32::from(crate::keys::COPY_TP_MASK)) else {
        return "?".to_string();
    };
    (0..data.definitions())
        .find(|&d| data.def(d).known_type == known)
        .map_or_else(|| "?".to_string(), |d| data.def(d).name.clone())
}

/// Is every whole-value bind of `v` in `body` a bare `null` (the literal, or the sentinel the
/// parser spells a heap `null` as) — a local that never held a copy (loft#2026)?
fn bound_only_to_null(body: &Value, v: u16, data: &Data) -> bool {
    let sentinel = data.def_nr("OpNullRefSentinel");
    let mut binds = 0u32;
    let mut all_null = true;
    body.any_node(&mut |n| {
        if let Value::Set(w, rhs) = n
            && *w == v
        {
            binds += 1;
            all_null &= match rhs.unspan() {
                Value::Null => true,
                Value::Call(d, args) => *d == sentinel && args.is_empty(),
                _ => false,
            };
        }
        false
    });
    binds > 0 && all_null
}

/// Advise when two members of one linked collection GROUP are appended to in the same block
/// (loft#1227).
///
/// The literal spelling is advised in the parser (`Parser::advise_linked_group_fill`); this is
/// the SAME advice for the same modelling mistake reached by a different spelling, so it reuses
/// that diagnostic code — one mistake, two spellings, and a code is a frozen public surface.
///
/// Two collections over one element type are two routes to a SINGLE record set. The
/// bare-variable form at a keyed field once was silently DROPPED, so the most natural
/// spelling was inert; now it appends, and the idiom went from a silent no-op to a silent
/// doubling.
///
/// **Scoped per BLOCK, and deliberately an UNDER-approximation.** One rule answers the three
/// questions loft#1227 records as open design work — and they are the three
/// `LOFT_NO_DOUBLE_MOVE` already answers, so this follows that precedent rather than deciding
/// again: filling member A in one arm and B in the other is not a double fill (separate arms
/// are separate blocks); a loop body counts once however often it runs (it is one block); and
/// two fills separated by a branch are not paired. Under-approximating costs a missed report
/// and nothing else — this is `advice`, which never gates a build — while over-approximating
/// puts noise on correct code, the failure the ADVICE tier exists to avoid.
pub fn warn_linked_group_append(
    data: &Data,
    diags: &mut crate::diagnostics::Diagnostics,
    fallback_file: &str,
) {
    if !crate::keys::linked_group_lint_enabled() {
        return;
    }
    let new_rec = data.def_nr("OpNewRecord");
    if new_rec == u32::MAX {
        return;
    }
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) {
            continue;
        }
        let def_file = if def.position.file.is_empty() {
            fallback_file
        } else {
            def.position.file.as_str()
        };
        let mut cx = GroupAppends {
            data,
            func: &def_body.variables,
            new_rec,
            cur: None,
            file: def_file,
        };
        cx.scan_block(&def_body.code, diags);
    }
}

/// One block's group appends — see [`warn_linked_group_append`].
struct GroupAppends<'a> {
    data: &'a Data,
    func: &'a Function,
    new_rec: u32,
    /// The nearest enclosing line marker, which is where a report lands.
    cur: Option<Position>,
    file: &'a str,
}

impl GroupAppends<'_> {
    fn scan_block(&mut self, node: &Value, diags: &mut crate::diagnostics::Diagnostics) {
        let mut here: Vec<(u16, usize, Position)> = Vec::new();
        let saved = self.cur;
        self.collect(node, true, &mut here);
        self.report(&here, diags);
        self.cur = saved;
        let mut nested: Vec<Value> = Vec::new();
        Self::nested_blocks(node, true, &mut nested);
        for b in &nested {
            self.scan_block(b, diags);
        }
    }
    fn collect(&mut self, node: &Value, top: bool, out: &mut Vec<(u16, usize, Position)>) {
        if let Some(p) = node.span_pos() {
            self.cur = Some(*p);
        } else if let Value::Line(n) = node {
            // BOTH carriers. `Span` alone silently degrades every report to the enclosing
            // function's line, because a statement's position rides a `Line` marker —
            // `DoubleMove::scan` reads both for the same reason.
            self.cur = Some(Position {
                file: crate::lexer::no_file(),
                line: *n,
                pos: 0,
            });
        }
        if !top && matches!(node.unspan(), Value::Block(_)) {
            return;
        }
        if let Value::Call(d, args) = node.unspan()
            && *d == self.new_rec
            && let Some(Value::Var(v)) = args.first().map(Value::unspan)
            && let Some(Value::Int(fld)) = args.get(2).map(Value::unspan)
            && *fld >= 0
            && *fld != i32::from(u16::MAX)
            && let Some(at) = self.cur
        {
            out.push((*v, *fld as usize, at));
        }
        node.unspan()
            .for_each_child(&mut |c| self.collect(c, false, out));
    }
    fn nested_blocks(node: &Value, top: bool, out: &mut Vec<Value>) {
        if !top && matches!(node.unspan(), Value::Block(_)) {
            out.push(node.clone());
            return;
        }
        node.unspan()
            .for_each_child(&mut |c| Self::nested_blocks(c, false, out));
    }
    fn report(&self, here: &[(u16, usize, Position)], diags: &mut crate::diagnostics::Diagnostics) {
        let mut vars: Vec<u16> = here.iter().map(|(v, _, _)| *v).collect();
        vars.sort_unstable();
        vars.dedup();
        for v in vars {
            if v as usize >= self.func.var_count() {
                continue;
            }
            // `.base()` — a holder spelled `S?` has the same fields and the same groups, so
            // the advice is the same. Matched bare, a nullable holder is the one spelling this
            // cannot see; the `optional` screen named it on this code's first run.
            let Type::Reference(td, _) = self.func.tp(v).base() else {
                continue;
            };
            for (_, members) in &crate::parser::objects::collection_groups_of(self.data, *td) {
                let filled: Vec<&String> = members
                    .iter()
                    .filter(|m| here.iter().any(|(hv, f, _)| *hv == v && *f == m.a_nr))
                    .map(|m| &m.name)
                    .collect();
                if filled.len() < 2 {
                    continue;
                }
                let Some(at) = here
                    .iter()
                    .filter(|(hv, f, _)| *hv == v && members.iter().any(|m| m.a_nr == *f))
                    .map(|(_, _, p)| p)
                    .max_by_key(|p| (p.line, p.pos))
                else {
                    continue;
                };
                let file = if at.file.is_empty() {
                    self.file
                } else {
                    at.file.as_str()
                };
                let holder = filled[0];
                let others = filled[1..]
                    .iter()
                    .map(|nm| format!("`{nm}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let route = if filled.len() == 2 {
                    "is a second route"
                } else {
                    "are second routes"
                };
                let msg = format!(
                    "{others} {route} to `{holder}`'s records, not collections of their own — \
                     this block appends to both, so one record set ends up holding everything \
                     they were given"
                );
                // A warning: the two batches land in one record set, which the author did
                // not mean, and nothing else says so — `lost-write`'s reason to gate.
                diags.add_at_coded(
                    crate::diagnostics::Level::Warning,
                    Some("linked-group-double-fill"),
                    &msg,
                    file,
                    at.line,
                    at.pos,
                );
            }
        }
    }
}

/// Is `v` a whole-record COPY of the parameter `base`, though `ownership_of` reads it as a
/// borrow of that parameter?
///
/// `v = p` from a record parameter — plain or `&` — deep-copies (`@FR-B-Copy`, @C86; through a
/// `&` by `@FR-C-Ref`): both emitters copy it, and `v`'s own type carries no dep, which is the
/// fact they read to free it.  `ownership_of` follows the bind back to the parameter and answers
/// `Borrowed`, the answer for a PROJECTION off it (`m = w.f`, `(B-View)`), whose type keeps the
/// dep and whose write does reach the caller.  A local with an owner witness is left out: it
/// holds a view on some paths, and its dep list does not say which.
fn copies_a_parameter(func: &crate::variables::Function, v: u16, base: u16) -> bool {
    base != u16::MAX
        && func.is_argument(base)
        && !func.is_argument(v)
        && func.tp(v).heap_def_nr().is_some()
        // @FR-O-Proxy asks copy — an empty dep list is the verdict that `v` owns a copy
        // rather than viewing the parameter; the emitters copy on the same fact.
        && func.tp(v).depend().is_empty()
        && func.owner_witness(v).is_none()
}

/// loft#1864 — a copy and the VIEWS bound off it are one value for the dead-store question.
///
/// `e = es[0]` binds `e` to an element of `es`'s own storage (`(B-View)`): a write through `e`
/// is a write into `es`, and a read of `e` is a read of `es`.  So two reads the access walk
/// counts on their own observe nothing outside the copy: the read of `es` that only BINDS such
/// a view, and a read of a member — the member itself or a place in it — that only feeds a
/// record write back INTO the group (`es[0] = e`, `es[1] = es[0]`).  Counted as reads, they hid exactly the read-modify-write of one element
/// that the lint exists for — `es = w.es; e = es[0]; e.awake = false; es[0] = e;` with `w`
/// unchanged and nothing reported.
///
/// Answers `acc` with each group's ROOT (the one member that is no view) carrying the group's
/// reads minus those two kinds, and the group's writes.  A view is a local assigned exactly
/// once, from a projection of another local, whose type keeps that local as a dependency and
/// which is neither a copy, a `&` link, an argument nor a capture; anything else is left as
/// the walk counted it.
fn with_view_groups(
    body: &Value,
    func: &Function,
    data: &Data,
    mut acc: Vec<(u16, u16)>,
) -> Vec<(u16, u16)> {
    let n = func.var_count();
    let mut binds: Vec<(u16, u16)> = Vec::new();
    let copy_record = data.def_nr("OpCopyRecord");
    let mut write_backs: Vec<(u16, u16)> = Vec::new();
    body.walk(&mut |node| match node.unspan() {
        // Only a heap local that keeps its base as a dependency can be a view; asked here so
        // a function without one allocates nothing (the lint runs over every definition).
        Value::Set(t, rhs) => {
            if let Some(b) = projection_root(rhs, data)
                && b != *t
                && (*t as usize) < n
                && func.tp(*t).heap_def_nr().is_some()
                && func.tp(*t).depend().contains(&b)
            {
                binds.push((*t, b));
            }
        }
        Value::Call(op, args) if *op == copy_record && args.len() >= 2 => {
            if let Some(m) = place_root(&args[0], data)
                && !matches!(args[1].unspan(), Value::Var(_))
                && let Some(d) = place_root(&args[1], data)
            {
                write_backs.push((m, d));
            }
        }
        _ => {}
    });
    if binds.is_empty() && write_backs.is_empty() {
        return acc;
    }
    let mut sets = vec![0u16; n];
    body.walk(&mut |node| {
        if let Value::Set(t, _) = node.unspan()
            && let Some(slot) = sets.get_mut(*t as usize)
        {
            *slot = slot.saturating_add(1);
        }
    });
    let is_view = |t: u16, b: u16| {
        (t as usize) < n
            && sets[t as usize] == 1
            && !func.is_argument(t)
            && !func.is_captured(t)
            && !func.holds_a_copy(t)
            // `@FR-N-Shape` — a `&τ?` links exactly as its dense twin does.
            && !matches!(func.tp(t).base(), crate::data::Type::RefVar(_))
            && !is_value_struct_local(func.tp(t), data)
            && func.tp(t).heap_def_nr().is_some()
            && func.tp(t).depend().contains(&b)
    };
    // Each view's base; a view of a view joins the same group.
    let mut base: Vec<Option<u16>> = vec![None; n];
    for &(t, b) in &binds {
        if is_view(t, b) {
            base[t as usize] = Some(b);
        }
    }
    let root_of = |mut v: u16| {
        let mut steps = 0;
        while let Some(b) = base[v as usize] {
            v = b;
            steps += 1;
            if steps > n {
                break;
            }
        }
        v
    };
    let mut internal = vec![0u16; n];
    let mut writes = vec![0u16; n];
    let mut grouped = vec![false; n];
    for t in 0..n as u16 {
        if base[t as usize].is_some() {
            let r = root_of(t);
            grouped[r as usize] = true;
            // The read of the base that bound this view.
            internal[r as usize] = internal[r as usize].saturating_add(1);
        }
    }
    for &(m, d) in &write_backs {
        if (m as usize) < n && (d as usize) < n {
            let r = root_of(m);
            if root_of(d) == r {
                grouped[r as usize] = true;
                internal[r as usize] = internal[r as usize].saturating_add(1);
            }
        }
    }
    let mut reads = vec![0u16; n];
    for v in 0..n as u16 {
        let r = root_of(v);
        if grouped[r as usize] {
            let (rd, wr) = acc[v as usize];
            reads[r as usize] = reads[r as usize].saturating_add(rd);
            writes[r as usize] = writes[r as usize].saturating_add(wr);
        }
    }
    for r in 0..n {
        if grouped[r] && base[r].is_none() {
            acc[r] = (reads[r].saturating_sub(internal[r]), writes[r]);
        }
    }
    acc
}

#[expect(
    clippy::too_many_lines,
    reason = "one lint pass whose cases share the liveness it builds; a split would hand that state through"
)]
pub fn warn_dead_stores(
    data: &Data,
    diags: &mut crate::diagnostics::Diagnostics,
    fallback_file: &str,
) {
    if !crate::keys::dead_stores_enabled() {
        return;
    }
    let mut confined: HashMap<u32, bool> = HashMap::default();
    let mut answer_apart: HashMap<(u32, u16), bool> = HashMap::default();
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) {
            continue;
        }
        crate::data::checkpoint_def("lints/dead-stores", data, d_nr);
        // `var_source` gives a line in the file THIS definition was parsed from, so the
        // file must come from the definition too — the same pairing that put the copy
        // notice on the consumer's entry file. It bites harder here: this is a
        // `warning`, and a warning gates a library's CI, so a dependency's dead store
        // would fail a consumer that cannot see the line it names.
        let def_file = if def.position.file.is_empty() {
            fallback_file
        } else {
            def.position.file.as_str()
        };
        let func = &def_body.variables;
        let n = func.var_count();
        let acc = with_view_groups(
            &def_body.code,
            func,
            data,
            dead_store_accesses(&def_body.code, func, data),
        );
        for (param, kind) in crate::lost_parameter::lost_writes(&def_body.code, func, data) {
            report_lost_parameter_write(func, param, kind, def_file, diags);
        }
        for i in 0..n {
            let v = i as u16;
            // `@FR-F-ParamValue` — a value-struct parameter's entry copy holds what the body
            // does with the parameter: written and never read, the write stays in the callee.
            if let Some(param) = func.param_copy_of(v, data) {
                let (reads, write_targets) = acc.get(i).copied().unwrap_or((0, 0));
                if reads == 0 && write_targets > 0 {
                    report_lost_parameter_write(func, param, "value-struct", def_file, diags);
                }
                continue;
            }
            if let Some(capture) = crate::scopes::kept_capture(&def_body.code, func, data, v) {
                report_lost_capture_writes(
                    data,
                    def_body,
                    (v, capture),
                    def_file,
                    diags,
                    &mut confined,
                    &mut answer_apart,
                );
                continue;
            }
            if captures_a_value(func, v) {
                report_lost_value_writes(
                    data,
                    def_body,
                    v,
                    def_file,
                    diags,
                    &mut confined,
                    &mut answer_apart,
                );
                continue;
            }
            let name = func.written_name(v);
            // C23-R12 — a `_` name is unused on purpose; the lint reads the spelling.
            if name.starts_with('_')
                || name.contains('#')
                || func.is_argument(v)
                || func.is_captured(v)
                || data.def_nr_seen_by(d_nr, name) != u32::MAX
            {
                continue;
            }
            // A `&`-reference (`RefVar`) explicitly aliases its target; a write through it always
            // propagates, so never a dead store — exclude regardless of the ownership verdict.
            // @FR-B-Ref-Alias: a link to a value struct (`q = &s.h`) has the type of what it names.
            if matches!(func.tp(v), crate::data::Type::RefVar(_)) || func.names_a_place(v) {
                continue;
            }
            let (reads, write_targets) = acc.get(i).copied().unwrap_or((0, 0));
            // A copy that IS read can still have lost a write: the field written is not the
            // one read (`v = f(s); v.x = 1; use(v.y)`), or an append into a field (`v.xs +=
            // [1]`), which `write_targets` does not count.  Judged per field, below.
            if reads > 0 {
                report_lost_field_writes(
                    data,
                    def_body,
                    v,
                    def_file,
                    diags,
                    &mut confined,
                    &mut answer_apart,
                );
                continue;
            }
            // The dead-store signal: mutated via an `OpSet*` (write_targets>0) but never read
            // (reads==0). A var mutated this way was read as the write BASE at parse, so `uses`
            // was >0 there and `test_used` (uses==0) stayed silent — the two lints are disjoint
            // structurally. (`uses` is not maintained in the post-scopes `def.variables`.)
            if !(reads == 0 && write_targets > 0) {
                continue;
            }
            // loft#2026 — a NULLABLE local bound only to `null` holds no copy: a write through
            // it is dropped at run time and the log says so, and the copy this lint explains
            // never happened.  The `else` arm of a discharge is the compile-time cure (@F126).
            // Nullable only: a dense keyed or value-struct copy lowers as a null bind and a
            // fill op, and that copy IS the one the lint is for.
            if matches!(func.tp(v), crate::data::Type::Optional(_))
                && bound_only_to_null(&def_body.code, v, data)
            {
                continue;
            }
            // A dead store requires the var to OWN its store (a copy). A Borrowed/Join var
            // aliases a source it borrows, so the write PROPAGATES — not dead. Exception: the
            // copy idiom builds a vector copy as `OpGetField(__vdb, …)`, so `ownership_of` reports
            // `Borrowed{base=__vdb}` for a genuinely-owned copy — a base that is a SYNTH buffer
            // (or the var itself) means owned-via-buffer, not an alias of a live sibling
            // (`is_synth_buffer`, the P0.2 finding shared with `report_copies`).
            //
            // @PLN107 value-struct completeness: a `value struct` local ALWAYS owns its store —
            // reading a value struct out of a field/element COPIES it (the `value_struct_copy`
            // pass materialises a fresh `OpCopyRecord`; DESIGN @PLN101), so `m = w.field; m.x = 9`
            // (m unread) is a lost write, the same footgun as the vector copy. `ownership_of`
            // conservatively reports `Borrowed{source-view}` there, so without this explicit
            // value-struct test it is a false NEGATIVE. A plain reference `struct` ALIASES (the
            // write propagates) and correctly stays `Borrowed` → silent; a link to a value struct
            // is excluded above.
            // The parser's own `(B-Copy)` verdict comes first: a bind it lowered as a COPY of a
            // place owns that copy, whatever dep the local's type keeps for its lifetime — a
            // text local bound from a field (`t = s.name`) carries the field's base (loft#1840).
            // The scope pass's too: a bind it MATERIALISED holds a copy whatever dep the type
            // kept before the copy was decided (`Function::holds_a_copy`).
            // A record a call answered from a place of the caller's (`b = whole(a)`) is a copy
            // too, once the local's type keeps nothing of that place (`(F-Ret)`).
            let owns = holds_a_reachable_copy(data, func, &def_body.code, v)
                || match ownership_of(data, d_nr, &Value::Var(v)) {
                    // A LINT screen, not an emitter: `owns` decides whether to look at `v`
                    // at all, so keeping `Owned`'s answer costs at most a diagnostic that is
                    // examined further, never a free (@PLN155 phase 2).
                    Own::Owned | Own::Unknown => true,
                    Own::Borrowed { base } | Own::Join { base } => {
                        base == v
                            || (base != u16::MAX
                                && is_synth_buffer(func.label(base))
                                && !is_shared_backing(data, d_nr, func, v, base))
                            || copies_a_parameter(func, v, base)
                    }
                };
            if !owns {
                continue;
            }
            let (line, col) = func.var_source(v);
            // @PLN102 arc-C steer (alias-where-correct.md step 6): the write-through-intent case.
            // A copy mutated then discarded has no correct copy meaning, so point straight at the
            // explicit fix — `&` for write-through — and offer the read-back alternative if a copy
            // really was intended. (The write-through is ALWAYS the programmer's explicit `&`, never
            // inferred — see alias-where-correct.md: copy is the semantics, links are explicit.)
            let msg = format!(
                "'{name}' is mutated but its value is never read — the write is LOST. A whole-value \
                 bind (`{name} = …`) COPIES the heap value, so the mutation lands in the copy, \
                 not the source."
            );
            diags.add_at_coded(
                crate::diagnostics::Level::Warning,
                Some("lost-write"),
                &msg,
                def_file,
                line,
                col,
            );
            // @PLN131 — both ways out are Conditional, and that is the honest tier: the
            // diagnostic proves the write is lost, not which of the two the author meant.
            // `&` write-through leads, because it is the idiom that generalises; reading
            // the local back is a local repair of one binding.
            diags.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!("bind a live reference: `{name} = &…`"),
                condition: Some(format!(
                    "the write is meant to reach the source `{name}` was bound from"
                )),
                edit: None,
                concept: "reference",
                concept_ref: "@F21",
            });
            diags.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!("read `{name}` after the mutation"),
                condition: Some(format!(
                    "a copy WAS intended — then the mutated `{name}` is what should be read"
                )),
                edit: None,
                concept: "copy",
                concept_ref: "@F106",
            });
        }
    }
}

/// `lost-write` for a value-struct, `text` or tuple PARAMETER (`kind`) the body writes and never
/// reads (`@FR-F-ParamValue`, @C198; `@FR-F-ParamText`, `@FR-F-ParamTuple`): the parameter is the argument's value, so the write ends with the call.
/// `&` is the way to change the caller's value, as for a scalar parameter.
fn report_lost_parameter_write(
    func: &crate::variables::Function,
    param: u16,
    kind: &str,
    def_file: &str,
    diags: &mut crate::diagnostics::Diagnostics,
) {
    let name = func.name(param);
    let (line, col) = func.var_source(param);
    diags.add_at_coded(
        crate::diagnostics::Level::Warning,
        Some("lost-write"),
        &format!(
            "'{name}' is written but never read — the write is LOST. A {kind} parameter is \
             the argument's value, so the write stays in this function and the caller's value \
             does not change."
        ),
        def_file,
        line,
        col,
    );
    diags.fix_last(crate::diagnostics::Fix {
        kind: crate::diagnostics::FixKind::Conditional,
        title: format!("declare the parameter `&`: `{name}: &…`"),
        condition: Some(format!("the write is meant to reach the caller's `{name}`")),
        edit: None,
        concept: "reference",
        concept_ref: "@F21",
    });
}

/// `lost-write` per FIELD (`@FR-B-Copy`, `@FR-F-Ret`): a struct local bound to a COPY of a
/// place — a place the parser marked copied, a value struct, or a call returning a projection
/// of an argument the caller named — whose field is written and never read, while the local
/// itself is not used whole (passed on, returned, written back, rendered).  [`warn_dead_stores`]
/// sees such a local as read when ANOTHER field is, so this write was lost silently.
///
/// Order-insensitive, so an under-approximation: a field read anywhere in the body, before
/// the write or in a later loop pass, keeps it quiet.
fn report_lost_field_writes(
    data: &Data,
    def_body: &crate::data::Body,
    v: u16,
    def_file: &str,
    diags: &mut crate::diagnostics::Diagnostics,
    confined: &mut HashMap<u32, bool>,
    answer_apart: &mut HashMap<(u32, u16), bool>,
) {
    // The path shape names the write itself; the field shape below is its order-blind fallback.
    if report_writes_dead_after(data, def_body, v, def_file, diags, confined, answer_apart) {
        return;
    }
    let func = &def_body.variables;
    let crate::data::Type::Reference(d, _) = func.tp(v).base() else {
        return;
    };
    if !matches!(data.def(*d).def_type, DefType::Struct) || holds_a_group(data, *d) {
        return;
    }
    if !holds_a_reachable_copy(data, func, &def_body.code, v) {
        return;
    }
    let mut walk = FieldUses {
        data,
        func,
        v,
        copied: false,
        projs: &data.op_sets().projections,
        writes: &data.op_sets().write_first_arg,
        copy_record: data.def_nr("OpCopyRecord"),
        database: data.def_nr("OpDatabase"),
        cur: None,
        line: None,
        written: Vec::new(),
        read: HashSet::default(),
        whole: false,
    };
    walk.visit(&def_body.code);
    if walk.whole {
        return;
    }
    let name = func.name(v);
    let mut reported = HashSet::default();
    for (field, at) in walk.written {
        if walk.read.contains(&field) || !reported.insert(field) {
            continue;
        }
        let (line, col) = at
            .as_ref()
            .map_or_else(|| func.var_source(v), |p| (p.line, p.pos));
        let file = match &at {
            Some(p) if !p.file.is_empty() => p.file.as_str(),
            _ => def_file,
        };
        let msg = format!(
            "'{name}' holds a COPY, and this field written into it is never read — the write \
             is LOST. A whole-value bind copies the place it reads, and so does a call that \
             returns one, so the write lands in the copy, not the source."
        );
        diags.add_at_coded(
            crate::diagnostics::Level::Warning,
            Some("lost-write"),
            &msg,
            file,
            line,
            col,
        );
        diags.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("bind a live reference: `{name} = &…`"),
            condition: Some(format!(
                "the write is meant to reach the place `{name}` was copied from"
            )),
            edit: None,
            concept: "reference",
            concept_ref: "@F21",
        });
        diags.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("read the field of `{name}` after the write"),
            condition: Some(
                "a copy WAS intended — then the written field is what should be read".to_string(),
            ),
            edit: None,
            concept: "copy",
            concept_ref: "@F106",
        });
    }
}

/// `lost-write`, the PATH shape (`@FR-B-Copy`): a local that only ever holds a COPY of a place
/// — or a view into that copy — written through, after which no path reads it before it dies.
/// The cursor walk `cur = t; … cur.left = Tree {…}; return` is the case: `cur` is read on every
/// step of the walk, so neither the count nor the per-field shape sees the last write, which
/// lands in the copy and is freed with it.  Answers whether it reported.
///
/// A backward liveness pass over the body for `v` and every local bound from it.  Anything the
/// pass cannot follow — a jump inside an expression that names the copy, an iterator, a
/// generator — counts as a read, so it under-approximates: a write it reports is lost on every
/// run that reaches it.  A statement that writes the copy and nothing else is no read of it
/// (`for … { box_add(q, …) }`): the next pass reads the copy only to write it again.
fn report_writes_dead_after(
    data: &Data,
    def_body: &crate::data::Body,
    v: u16,
    def_file: &str,
    diags: &mut crate::diagnostics::Diagnostics,
    confined: &mut HashMap<u32, bool>,
    answer_apart: &mut HashMap<(u32, u16), bool>,
) -> bool {
    let func = &def_body.variables;
    // A scalar holds no place, so nothing is written through it (`e = ch#index`): no walk.
    if matches!(
        func.tp(v).base(),
        Type::Integer(_)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Enum(_, false, _)
    ) {
        return false;
    }
    // Every whole bind of `v` copies a place, steps into what `v` already holds, or is `null`.
    let mut copies = false;
    let mut other = false;
    let mut generator = false;
    def_body.code.walk(&mut |n| match n {
        Value::Set(to, rhs) if *to == v => match rhs.unspan() {
            Value::Null => {}
            // The absent arm of a nullable read (a link word's `null`, `@C182`).
            Value::Call(d, a) if a.is_empty() && data.def(*d).name() == "OpNullRefSentinel" => {}
            r if place_root(r, data) == Some(v) && !matches!(r, Value::Var(_)) => {}
            r if steps_into(r, v, data) => {}
            _ if copies_a_place(data, func, rhs, v) => copies = true,
            // A projection the parser lowered as a copy (`v = s.items`, `(B-Copy)`).
            r if func.holds_a_copy(v) && place_root(r, data).is_some_and(|x| x != v) => {
                copies = true;
            }
            _ => other = true,
        },
        Value::Yield(_) => generator = true,
        _ => {}
    });
    if !copies || other || generator {
        return false;
    }
    let lost = writes_dead_after(data, def_body, (v, None), None, confined, answer_apart);
    let any = !lost.is_empty();
    for (file, line, col) in lost {
        let file = if file.is_empty() { def_file } else { &file };
        report_dead_after_write(func.name(v), file, (line, col), diags);
    }
    any
}

/// Where a write to what `v` holds, or to a view of it, is read by no path before it dies:
/// file (empty for the function's own), line and column, each place once.  `capture` is the pattern
/// capture that names what `v` holds, `None` for a local: every operator that changes what it holds
/// counts there, an append as well as a store.  With `within`, only the writes in those statements.
///
/// A length observes how many elements there are and none of their values, so it is no reader of a
/// store into one (`e[0] = 7; len(e)`).  It does read what an append, a removal or a clear did, so
/// for a capture the two kinds of write are judged apart.
fn writes_dead_after(
    data: &Data,
    def_body: &crate::data::Body,
    (v, capture): (u16, Option<u16>),
    within: Option<&HashSet<*const Value>>,
    confined: &mut HashMap<u32, bool>,
    answer_apart: &mut HashMap<(u32, u16), bool>,
) -> Vec<(String, u32, u32)> {
    let func = &def_body.variables;
    // The group: `v` and every local whose bind reads it and whose type can view a store (a
    // view of the copy, or anything that may hold one — a read of it is counted as a read of
    // the copy).  A scalar, a character or a text read out of the copy views nothing.
    let mut group: HashSet<u16> = HashSet::default();
    group.insert(v);
    loop {
        let before = group.len();
        def_body.code.walk(&mut |n| {
            if let Value::Set(to, rhs) = n
                && !group.contains(to)
                && !func.label(*to).starts_with("__own_")
                // `@FR-B-Copy` — a projection bind the scope pass materialised is a copy of
                // its own: a write through it never reaches `v`.
                && !(func.is_materialised(*to) && place_root(rhs, data).is_some())
                && !matches!(
                    func.tp(*to).base(),
                    Type::Integer(_)
                        | Type::Boolean
                        | Type::Float
                        | Type::Single
                        | Type::Character
                        | Type::Text(_)
                        | Type::Enum(_, false, _)
                )
                && mentions_any(rhs, &group)
                && !answers_apart(data, rhs, &group)
            {
                group.insert(*to);
            }
        });
        if group.len() == before {
            break;
        }
    }
    let mut lost = Vec::new();
    for capture in std::iter::once(None).chain(capture.map(Some)) {
        let mut cx = AccessCx::new(data, func);
        if capture.is_some() {
            cx.lens = std::sync::Arc::default();
        }
        let mut walk = PathLive {
            data,
            func,
            v,
            capture,
            group: &group,
            cx,
            distinct: data.def_nr("OpDistinctStore"),
            breaks: Vec::new(),
            continues: Vec::new(),
            span: None,
            line: None,
            lost: Vec::new(),
            within,
            acc: Vec::new(),
            params: HashMap::default(),
            confined,
            answer_apart,
            code: &def_body.code,
            reach: None,
        };
        walk.live_in(&def_body.code, false, true);
        lost.append(&mut walk.lost);
    }
    let mut seen = HashSet::default();
    let mut out = Vec::new();
    for at in lost {
        let (line, col) = at
            .as_ref()
            .map_or_else(|| func.var_source(v), |p| (p.line, p.pos));
        if !seen.insert((line, col)) {
            continue;
        }
        out.push((
            at.map_or_else(String::new, |p| p.file.to_string()),
            line,
            col,
        ));
    }
    out
}

/// `lost-write` for a pattern capture that KEPT its value (`@FR-P-Cap-View`): its place got a new
/// value, so a write through the capture after that lands in the value it kept.  `kept` is that
/// value and the capture it belongs to.  Only a write the replacement comes before on every path:
/// one it does not may reach the place itself.
fn report_lost_capture_writes(
    data: &Data,
    def_body: &crate::data::Body,
    (kept, capture): (u16, u16),
    def_file: &str,
    diags: &mut crate::diagnostics::Diagnostics,
    confined: &mut HashMap<u32, bool>,
    answer_apart: &mut HashMap<(u32, u16), bool>,
) {
    let after = crate::scopes::after_keep(&def_body.code, kept);
    let name = crate::variables::author_spelling(def_body.variables.name(capture));
    for (file, line, col) in writes_dead_after(
        data,
        def_body,
        (kept, Some(capture)),
        Some(&after),
        confined,
        answer_apart,
    ) {
        let file = if file.is_empty() { def_file } else { &file };
        let why =
            "The place it was matched in has got a new value, so the write lands in the old one.";
        let meant = "the write is meant to change the new value";
        report_lost_capture_write(&name, (why, meant), file, (line, col), diags);
    }
}

fn report_lost_capture_write(
    name: &str,
    (why, meant): (&str, &str),
    file: &str,
    (line, col): (u32, u32),
    diags: &mut crate::diagnostics::Diagnostics,
) {
    diags.add_at_coded(
        crate::diagnostics::Level::Warning,
        Some("lost-write"),
        &format!(
            "'{name}' keeps the value it matched, and nothing reads it after this write — the \
             write is LOST. {why}"
        ),
        file,
        line,
        col,
    );
    diags.fix_last(crate::diagnostics::Fix {
        kind: crate::diagnostics::FixKind::Conditional,
        title: format!("write through the subject of the match instead of `{name}`"),
        condition: Some(meant.to_string()),
        edit: None,
        concept: "reference",
        concept_ref: "@F21",
    });
}

/// Is `v` a pattern capture that holds the value it matched, a scalar or a `text`, and no view of
/// its place (`@FR-P-Cap-View`)?
fn captures_a_value(func: &Function, v: u16) -> bool {
    func.is_capture(v)
        && !func.is_captured(v)
        && matches!(
            func.tp(v).base(),
            Type::Integer(_)
                | Type::Boolean
                | Type::Float
                | Type::Single
                | Type::Character
                | Type::Text(_)
                | Type::Enum(_, false, _)
        )
}

/// Is `v` read in `node` anywhere but in a new value for itself (`v += 1`)?
fn read_beside_its_binds(node: &Value, v: u16) -> bool {
    match node {
        Value::Set(to, _) if *to == v => false,
        Value::Var(x) => *x == v,
        _ => {
            let mut read = false;
            node.for_each_child(&mut |c| read = read || read_beside_its_binds(c, v));
            read
        }
    }
}

/// `lost-write` for a pattern capture that holds a value (`@FR-P-Cap-View`): a write to it that no
/// path reads afterwards.  Where the write to a `text` reaches the subject, the statement that
/// writes it back is such a read.  A number nothing reads at all is
/// `never-read`'s, which every name gets but the `_mv_` ones an enum's arm makes.
fn report_lost_value_writes(
    data: &Data,
    def_body: &crate::data::Body,
    v: u16,
    def_file: &str,
    diags: &mut crate::diagnostics::Diagnostics,
    confined: &mut HashMap<u32, bool>,
    answer_apart: &mut HashMap<(u32, u16), bool>,
) {
    let func = &def_body.variables;
    if !matches!(func.tp(v).base(), Type::Text(_))
        && !func.label(v).starts_with("_mv_")
        && !read_beside_its_binds(&def_body.code, v)
    {
        return;
    }
    let name = crate::variables::author_spelling(func.name(v));
    for (file, line, col) in
        writes_dead_after(data, def_body, (v, Some(v)), None, confined, answer_apart)
    {
        let file = if file.is_empty() { def_file } else { &file };
        let why = "A number or a text is captured as a value, so the write does not reach the place it was matched in.";
        let meant = "the write is meant to change the value the pattern matched";
        report_lost_capture_write(&name, (why, meant), file, (line, col), diags);
    }
}

/// Is `rhs` a call whose result views none of `group` (`@FR-B-Copy`, `@FR-F-Ret`)?  A loft
/// function's result views only the parameters its return type's deps name — the borrow fact
/// the scope pass trusts — so `g = balustrade_quads(q, …)`, built in the caller's own return
/// buffer, holds no part of the copy `q` and reading `g` is no read of `q`.  A function that
/// returns a place (`returned_ref`) or has no loft body answers no: its result may be the copy.
fn answers_apart(data: &Data, rhs: &Value, group: &HashSet<u16>) -> bool {
    let Value::Call(fn_nr, args) = rhs.unspan() else {
        return false;
    };
    let def = data.def(*fn_nr);
    if def.returned_ref
        || def.name().starts_with("Op")
        || data.is_native_callee(*fn_nr)
        || !matches!(def.def_type, DefType::Function)
    {
        return false;
    }
    !def.returned()
        .depend()
        .iter()
        .any(|&j| args.get(j as usize).is_none_or(|a| mentions_any(a, group)))
}

/// Does `callee`'s ANSWER carry nothing of the VALUE of its parameter `p` (`@FR-B-Copy`)?
/// `answers_apart` asks whether the result VIEWS an argument; this asks whether anything read
/// from `p` reaches it: `balustrade_quads(q, a, b)` writes `q` and answers a line built from
/// `a` and `b`, while `put_at(b, v)` answers `b`'s count.  The walk spreads a taint from `p`
/// to a fixpoint — to every local bound from a tainted value, and to every argument an
/// operator stores into, or a call may write, when a tainted value is handed to it — and the
/// answer is apart when neither the body's tail nor any `return` names a tainted local
/// ([`spread_taint`]).  A
/// callee with no loft body, one that returns a place, or one whose result's deps name `p`
/// answers no: whatever the walk cannot follow counts as carried.
fn answer_apart_from(
    data: &Data,
    callee: u32,
    p: u16,
    params: &mut HashMap<u32, HashSet<u16>>,
) -> bool {
    let def = data.def(callee);
    let def_body = data.body(callee);
    if def.returned == Type::Void {
        return true;
    }
    if def.returned_ref
        || def.name().starts_with("Op")
        || *def_body.code() == Value::Null
        || !matches!(def.def_type, DefType::Function)
        || def.returned().depend().contains(&p)
    {
        return false;
    }
    let mut seed: HashSet<u16> = HashSet::default();
    seed.insert(p);
    let taint = spread_taint(data, def_body.code(), seed, params);
    let names_taint = |v: &Value, taint: &HashSet<u16>| {
        v.any_node(&mut |n| n.var_named_here().is_some_and(|x| taint.contains(&x)))
    };
    let mut carried = names_taint(def_body.code().tail(), &taint);
    def_body.code().any_node(&mut |n| {
        if let Value::Return(e) = n
            && names_taint(e, &taint)
        {
            carried = true;
        }
        false
    });
    !carried
}

/// The locals of `code` a value read from `seed` can reach (`@FR-B-Copy`): `seed` itself, every
/// local bound from a value naming one of them, and every argument an operator stores into —
/// or a call may write — when such a value is handed to it.  Flow-insensitive, to a fixpoint;
/// a native call the walk cannot read may store into any of its arguments, so too wide an
/// answer is the only error it makes — every caller treats a reached local as carrying the
/// value.
fn spread_taint(
    data: &Data,
    code: &Value,
    seed: HashSet<u16>,
    params: &mut HashMap<u32, HashSet<u16>>,
) -> HashSet<u16> {
    let mut taint = seed;
    let names_taint = |v: &Value, taint: &HashSet<u16>| {
        v.any_node(&mut |n| n.var_named_here().is_some_and(|x| taint.contains(&x)))
    };
    loop {
        let mut reached: Vec<u16> = Vec::new();
        code.any_node(&mut |n| {
            match n {
                Value::Set(to, rhs) | Value::TuplePut(to, _, rhs) if names_taint(rhs, &taint) => {
                    reached.push(*to);
                }
                Value::Call(c, args) if args.iter().any(|a| names_taint(a, &taint)) => {
                    let name = data.def(*c).name();
                    if let Some(t) = crate::pure_reuse::write_target(name) {
                        reached.extend(args.get(t).map(|a| arg_roots(data, a)).unwrap_or_default());
                    } else if name.starts_with("Op") && crate::pure_reuse::reads_only(name) {
                    } else if name.starts_with("Op") || data.is_native_callee(*c) {
                        for a in args {
                            reached.extend(arg_roots(data, a));
                        }
                    } else {
                        let written = callee_written_params(data, *c, params, &mut Vec::new());
                        for (i, a) in args.iter().enumerate() {
                            if written.contains(&(i as u16)) {
                                reached.extend(arg_roots(data, a));
                            }
                        }
                    }
                }
                _ => {}
            }
            false
        });
        let before = taint.len();
        taint.extend(reached);
        if taint.len() == before {
            return taint;
        }
    }
}

/// How many nodes of `node` name a variable of `group`, in any of the spellings
/// [`Value::var_named_here`] lists.
fn group_namings(node: &Value, group: &HashSet<u16>) -> usize {
    let mut n = 0;
    node.walk(&mut |m| {
        if m.var_named_here().is_some_and(|x| group.contains(&x)) {
            n += 1;
        }
    });
    n
}

/// One [`report_writes_dead_after`] finding, with the `&` cure.
fn report_dead_after_write(
    name: &str,
    file: &str,
    (line, col): (u32, u32),
    diags: &mut crate::diagnostics::Diagnostics,
) {
    {
        let msg = format!(
            "'{name}' holds a COPY, and nothing reads it after this write — the write is LOST. \
             A whole-value bind (`{name} = …`) copies the place it reads, so the write lands in \
             the copy, which is freed unread."
        );
        diags.add_at_coded(
            crate::diagnostics::Level::Warning,
            Some("lost-write"),
            &msg,
            file,
            line,
            col,
        );
        diags.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!(
                "bind a live reference: `{name} = &…`, and step with `{name} = &{name}.…`"
            ),
            condition: Some(format!(
                "the write is meant to reach the place `{name}` was copied from"
            )),
            edit: None,
            concept: "reference",
            concept_ref: "@F21",
        });
    }
}

/// Does `rhs` step `v` into what it already holds — a child reached through an out-of-line
/// field (`cur = cur.left`, `OpRefFromChildRec(OpGetField(cur, …))`), or the payload of a
/// linked tagged child (`@C182`: `OpGetField(OpRefFromChildRec(OpGetField(cur, …)), payload)`)?
fn steps_into(rhs: &Value, v: u16, data: &Data) -> bool {
    match rhs.unspan() {
        Value::Call(_, args) if args.len() == 1 => place_root(&args[0], data) == Some(v),
        Value::Call(d, args)
            if data.def(*d).name() == "OpGetField"
                && args.first().is_some_and(
                    |a| matches!(a.unspan(), Value::Call(_, inner) if inner.len() == 1),
                ) =>
        {
            steps_into(&args[0], v, data)
        }
        _ => false,
    }
}

/// Does `node` mention any variable of `group`?
fn mentions_any(node: &Value, group: &HashSet<u16>) -> bool {
    let mut hit = false;
    node.walk(&mut |n| {
        if let Value::Var(x) = n
            && group.contains(x)
        {
            hit = true;
        }
    });
    hit
}

/// Does `node` hold a jump (`return`, `break`, `continue`) that an expression-level walk
/// cannot follow?
fn holds_jump(node: &Value) -> bool {
    let mut hit = false;
    node.walk(&mut |n| {
        if matches!(n, Value::Return(_) | Value::Break(_) | Value::Continue(_)) {
            hit = true;
        }
    });
    hit
}

/// The backward walk of [`report_writes_dead_after`]: is the copy read on some path from a
/// point on?
struct PathLive<'a> {
    data: &'a Data,
    func: &'a Function,
    v: u16,
    /// The pattern capture that names what `v` holds ([`writes_dead_after`]).
    capture: Option<u16>,
    group: &'a HashSet<u16>,
    cx: AccessCx<'a>,
    /// `OpDistinctStore` — the scope pass's own ownership test, which observes nothing.
    distinct: u32,
    /// Liveness at each enclosing loop's exit and head, innermost last.
    breaks: Vec<bool>,
    continues: Vec<bool>,
    span: Option<Position>,
    line: Option<u32>,
    lost: Vec<Option<Position>>,
    /// Report only a write in one of these statements.
    within: Option<&'a HashSet<*const Value>>,
    /// [`Self::stmt`]'s per-variable access counts, reset for each statement: one buffer for
    /// the walk, not one per statement (`tests/frontend_counts.rs`).
    acc: Vec<(u16, u16)>,
    /// [`callee_written_params`]' memo, for [`Self::call_writes`].
    params: HashMap<u32, HashSet<u16>>,
    /// [`crate::effect_confined::effect_confined`]'s memo, for [`Self::writes_only_the_copy`].
    confined: &'a mut HashMap<u32, bool>,
    /// [`answer_apart_from`]'s memo, for [`Self::writes_only_the_copy`].
    answer_apart: &'a mut HashMap<(u32, u16), bool>,
    /// The function's body, and the locals a value read from the group can reach in it
    /// ([`spread_taint`]), made the first time a closure call needs them.
    code: &'a Value,
    reach: Option<HashSet<u16>>,
}

impl PathLive<'_> {
    /// Liveness before `node`, given liveness after it; records a lost write when `report`.
    fn live_in(&mut self, node: &Value, out: bool, report: bool) -> bool {
        match node {
            Value::Span(b) => {
                let saved = self.span;
                self.span = Some(b.0);
                let r = self.live_in(&b.1, out, report);
                self.span = saved;
                r
            }
            Value::Line(l) => {
                self.line = Some(*l);
                out
            }
            Value::Block(b) => self.seq(&b.operators, out, report),
            Value::Insert(ops) => self.seq(ops, out, report),
            Value::If(c, t, e) => {
                if self.is_machinery(c) {
                    return out;
                }
                let lt = self.live_in(t, out, report);
                let le = self.live_in(e, out, report);
                self.stmt(c, lt || le, false)
            }
            Value::Loop(b) => {
                // The head's liveness is a fixpoint over the body; report on the final pass.
                let mut head = false;
                loop {
                    self.breaks.push(out);
                    self.continues.push(head);
                    let next = self.seq(&b.operators, head, false);
                    self.breaks.pop();
                    self.continues.pop();
                    if next == head {
                        break;
                    }
                    head = next;
                }
                self.breaks.push(out);
                self.continues.push(head);
                let r = self.seq(&b.operators, head, report);
                self.breaks.pop();
                self.continues.pop();
                r
            }
            Value::Break(n) => Self::jump(&self.breaks, *n),
            Value::Continue(n) => Self::jump(&self.continues, *n),
            Value::Return(val) => self.stmt(val, false, false),
            Value::Set(to, _) if self.func.label(*to).starts_with("__own_") => out,
            Value::Iter(..) | Value::Parallel(_) | Value::Yield(_) => {
                out || mentions_any(node, self.group)
            }
            other => {
                let Some(built) = self.built_apart(other) else {
                    return self.stmt(other, out, report);
                };
                // (What holds for the statement holds for the ones it builds its value with.)
                let within = self.within;
                if within.is_some_and(|w| w.contains(&std::ptr::from_ref(other))) {
                    self.within = None;
                }
                let r = self.seq(built, out, report);
                self.within = within;
                r
            }
        }
    }

    /// The statements that build the value a write takes, where the copy is named in them alone:
    /// `o.gs += [guard(q, f(i), i)]` makes its list apart and appends it whole.  Judged as one
    /// statement, the write into the copy in there would read as a reader of it.
    fn built_apart<'b>(&self, node: &'b Value) -> Option<&'b [Value]> {
        let Value::Call(d, args) = node else {
            return None;
        };
        if !self.data.def(*d).name().starts_with("Op") {
            return None;
        }
        let mut named = args.iter().filter(|a| mentions_any(a, self.group));
        match (named.next().map(Value::unspan), named.next()) {
            (Some(Value::Block(b)), None) => Some(&b.operators),
            _ => None,
        }
    }

    fn seq(&mut self, ops: &[Value], out: bool, report: bool) -> bool {
        // A statement's line marker comes BEFORE it, so walk forward once to pair each
        // statement with its line, then fold backward.
        let mut lines = Vec::with_capacity(ops.len());
        let mut line = self.line;
        for op in ops {
            if let Value::Line(l) = op {
                line = Some(*l);
            }
            lines.push(line);
        }
        let mut after = out;
        for (op, l) in ops.iter().zip(lines).rev() {
            self.line = l;
            after = self.live_in(op, after, report);
        }
        after
    }

    fn jump(targets: &[bool], n: u16) -> bool {
        targets
            .len()
            .checked_sub(1 + n as usize)
            .and_then(|i| targets.get(i))
            .copied()
            .unwrap_or(true)
    }

    /// The scope pass's `if OpDistinctStore(__own_v, v) { free }` — machinery, no read.
    fn is_machinery(&self, cond: &Value) -> bool {
        matches!(cond.unspan(), Value::Call(op, _) if *op == self.distinct)
    }

    /// One statement the walk treats as a unit.
    fn stmt(&mut self, node: &Value, out: bool, report: bool) -> bool {
        if holds_jump(node) {
            return self.jump_live(node, out);
        }
        self.acc.clear();
        self.acc.resize(self.func.var_count(), (0, 0));
        classify_access(node, &self.cx, &mut self.acc);
        let (mut reads, mut writes) = (0u32, 0u32);
        for g in self.group {
            if let Some(&(r, w)) = self.acc.get(*g as usize) {
                reads += u32::from(r);
                writes += u32::from(w);
            }
        }
        writes += self.call_writes(node) + u32::from(self.writes_the_capture(node));
        if report
            && writes > 0
            && !out
            && self
                .within
                .is_none_or(|w| w.contains(&std::ptr::from_ref(node)))
        {
            let at = match (self.span, self.line) {
                (Some(p), Some(l)) if p.line != l => Some(Position {
                    file: p.file,
                    line: l,
                    pos: 0,
                }),
                (Some(p), _) => Some(p),
                (None, Some(l)) => Some(Position {
                    file: crate::lexer::no_file(),
                    line: l,
                    pos: 0,
                }),
                (None, None) => None,
            };
            self.lost.push(at);
        }
        // A statement that writes the copy and nothing else reads it only to write it: the
        // next pass of a loop (`for … { box_add(q, …) }`, `q.n += i`) observes nothing.
        if writes > 0 && self.writes_only_the_copy(node) {
            return out;
        }
        // A whole rebind of `v` to a fresh copy ends the old one, when nothing else views it.
        let kills = self.group.len() == 1
            && matches!(node.unspan(), Value::Set(to, rhs) if *to == self.v
                && place_root(rhs, self.data) != Some(self.v));
        reads > 0 || (out && !kills)
    }

    /// Liveness before a statement that jumps from inside an expression — a `for` header's
    /// `i = {… if done break …}`.  One that never names the copy is live where its successors
    /// are: after it, at each loop it breaks or continues, and nowhere past a `return`.  A jump
    /// to a loop of the statement itself (`"{[for d in ds { d.n }]}"`) stays inside it.  One that
    /// names the copy counts as a read: the walk cannot follow it, so it keeps every write before
    /// it quiet.
    fn jump_live(&self, node: &Value, out: bool) -> bool {
        /// `inner`: how many loops of the statement itself stand around `n`.
        fn leaves(walk: &PathLive, n: &Value, inner: u16) -> bool {
            let past = |targets: &[bool], k: u16| {
                k.checked_sub(inner)
                    .is_some_and(|k| PathLive::jump(targets, k))
            };
            let n = n.unspan();
            let here = match n {
                Value::Iter(..) | Value::Yield(_) => true,
                Value::Break(k) => past(&walk.breaks, *k),
                Value::Continue(k) => past(&walk.continues, *k),
                _ => false,
            };
            let inner = inner + u16::from(matches!(n, Value::Loop(_)));
            let mut live = here;
            n.for_each_child(&mut |c| live = live || leaves(walk, c, inner));
            live
        }
        out || mentions_any(node, self.group) || leaves(self, node, 0)
    }

    /// Does `node` act on the copy and on nothing else (`@FR-B-Copy`)?  A statement that writes
    /// it — an operator store or a call that answers nothing — whose every operator only reads
    /// or writes into the copy's own variable, whose every call is [`crate::effect_confined::effect_confined`] with
    /// each parameter it writes handed the copy, and which binds no other local: what it reads
    /// of the copy goes back into the copy.  A call whose answer is bound to another local
    /// qualifies too when that answer keeps nothing of the copy ([`answer_apart_from`]) and the
    /// copy is named only as the argument of such a call: `g = balustrade_quads(q, a, b)` in a
    /// loop writes `q` and reads it only to write it.  Any other shape answers no, so a read
    /// stays a read.
    #[expect(
        clippy::too_many_lines,
        reason = "one match over the IR node kinds a write can take"
    )]
    fn writes_only_the_copy(&mut self, node: &Value) -> bool {
        let data = self.data;
        let top = node.unspan();
        let outward = matches!(top, Value::Set(to, rhs) if !self.group.contains(to)
            && matches!(rhs.unspan(), Value::Call(d, _) if !data.def(*d).name().starts_with("Op")
                && *data.body(*d).code() != Value::Null));
        let top_quiet = outward
            || match top {
                Value::Call(d, _) if data.def(*d).name().starts_with("Op") => {
                    crate::pure_reuse::write_target(data.def(*d).name()).is_some()
                }
                Value::Call(d, _) => data.def(*d).returned == Type::Void,
                _ => false,
            };
        if !top_quiet {
            return false;
        }
        let (v, group) = (self.v, self.group);
        // A closure called in the statement may hold the copy only when what built it reached
        // the copy: a capture is a store into the closure's record.
        if outward
            && self.reach.is_none()
            && node.any_node(&mut |n| matches!(n, Value::CallRef(..)))
        {
            self.reach = Some(spread_taint(
                data,
                self.code,
                group.clone(),
                &mut self.params,
            ));
        }
        let reach = self.reach.as_ref();
        let (params, confined, answer_apart) = (
            &mut self.params,
            &mut *self.confined,
            &mut *self.answer_apart,
        );
        let in_copy = |a: &Value| {
            let roots = arg_roots(data, a);
            !roots.is_empty() && roots.iter().all(|r| *r == v)
        };
        let mut ok = true;
        // Bound elsewhere, the answer leaves the statement: the copy may be named only as an
        // argument the callee's answer keeps nothing of.
        let mut excused = 0usize;
        node.any_node(&mut |n| {
            if outward && std::ptr::eq(n, top) {
                return false;
            }
            match n {
                Value::Call(d, args) => {
                    let name = data.def(*d).name();
                    if name.starts_with("Op") || *data.body(*d).code() == Value::Null {
                        if let Some(t) = crate::pure_reuse::write_target(name) {
                            ok = args.get(t).is_some_and(in_copy);
                        } else {
                            ok = crate::pure_reuse::reads_only(name)
                                || crate::shared_call::pure_native(data, *d);
                        }
                    } else if crate::effect_confined::effect_confined(
                        data,
                        *d,
                        confined,
                        &mut Vec::new(),
                    ) {
                        let written = callee_written_params(data, *d, params, &mut Vec::new());
                        ok = args
                            .iter()
                            .enumerate()
                            .all(|(i, a)| !written.contains(&(i as u16)) || in_copy(a));
                        if ok && outward {
                            for (i, a) in args.iter().enumerate() {
                                let named = group_namings(a, group);
                                if named == 0 {
                                    continue;
                                }
                                let apart =
                                    *answer_apart.entry((*d, i as u16)).or_insert_with(|| {
                                        answer_apart_from(data, *d, i as u16, params)
                                    });
                                if in_copy(a) && apart {
                                    excused += named;
                                } else {
                                    ok = false;
                                }
                            }
                        }
                    } else {
                        ok = false;
                    }
                }
                Value::Set(to, _) => ok = group.contains(to),
                Value::CallRef(x, _) if outward => {
                    ok = reach.is_some_and(|r| !r.contains(x));
                }
                Value::CallRef(..)
                | Value::Yield(_)
                | Value::Parallel(_)
                | Value::Iter(..)
                | Value::Return(_)
                | Value::Break(_)
                | Value::Continue(_) => ok = false,
                _ => {}
            }
            !ok
        });
        ok && (!outward || group_namings(node, group) == excused)
    }

    /// Does the statement `node` change what the capture holds (`@FR-P-Cap-View`)?  An append, a
    /// clear or a store through it does, and so does a number given a new value from its own
    /// (`n += 1`), which is a bind.
    fn writes_the_capture(&self, node: &Value) -> bool {
        let Some(capture) = self.capture else {
            return false;
        };
        let own = |v: u16| v == self.v || v == capture;
        match node.unspan() {
            Value::Set(to, rhs) => own(*to) && rhs.reads_var(*to),
            Value::Call(op, args) => {
                crate::pure_reuse::text_write_target(self.data.def(*op).name())
                    .or_else(|| self.cx.writes.contains(op).then_some(0))
                    .and_then(|t| args.get(t))
                    .and_then(|a| place_root(a, self.data))
                    .is_some_and(own)
            }
            _ => false,
        }
    }

    /// The writes `node` makes through a CALL (`@FR-B-Copy`): the copy handed to a parameter the
    /// callee writes through (`q = out.quads; box_add(q, …)`) is written as surely as by a field
    /// store — [`classify_access`] counts the argument a read only.  Only the copy itself counts:
    /// the group is wide for READS, and a local whose bind merely mentions the copy — a link
    /// indexed by one of its fields (`b = &s.buffers[old.at]`), a plain bind of a part, which is
    /// a copy of its own — is not written into it.  A callee with no loft body, or a parameter
    /// it only reads, counts as no write: a write the walk misses is never reported.
    fn call_writes(&mut self, node: &Value) -> u32 {
        let (data, v) = (self.data, self.v);
        let params = &mut self.params;
        let mut writes = 0u32;
        node.walk(&mut |n| {
            if let Value::Call(callee, args) = n
                && !data.def(*callee).name().starts_with("Op")
                && !data.is_native_callee(*callee)
            {
                let written = callee_written_params(data, *callee, params, &mut Vec::new());
                for (i, arg) in args.iter().enumerate() {
                    if written.contains(&(i as u16)) && arg_roots(data, arg).contains(&v) {
                        writes += 1;
                    }
                }
            }
        });
        writes
    }
}

/// Does the local `v` hold a copy of its own of a place the program can still reach, so that a
/// write into it stays in the copy (`@FR-B-Copy`, `@FR-F-Ret`)?  A bind by a link (`e = &w`) names a
/// place as well, and keeps it in the local's type.
fn holds_a_reachable_copy(data: &Data, func: &Function, code: &Value, v: u16) -> bool {
    func.holds_a_copy(v)
        || is_value_struct_local(func.tp(v).base(), data)
        // @FR-O-Proxy asks copy: a borrow names the place itself.  A lint: nothing is released.
        || (func.tp(v).depend().is_empty() && binds_a_returned_place(data, func, code, v))
}

/// Is `v` bound somewhere by a copy of a place the program can still reach?
fn binds_a_returned_place(data: &Data, func: &Function, code: &Value, v: u16) -> bool {
    let mut found = false;
    code.walk(&mut |n| {
        if let Value::Set(to, rhs) = n
            && *to == v
            && copies_a_place(data, func, rhs, v)
        {
            found = true;
        }
    });
    found
}

/// A bind source that copies a place the program can still reach: another named local
/// (`w = u`, `(B-Copy)`), or a call that returns a projection of an argument the caller named
/// ([`copies_a_reachable_place`], `(F-Ret)`).  A link names the place and copies nothing (`a = &v`,
/// `@FR-B-Ref-Alias`).
fn copies_a_place(data: &Data, func: &Function, rhs: &Value, v: u16) -> bool {
    if func.names_a_place(v) {
        return false;
    }
    matches!(rhs.unspan(), Value::Var(x) if *x != v && !func.label(*x).starts_with('_') && !func.is_loop_step_view(*x))
        || copies_a_reachable_place(data, func, rhs)
}

/// Does struct `d` hold a `(Col-Group)` — two collections over one element type, several
/// routes to one record set?  A write through one member is read through another, which a
/// per-field view cannot see.
fn holds_a_group(data: &Data, d: u32) -> bool {
    let mut seen = HashSet::default();
    data.def(d).attributes().iter().any(|a| {
        let tp = a.typedef.base();
        matches!(
            tp,
            Type::Vector(..)
                | Type::Hash(..)
                | Type::Index(..)
                | Type::Sorted(..)
                | Type::Radix(..)
                | Type::Trie(..)
        ) && matches!(tp.content().base(), Type::Reference(e, _) if !seen.insert(*e))
    })
}

/// The walk behind [`report_lost_field_writes`]: each field of `v` written (with where) and
/// read, by its byte offset in `v`'s record, and whether `v` is used whole anywhere.
struct FieldUses<'a> {
    data: &'a Data,
    func: &'a Function,
    v: u16,
    /// `v` holds a copy of a place at this point of the walk: a write before the first copy
    /// bind, or after a fresh one, builds a value (a literal's fields) and loses nothing.
    copied: bool,
    projs: &'a HashSet<u32>,
    writes: &'a HashSet<u32>,
    copy_record: u32,
    /// `OpDatabase` — allocating `v`'s own record defines the copy; it reads nothing.
    database: u32,
    /// The nearest enclosing span and the statement line, where a write is reported.
    cur: Option<Position>,
    line: Option<u32>,
    written: Vec<(i32, Option<Position>)>,
    read: HashSet<i32>,
    whole: bool,
}

/// What a write destination reaches of `v`: `v` itself, or a chain through its field at a
/// byte offset.
#[derive(Clone, Copy)]
enum Reach {
    Whole,
    Field(i32),
}

/// The fields of parameter `v` that function `d_nr` writes, by their byte offset in its record;
/// `None` when the function uses `v` whole, so that anything may be written through it.
pub(crate) fn parameter_fields_written(data: &Data, d_nr: u32, v: u16) -> Option<HashSet<i32>> {
    let def_body = data.body(d_nr);
    let mut walk = FieldUses {
        data,
        func: &def_body.variables,
        v,
        copied: true,
        projs: &data.op_sets().projections,
        writes: &data.op_sets().write_first_arg,
        copy_record: data.def_nr("OpCopyRecord"),
        database: data.def_nr("OpDatabase"),
        cur: None,
        line: None,
        written: Vec::new(),
        read: HashSet::default(),
        whole: false,
    };
    walk.visit(&def_body.code);
    (!walk.whole).then(|| walk.written.into_iter().map(|(field, _)| field).collect())
}

impl FieldUses<'_> {
    /// What of `v` a write destination lands in, `None` when it is not `v`'s.
    fn base_field(&self, node: &Value) -> Option<Reach> {
        match node.unspan() {
            Value::Var(x) if *x == self.v => Some(Reach::Whole),
            Value::Call(op, args) if self.projs.contains(op) && args.len() >= 2 => {
                match self.base_field(&args[0])? {
                    Reach::Whole => match args[1].unspan() {
                        Value::Int(k) => Some(Reach::Field(*k)),
                        _ => None,
                    },
                    field @ Reach::Field(_) => Some(field),
                }
            }
            _ => None,
        }
    }

    /// The index arguments along a destination chain, which are ordinary reads.
    fn visit_chain_args(&mut self, node: &Value) {
        if let Value::Call(op, args) = node.unspan()
            && self.projs.contains(op)
            && !args.is_empty()
        {
            self.visit_chain_args(&args[0]);
            for a in &args[1..] {
                self.visit(a);
            }
        }
    }

    /// Where the write being visited sits: its statement's line, with the enclosing span's
    /// column when that span is on the same line.
    fn here(&self) -> Option<Position> {
        match (&self.cur, self.line) {
            (Some(p), Some(l)) if p.line != l => Some(Position {
                file: p.file,
                line: l,
                pos: 0,
            }),
            (Some(p), _) => Some(*p),
            (None, Some(l)) => Some(Position {
                file: crate::lexer::no_file(),
                line: l,
                pos: 0,
            }),
            (None, None) => None,
        }
    }

    fn write_at(&mut self, dest: &Value, setter_field: Option<&Value>) -> bool {
        match self.base_field(dest) {
            Some(Reach::Field(k)) => {
                self.visit_chain_args(dest);
                if self.copied {
                    self.written.push((k, self.here()));
                }
                true
            }
            Some(Reach::Whole) => {
                if self.copied
                    && let Some(Value::Int(k)) = setter_field.map(Value::unspan)
                {
                    self.written.push((*k, self.here()));
                }
                // A fill or bulk write of `v` itself defines the copy; it reads nothing.
                true
            }
            None => false,
        }
    }

    fn visit(&mut self, node: &Value) {
        match node {
            Value::Span(b) => {
                let saved = self.cur.replace(b.0);
                self.visit(&b.1);
                self.cur = saved;
                return;
            }
            Value::Var(x) if *x == self.v => {
                self.whole = true;
                return;
            }
            Value::Line(l) => {
                self.line = Some(*l);
                return;
            }
            Value::Set(to, rhs) if *to == self.v => {
                self.visit(rhs);
                // A bind the scope pass materialised copies whatever its right side's shape
                // (`v = f.vars[0]!` is a null-checked block) — `Function::holds_a_copy`.
                self.copied = copies_a_place(self.data, self.func, rhs, self.v)
                    || self.func.is_materialised(self.v);
                return;
            }
            Value::Call(op, _) if releases_first_arg(self.data, *op) => return,
            Value::Call(op, args)
                if *op == self.database
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == self.v) =>
            {
                return;
            }
            Value::Call(op, args) if *op == self.copy_record && args.len() >= 2 => {
                self.visit(&args[0]);
                if matches!(args[1].unspan(), Value::Var(x) if *x == self.v) {
                    // A value struct's copy fill (`m = w.vp`): `v` holds the copy from here.
                    self.copied = true;
                } else if !self.write_at(&args[1], None) {
                    self.visit(&args[1]);
                }
                for a in &args[2..] {
                    self.visit(a);
                }
                return;
            }
            Value::Call(op, args) if self.writes.contains(op) && !args.is_empty() => {
                let setter = is_setter(*op, self.data);
                if self.write_at(&args[0], if setter { args.get(1) } else { None }) {
                    let skip = usize::from(
                        setter && matches!(self.base_field(&args[0]), Some(Reach::Whole)),
                    );
                    for a in &args[1 + skip..] {
                        self.visit(a);
                    }
                } else {
                    for a in args {
                        self.visit(a);
                    }
                }
                return;
            }
            // A read of one of `v`'s fields: a getter or a projection applied to `v`.
            Value::Call(op, args)
                if args.len() >= 2
                    && matches!(args[0].unspan(), Value::Var(x) if *x == self.v)
                    && (self.projs.contains(op)
                        || self.data.def(*op).name().starts_with("OpGet")) =>
            {
                if let Value::Int(k) = args[1].unspan() {
                    self.read.insert(*k);
                } else {
                    self.whole = true;
                }
                for a in &args[1..] {
                    self.visit(a);
                }
                return;
            }
            _ => {}
        }
        node.for_each_child(&mut |c| self.visit(c));
    }
}

/// Where one straight-line sequence has already handed a variable's value to an owner:
/// source var → the position of that hand-off. A second entry for the same var is the defect.
type Handoffs = HashMap<u16, Position>;

/// The walk behind [`warn_double_move`]. Carries the position breadcrumb and the findings;
/// the per-sequence pending set travels as an argument, because a conditional subtree gets
/// its own and must not write back into its parent's.
struct DoubleMove<'a> {
    data: &'a Data,
    func: &'a Function,
    copy_d: u32,
    /// The nearest enclosing span/line, the location a hand-off is reported at.
    cur: Option<Position>,
    /// `(source var, first hand-off, second hand-off)`, one per var per sequence.
    found: Vec<(u16, Position, Position)>,
    /// PROJECTION hand-offs still pending, by ROOT variable: a member of the root was copied into
    /// a container at each position, and the root still owns that member.  One map for the whole
    /// function, not one per arm: a copy made inside an arm or a loop body stays pending past that
    /// subtree, because the root's release — its scope end, a rebind, a `return` — usually lies
    /// outside it.  That is also why a subtree's writes retire a pending root before it is scanned.
    proj: HashMap<u16, Vec<Position>>,
    /// `(root var, copy position)` for every projection hand-off whose root's release became
    /// certain while it was still pending.
    proj_found: Vec<(u16, Position)>,
    /// `(parameter, return position)` for every `return` of a parameter's MEMBER: the caller
    /// still owns that member through the argument it passed, and the caller's copy of the
    /// result is a second owner.
    ret_found: Vec<(u16, Position)>,
    /// Whether the function's result has a release to run — a returned member doubles a
    /// release only when there is one.
    ret_cascades: bool,
    /// Every variable this function emits a drop of, by place root — see [`drop_targets`].
    released: HashSet<u16>,
    /// The function's hidden return-buffer ARGUMENTS: a local promoted to the caller's buffer is an
    /// argument in the variable table, but the record it holds goes on to the caller, who releases
    /// it — so it is a root like any local, unlike a parameter the caller already owns.
    ret_bufs: HashSet<u16>,
}

impl DoubleMove<'_> {
    /// Walk a subtree that is CERTAIN to run, given what `st` has already been handed off.
    fn scan(&mut self, node: &Value, st: &mut Handoffs) {
        if let Some(p) = node.span_pos() {
            self.cur = Some(*p);
        } else if let Value::Line(n) = node {
            // A bare line marker is the coarse fallback, exactly as the copy notice uses it:
            // an empty `file` means "borrow the definition's own file" (filled in by the
            // caller: the pairing, the other way round, put a line in the wrong file).
            self.cur = Some(Position {
                file: crate::lexer::no_file(),
                line: *n,
                pos: 0,
            });
        }
        match node.unspan() {
            // A branch is the whole reason this is a walk and not a `walk`. Two hand-offs in
            // opposite arms release the value ONCE however the branch goes, so they must not
            // pair — each arm therefore scans with a FRESH set, and hand-offs inside an arm
            // never reach the parent's. What the parent must still learn from the subtree is
            // every variable it ASSIGNS: a conditional reassignment gives the variable a new
            // value on one path, so a pending hand-off from before it is no longer certainly
            // the same resource, and pairing it with a later one would be a false positive.
            Value::If(cond, then, els) => {
                self.scan(cond, st);
                for arm in [then.as_ref(), els.as_ref()] {
                    kill_assigned(arm, st);
                    // A member written on one path only is not certainly the member the
                    // container copied, so a pending projection over it retires — silent is the
                    // sound answer for a tier that gates.
                    self.retire_written_roots(arm);
                    self.scan(arm, &mut Handoffs::default());
                }
            }
            // A tuple collected whole into an element is ONE hand-off of the tuple, not a copy
            // of each member beside an owner that keeps it.
            Value::Block(b)
                if b.name == "tuple_member_move" && matches!(b.result.base(), Type::Void) =>
            {
                if let Some(t) = crate::lease::moved_tuple(node) {
                    self.record_source(t, st);
                }
            }
            // A loop body is certain relative to ITSELF (two hand-offs inside one iteration
            // are two releases) but not relative to the code around it, so it is scanned the
            // same way an arm is. The iteration count is what stays invisible: ONE hand-off
            // in a body that runs twice is a real double release this lint cannot see, and
            // that false negative is the documented boundary.
            Value::Loop(_) | Value::Iter(..) | Value::Parallel(_) => {
                kill_assigned(node, st);
                self.retire_written_roots(node);
                self.scan_children_isolated(node);
            }
            // Nothing after a terminator runs, so the pending set cannot pair across it.  A
            // pending projection is reported here: the root leaves the frame with its member
            // still in it, whichever of the two goes back to the caller.
            Value::Return(v) => {
                self.scan(v, st);
                // A parameter's MEMBER returned.  The callee copies
                // nothing: the caller copies the view it is handed (`(O-Move)`), while its
                // argument still owns the member.  A WHOLE parameter returned is a plain value,
                // which is a release to get right rather than to warn about (heap.md § Standalone
                // right, encapsulated warned).
                if self.ret_cascades
                    && let Some(root) = projection_root(v, self.data)
                    && self.is_caller_owned(root)
                    && let Some(at) = self.cur
                {
                    self.ret_found.push((root, at));
                }
                st.clear();
                self.report_all_projections();
            }
            Value::Break(_) | Value::Continue(_) => st.clear(),
            // A reassignment replaces the value, so what was handed off is no longer what
            // this variable holds — `s1 = S{h:c}; c = mk(); s2 = S{h:c}` moves two distinct
            // resources into two containers and is correct.
            //
            // A plain whole-value copy `t = s` is itself a hand-off (the copy owns the
            // resource, `scopes::copy_moves_drop_from`), so `t = s; u = s` is the same
            // double release as two containers built from one droppable.
            Value::Set(v, rhs) => {
                // A pending projection's root REBOUND: decided before the value is scanned, so
                // nothing inside it can retire the copy first.  A rebind of a root that owns its
                // record releases the record it displaces, member and all (`@FR-B-Disturb`) — the double
                // is certain, so report.  A self-assignment is a no-op and leaves the copy pending.
                // A view root releases nothing, and a value that reads the root has its displaced
                // release decided by identity at run time, so both retire: silent is sound here.
                if self.proj.contains_key(v) && !matches!(rhs.unspan(), Value::Var(src) if src == v)
                {
                    // @FR-O-Proxy asks oracle — whether the rebind releases the record it
                    // displaces; it decides a report and drives no emission.
                    if self.func.proxy_says_owned(*v)
                        && !self.func.is_skip_free(*v)
                        && !rhs.reads_var(*v)
                    {
                        self.report_projection(*v);
                    } else {
                        self.proj.remove(v);
                    }
                }
                self.scan(rhs, st);
                if let Value::Var(src) = rhs.unspan()
                    && crate::scopes::copy_moves_drop_from(self.func, self.data, *v, *src, false)
                        == Some(*src)
                {
                    self.record_source(*src, st);
                }
                st.remove(v);
            }
            Value::Call(d, args)
                if let Some(copy) = crate::scopes::record_copy(*d, args, self.data) =>
            {
                for a in args {
                    self.scan(a, st);
                }
                self.projection_event(copy);
                self.record(copy, st);
            }
            // Everything else — a `Block`/`Insert` statement sequence, an ordinary call, an
            // operand — runs straight through, so its children share the caller's set and
            // are visited in evaluation order.
            _ => {
                self.retire_call_writes(node);
                self.scan_children(node, st);
            }
        }
    }

    /// Recurse into every child in evaluation order, sharing the caller's pending set.
    fn scan_children(&mut self, node: &Value, st: &mut Handoffs) {
        node.for_each_child(&mut |c| self.scan(c, st));
    }

    /// Recurse into every child, each with its OWN pending set — the shape a branch, a loop
    /// body and a parallel arm share: certain within itself, not with what surrounds it.
    fn scan_children_isolated(&mut self, node: &Value) {
        node.for_each_child(&mut |c| self.scan(c, &mut Handoffs::default()));
    }

    /// A copy that touches a pending projection's ROOT.  A copy INTO a place rooted at the root
    /// overwrites a member, and an overwritten member is not released (`(H-Drop-Not)`), so the
    /// root's pending copies retire.  A displaced snapshot of the root
    /// (`OpCopyRecord(root, __disp_N)`), where one appears in the IR this walks, releases the
    /// root's record, member and all, so its pending copies are reported.  The ordinary rebind is
    /// not that snapshot here: measured with a trace, this pass sees a rebuild as `Set(root, …)`,
    /// which the `Set` arm decides.
    fn projection_event(&mut self, [source, dest, _]: [&Value; 3]) {
        if self.proj.is_empty() {
            return;
        }
        if let (Value::Var(src), Value::Var(dst)) = (source.unspan(), dest.unspan())
            && (*dst as usize) < self.func.count() as usize
            && self.func.label(*dst).starts_with("__disp_")
        {
            self.report_projection(*src);
            return;
        }
        if let Some(root) = place_root(dest, self.data) {
            self.proj.remove(&root);
        }
    }

    /// Report every pending copy of `root`: its release is certain now.
    fn report_projection(&mut self, root: u16) {
        if let Some(ats) = self.proj.remove(&root) {
            for at in ats {
                self.proj_found.push((root, at));
            }
        }
    }

    /// Report every pending projection hand-off — a `return`, or the end of the body.
    fn report_all_projections(&mut self) {
        for (root, ats) in std::mem::take(&mut self.proj) {
            for at in ats {
                self.proj_found.push((root, at));
            }
        }
    }

    /// A record the CALLER owns: a genuine PARAMETER, or a local that holds the caller's record on
    /// every path (`Function::holds_caller_record`).  The hidden return-buffer argument is
    /// not one — it is a local promoted to the caller's buffer, and its record goes on to the
    /// caller — and neither is a capture, which is the closure's, or a compiler temp.
    fn is_caller_owned(&self, v: u16) -> bool {
        (v as usize) < self.func.count() as usize
            && ((self.func.is_argument(v) && !self.ret_bufs.contains(&v))
                || self.func.holds_caller_record(v))
            && !self.func.is_captured(v)
            && !self.func.label(v).starts_with('_')
            && !self.func.written_name(v).contains('#')
    }

    /// Is a member of `root` released by something other than the container it is copied into?
    ///
    /// Only then does the copy double a release.  The CALLER releases what a caller-owned root
    /// holds, and a root promoted to the return buffer goes on to the caller too.  Any other root
    /// releases its members only where this function emits a drop of it: a copy off a parameter
    /// stops its destination, so a local written through after that copy holds a resource nothing
    /// but the container releases.  A view releases nothing itself; its members go wherever its
    /// base's go.
    fn member_released_elsewhere(&self, root: u16, depth: u8) -> bool {
        if self.is_caller_owned(root)
            || self.ret_bufs.contains(&root)
            || self.released.contains(&root)
        {
            return true;
        }
        depth < 8
            && (root as usize) < self.func.count() as usize
            && self
                .func
                .tp(root)
                .depend()
                .into_iter()
                .any(|base| base != root && self.member_released_elsewhere(base, depth + 1))
    }

    /// Retire the pending projections whose root a SUBTREE writes (a conditional arm, a loop
    /// body): the member may not be the one the container copied by the time the root goes.
    fn retire_written_roots(&mut self, node: &Value) {
        if self.proj.is_empty() {
            return;
        }
        let (data, copy_d) = (self.data, self.copy_d);
        let mut written = HashSet::default();
        node.walk(&mut |n| {
            written_roots(n, copy_d, data, &mut written);
            if let Value::Set(v, _) = n.unspan() {
                written.insert(*v);
            }
        });
        self.proj.retain(|r, _| !written.contains(r));
    }

    /// Retire the pending projections whose root THIS node writes (not its children).
    fn retire_call_writes(&mut self, node: &Value) {
        if self.proj.is_empty() {
            return;
        }
        let mut written = HashSet::default();
        written_roots(node, self.copy_d, self.data, &mut written);
        self.proj.retain(|r, _| !written.contains(r));
    }

    /// `@FR-F-ParamTuple` — the parameter a tuple shadow (`__tp_<name>`) VIEWS, else `root`.
    /// A body that only reads its by-value tuple parameter keeps the caller's members behind
    /// the shadow (the alias seed: each heap member depends on the parameter), so a member
    /// copied off it is a member of the parameter, and the caller still releases it.
    fn viewed_tuple_parameter(&self, root: u16) -> u16 {
        fn views(tp: &Type, on: u16) -> bool {
            match tp.base() {
                Type::Tuple(ms) => ms.iter().any(|m| views(m, on)),
                b => b.depend().contains(&on),
            }
        }
        if (root as usize) >= self.func.count() as usize
            || !self.func.label(root).starts_with("__tp_")
        {
            return root;
        }
        let param = self.func.promoted_from(root);
        if param != u16::MAX && self.func.is_argument(param) && views(self.func.tp(root), param) {
            param
        } else {
            root
        }
    }

    /// Record one `OpCopyRecord` that hands its source's ownership away, and report the
    /// SECOND such hand-off of the same variable.
    fn record(&mut self, [source, dest, tp]: [&Value; 3], st: &mut Handoffs) {
        // A MEMBER of a container the frame still holds, copied into
        // another container: the source container keeps owning that member and its cascade
        // releases it, while the destination releases its copy, so the FIRST copy is already the
        // double.  Pending until the root's release is certain, or retired if the member is
        // overwritten first.  A PARAMETER is the same double one frame out (family 2): the
        // caller keeps owning what it passed, whether the copy takes a member of it or all of
        // it.  A capture's member is the closure's, so it is not this frame's to report.  Only a
        // copy that carries a release counts — a container that owns a droppable somewhere
        // takes its plain members through the same copy.
        let whole_parameter = match source.unspan() {
            Value::Var(p) if self.is_caller_owned(*p) => Some(*p),
            _ => None,
        };
        if let Some(root) = projection_root(source, self.data)
            .map(|r| self.viewed_tuple_parameter(r))
            .or(whole_parameter)
            && (crate::scopes::copy_hands_off(dest, self.func, self.data)
                || crate::scopes::appends_to_element(dest, self.func, self.data))
            && (root as usize) < self.func.count() as usize
            && !self.func.is_captured(root)
            && !self.func.label(root).starts_with('_')
            && !self.func.written_name(root).contains('#')
            && copied_record_releases(self.data, tp)
            && self.member_released_elsewhere(root, 0)
        {
            if let Some(at) = self.cur {
                self.proj.entry(root).or_default().push(at);
            }
            return;
        }
        // The exact predicate the drop suppression uses (`scopes::collect_drop_transferred`),
        // so the lint and the mechanism cannot drift: a hand-off is what makes the source
        // stop dropping, and this asks the same question of the same node.
        // A whole-value copy into a compiler buffer (a materialised branch arm, a return
        // buffer) moves the drop the way `t = s` does — the same arm the collector reads.
        if let (Value::Var(src), Value::Var(dst)) = (source.unspan(), dest.unspan())
            && self.func.label(*dst).starts_with("__ref")
            && crate::scopes::copy_moves_drop_from(self.func, self.data, *dst, *src, true)
                == Some(*src)
        {
            self.record_source(*src, st);
            return;
        }
        let moved = matches!(tp.unspan(), Value::Int(tp) if tp & 0x8000 != 0);
        if !moved
            && !crate::scopes::copy_hands_off(dest, self.func, self.data)
            && !crate::scopes::appends_to_element(dest, self.func, self.data)
        {
            return;
        }
        let Some(src) = crate::scopes::drop_bearing_source(source, self.func) else {
            return;
        };
        self.record_source(src, st);
    }

    /// Record a hand-off of `src`, and report the SECOND one of the same variable.
    fn record_source(&mut self, src: u16, st: &mut Handoffs) {
        // Only a variable the AUTHOR wrote can be acted on. A compiler temp handed off twice
        // (`__lift_N`, `__ref_N`, `_elm_N`) is either impossible or our own bug, and either
        // way names nothing the reader can edit.
        if self.func.label(src).starts_with('_') || self.func.written_name(src).contains('#') {
            return;
        }
        let Some(at) = self.cur else { return };
        if let Some(first) = st.get(&src) {
            self.found.push((src, *first, at));
            // Drop the pending entry so a third hand-off reports once more against the
            // second, rather than N-1 times against the first.
            st.insert(src, self.found.last().expect("just pushed").2);
        } else {
            st.insert(src, at);
        }
    }
}

/// The root variable of a PROJECTION — a field, element or tuple-member read (`s.h`, `v[i].h`,
/// `t.0`) at any depth — or `None` for a bare variable or anything else.
pub(crate) fn projection_root(node: &Value, data: &Data) -> Option<u16> {
    match node.unspan() {
        Value::TupleGet(base, _) => Some(*base),
        // A field of an open instance (`t.src` with `t: Src<T>`): the read an instance lowers.
        Value::Block(bl) if bl.name == crate::data::TV_FIELD => {
            place_root(bl.operators.last()?, data)
        }
        Value::Call(d, args) => {
            let name = data.def(*d).name();
            if name.starts_with("OpGet") || matches!(name, "OpVectorRef" | "OpVectorRefNullable") {
                place_root(args.first()?, data)
            } else if matches!(name, "OpStep" | "OpStepKey") {
                place_root(args.get(1)?, data)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Every variable whose record this function RELEASES somewhere: the place root of each drop
/// call's target (`t_1S_OpDropAll(s)`, `t_1H_OpDrop(tt.0)`).  The lint runs after the scope pass
/// has placed every drop, so it reads that decision here instead of deciding it again.
fn drop_targets(data: &Data, code: &Value) -> HashSet<u16> {
    let mut out = HashSet::default();
    code.walk(&mut |n| {
        if let Value::Call(d, args) = n
            && data.is_drop_function(*d)
            && let Some(root) = args.first().and_then(|a| place_root(a, data))
        {
            out.insert(root);
        }
    });
    out
}

/// Does an `OpCopyRecord` copy a record that has a release to run?
///
/// Its type argument names the copied record's type beside two flag bits, which
/// [`crate::keys::COPY_TP_MASK`] strips.  A release exists exactly when that type has a cascade
/// or a hook of its own ([`Data::drop_cascade_nr`]).  The destination is no proof of it: a
/// container that owns a droppable in one field takes a plain record into another through the
/// same copy.  A type with `OpCopy` and no release is admitted too: its copy owes the hook
/// (`@FR-H-Copy-Lease`, loft#2442), though it has nothing to release.
fn copied_record_releases(data: &Data, tp: &Value) -> bool {
    let Value::Int(tp) = tp.unspan() else {
        return false;
    };
    let Ok(known) = u16::try_from(*tp & i32::from(crate::keys::COPY_TP_MASK)) else {
        return false;
    };
    known != u16::MAX
        && (0..data.definitions()).any(|d| {
            data.def(d).known_type == known
                && (data.drop_cascade_nr(d) != u32::MAX
                    || crate::lease::copy_cascade_nr(data, d) != u32::MAX)
        })
}

/// The root variable of a PLACE: the variable itself, or a projection's root.
pub(crate) fn place_root(node: &Value, data: &Data) -> Option<u16> {
    match node.unspan() {
        Value::Var(v) => Some(*v),
        _ => projection_root(node, data),
    }
}

/// The roots ONE node writes: a copy's destination place, the target of a setter, append,
/// insert, remove, clear or in-place build, and every bare variable handed to a user call,
/// whose body may write through it.
fn written_roots(node: &Value, copy_d: u32, data: &Data, out: &mut HashSet<u16>) {
    match node.unspan() {
        // A release writes nothing into its argument: see [`releases_first_arg`].
        Value::Call(d, _) if releases_first_arg(data, *d) => {}
        Value::Call(d, args) => {
            let name = data.def(*d).name();
            let place = if *d == copy_d {
                args.get(1)
            } else if name.starts_with("OpSet")
                || name.starts_with("OpAppend")
                || name.starts_with("OpInsert")
                || name.starts_with("OpRemove")
                || name.starts_with("OpClear")
                || name == "OpDatabase"
            {
                args.first()
            } else {
                None
            };
            if let Some(root) = place.and_then(|p| place_root(p, data)) {
                out.insert(root);
            }
            if !name.starts_with("Op") {
                for a in args {
                    if let Value::Var(x) = a.unspan() {
                        out.insert(*x);
                    }
                }
            }
        }
        Value::CallRef(_, args) => {
            for a in args {
                if let Value::Var(x) = a.unspan() {
                    out.insert(*x);
                }
            }
        }
        _ => {}
    }
}

/// Every variable a subtree ASSIGNS. A conditional assignment must retire the parent's
/// pending hand-off for that variable — see the `If` arm of [`DoubleMove::scan`].
fn kill_assigned(node: &Value, st: &mut Handoffs) {
    if st.is_empty() {
        return;
    }
    node.walk(&mut |n| {
        if let Value::Set(v, _) = n {
            st.remove(v);
        }
    });
}

/// @PLN139 stage G — the DOUBLE-MOVE lint (`LOFT_NO_DOUBLE_MOVE` opts out).
///
/// @PLN139 made a copy into a container a MOVE: the container owns the value now and its
/// death releases it. That made a shape that used to LEAK into a
/// double close. `c = mk(); s1 = S { h: c }; s2 = S { h: c }` hands one resource to two
/// owners, and both release it. Rust prevents this with move checking, which loft does not
/// have, so the hazard is caught by a diagnostic instead of by the type system.
///
/// `warning`, not `advice`, per the two-tier rule: ignoring it produces a wrong result.
/// A warning gates a library's CI, so the lint is deliberately an UNDER-approximation — it
/// fires only where both hand-offs are certain to run:
///
/// - opposite arms of an `if` release the value once however the branch goes → silent;
/// - a reassignment between the two hand-offs makes them two distinct resources → silent,
///   and a reassignment on only ONE path retires the pending hand-off for the same reason;
/// - a terminator between them means the second never runs → silent.
///
/// The boundary it cannot see is the iteration count: one hand-off inside a loop body that
/// runs twice is a real double release with one static node behind it. So is a hand-off on
/// only one branch, which LEAKS rather than double-releasing. Both need the control-flow
/// graph loft does not build, and both are false NEGATIVES — the safe direction for a tier
/// that gates. Runs POST-`scopes::check`, from `main`, beside [`warn_dead_stores`].
#[expect(clippy::too_many_lines, reason = "inherited")]
pub fn warn_double_move(
    data: &Data,
    diags: &mut crate::diagnostics::Diagnostics,
    fallback_file: &str,
) {
    if !crate::keys::double_move_enabled() {
        return;
    }
    let copy_d = data.def_nr("OpCopyRecord");
    if copy_d == u32::MAX {
        return;
    }
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) {
            continue;
        }
        crate::data::checkpoint_def("lints/double-move", data, d_nr);
        // The file must come from the DEFINITION, not the entry file: this is a warning, and
        // a warning gates a library's CI, so a dependency's line number paired with the
        // consumer's path would fail a consumer on a line it cannot see.
        let def_file = if def.position.file.is_empty() {
            fallback_file
        } else {
            def.position.file.as_str()
        };
        let mut cx = DoubleMove {
            data,
            func: &def_body.variables,
            copy_d,
            cur: None,
            found: Vec::new(),
            proj: HashMap::default(),
            proj_found: Vec::new(),
            ret_found: Vec::new(),
            released: drop_targets(data, &def_body.code),
            ret_cascades: def
                .returned
                .base()
                .heap_def_nr()
                .is_some_and(|t| data.drop_cascade_nr(t) != u32::MAX),
            ret_bufs: (0..def_body.variables.count())
                .filter(|&v| {
                    def_body.variables.is_argument(v)
                        && def
                            .attributes
                            .iter()
                            .any(|a| a.hidden && a.name == def_body.variables.name(v))
                })
                .collect(),
        };
        cx.scan(&def_body.code, &mut Handoffs::default());
        // Whatever is still pending at the end of the body is released by its root's scope exit.
        cx.report_all_projections();
        for (src, first, at) in std::mem::take(&mut cx.found) {
            let name = def_body.variables.shown_name(src);
            let ty = data.display_type_name(def_body.variables.tp(src));
            let file = if at.file.is_empty() {
                def_file
            } else {
                at.file.as_str()
            };
            // Name the FACT, not the cure — the cure is `--explain`'s job. Both positions
            // matter to the reader: the second is where the defect is written, the first is
            // the owner they have forgotten about. Naming a line the caret already points at
            // reads as a second site that is not there, so the same-line case drops it.
            let earlier = if first.line == at.line {
                "earlier on this line".to_string()
            } else {
                format!("at line {}", first.line)
            };
            let msg = format!(
                "`{name}` is handed to a second owner here — a container or a copy already \
                 took ownership of it {earlier}, and each owner releases what it owns, so \
                 this one {ty} value is released TWICE"
            );
            diags.add_at_coded(
                crate::diagnostics::Level::Warning,
                Some("double-move"),
                &msg,
                file,
                at.line,
                at.pos,
            );
            // Both ways out are Conditional, and that is the honest tier: the diagnostic
            // proves one value reaches two owners, not which of the two the author meant.
            diags.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!("build a second {ty} for the second container"),
                condition: Some(format!(
                    "the two containers are meant to hold separate values — `{name}` holds one"
                )),
                edit: None,
                concept: "move",
                concept_ref: "@F106",
            });
            diags.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "give the value to one container only".to_string(),
                condition: Some(format!(
                    "the containers are meant to SHARE — then only one may own `{name}`, and \
                     the other must read it from that one"
                )),
                edit: None,
                concept: "move",
                concept_ref: "@F106",
            });
        }
        // A member of a container copied into another container.
        for (root, at) in std::mem::take(&mut cx.proj_found) {
            let name = def_body.variables.shown_name(root);
            let file = if at.file.is_empty() {
                def_file
            } else {
                at.file.as_str()
            };
            if cx.is_caller_owned(root) {
                report_caller_owned_copy(
                    diags,
                    name,
                    def_body.variables.is_argument(root),
                    file,
                    &at,
                );
                continue;
            }
            let msg = format!(
                "a member of `{name}` is copied into a container here, and `{name}` still owns \
                 that member and releases it when `{name}` goes — each owner releases what it \
                 owns, so this value is released TWICE"
            );
            diags.add_at_coded(
                crate::diagnostics::Level::Warning,
                Some("double-move"),
                &msg,
                file,
                at.line,
                at.pos,
            );
            diags.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!("read the member from `{name}` instead of copying it"),
                condition: Some(format!(
                    "the container only needs to see the value `{name}` holds"
                )),
                edit: None,
                concept: "move",
                concept_ref: "@F106",
            });
            diags.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!("overwrite the member in `{name}` after the copy"),
                condition: Some(format!(
                    "`{name}` is done with the value — an overwritten member is not released, \
                     so the container becomes its only owner"
                )),
                edit: None,
                concept: "move",
                concept_ref: "@F106",
            });
        }
        // A parameter's member returned (value-returning only;
        // `@FR-B-RefType-Return` returns a view of the caller's place with no second owner).
        if !def.returned_ref {
            for (root, at) in std::mem::take(&mut cx.ret_found) {
                let file = if at.file.is_empty() {
                    def_file
                } else {
                    at.file.as_str()
                };
                report_returned_parameter_member(
                    diags,
                    def_body.variables.shown_name(root),
                    def_body.variables.is_argument(root),
                    file,
                    &at,
                );
            }
        }
    }
}

/// The report for a PARAMETER, or a member of one, copied into a container: the caller still owns what it passed, and the container owns a copy.
fn report_caller_owned_copy(
    diags: &mut crate::diagnostics::Diagnostics,
    name: &str,
    parameter: bool,
    file: &str,
    at: &Position,
) {
    let whose = if parameter {
        format!("`{name}` is a parameter")
    } else {
        format!("`{name}` holds its caller's record, copied off a parameter")
    };
    let msg = format!(
        "{whose}, so the caller still owns what `{name}` holds and releases it, and this \
         container releases its copy too — each owner releases what it owns, so this value is \
         released TWICE"
    );
    diags.add_at_coded(
        crate::diagnostics::Level::Warning,
        Some("double-move"),
        &msg,
        file,
        at.line,
        at.pos,
    );
    diags.fix_last(crate::diagnostics::Fix {
        kind: crate::diagnostics::FixKind::Conditional,
        title: "build a new value for the container".to_string(),
        condition: Some("the container is meant to hold a resource of its own".to_string()),
        edit: None,
        concept: "move",
        concept_ref: "@F106",
    });
    diags.fix_last(crate::diagnostics::Fix {
        kind: crate::diagnostics::FixKind::Conditional,
        title: "let the caller build the container from its own value".to_string(),
        condition: Some(
            "the caller is meant to hand its resource over — only its owner can give it away"
                .to_string(),
        ),
        edit: None,
        concept: "move",
        concept_ref: "@F106",
    });
}

/// The report for a `return` of a PARAMETER's member: the caller
/// still owns the member through its argument, and the caller's copy of the result owns it too.
fn report_returned_parameter_member(
    diags: &mut crate::diagnostics::Diagnostics,
    name: &str,
    parameter: bool,
    file: &str,
    at: &Position,
) {
    let whose = if parameter {
        format!("the parameter `{name}`")
    } else {
        format!("`{name}`, which holds its caller's record,")
    };
    let msg = format!(
        "a member of {whose} is returned here — the caller still owns that member through the \
         argument it passed, and the caller's copy of the result releases it too, so this value \
         is released TWICE"
    );
    diags.add_at_coded(
        crate::diagnostics::Level::Warning,
        Some("double-move"),
        &msg,
        file,
        at.line,
        at.pos,
    );
    diags.fix_last(crate::diagnostics::Fix {
        kind: crate::diagnostics::FixKind::Conditional,
        title: "return a new value".to_string(),
        condition: Some("the result is meant to be a resource of its own".to_string()),
        edit: None,
        concept: "move",
        concept_ref: "@F106",
    });
    diags.fix_last(crate::diagnostics::Fix {
        kind: crate::diagnostics::FixKind::Conditional,
        title: format!("let the caller read the member where it lives, in `{name}`'s argument"),
        condition: Some("the caller only needs to see the value".to_string()),
        edit: None,
        concept: "move",
        concept_ref: "@F106",
    });
}

/// @PLN102 arc C step 4 — the FOLD lint (C5.2).  For every `#superseded "Y"` symbol X in loft's
/// OWN code — the stdlib (`STD_SOURCE`, so loft's `make ci` enforces its stdlib folds) or the entry
/// project (`MAIN_SOURCE`, a library author's own lib / a user's program); a third-party dependency
/// (source `2..`) is excluded, since a consumer cannot fix its fold: (a) the successor `Y` must
/// RESOLVE — an unresolvable successor is a hard
/// `Level::Error`, so a *dangling* steer never ships; (b) X's body must CALL `Y` — X is a shim over
/// the successor, not independent code — else an advisory `Level::Warning` (promote to a hard
/// `make ci` check once the surface is clean).  Every steer thus ships with its fold, or the lint
/// fires.  INERT until a symbol is actually marked `#superseded`, so the suite is byte-identical.
/// Populates `diags`; the caller renders them with the other diagnostics.
/// @PLN24 arc B / @PLN128 arc C — refuse a `#c` binding whose shape exceeds the
/// arity the CONTRACT covers, on both backends.
///
/// Arc B calls C for real, so this is no longer "the interpreter cannot do it";
/// it is the narrow residue. A shape that works on one backend and silently
/// misbehaves on the other is the divergence class the ship gate exists to
/// catch — before arc B, `strlen("hello")` compiled under `--interpret` and
/// answered **7562** — so anything not covered is refused loudly instead.
///
/// **Arc C made this ONE contract.** It used to run on the interpreter only, so
/// an over-ceiling binding compiled and ran under `--native` and failed only
/// when something interpreted it. That made `#c` two languages, and put the
/// failure on a downstream consumer rather than on the author who wrote the
/// declaration. Both backends are now held to [`MAX_C_ARITY`], which was raised
/// to 32 so that unifying did not have to narrow what already compiles.
///
/// Two passes, because the two audiences need different things:
///
/// - **Declarations**, scoped to OWN code (the stdlib, or the entry project — a
///   library author's own lib, a user's program). This is what puts the error
///   in front of the person who can fix it, at the moment they write it, whether
///   or not anything calls it yet. A third-party dependency is excluded for the
///   same reason `superseded_fold_diagnostics` excludes it: a consumer cannot
///   edit a dependency's declaration, so merely LOADING one must not fail.
/// - **Call sites**, everywhere. Calling an over-ceiling binding genuinely
///   cannot work, so it is refused wherever it appears — including through a
///   third-party dependency, where it is the one case a consumer must be told
///   about because the call is theirs.
pub fn c_binding_call_unsupported(
    data: &Data,
    diags: &mut crate::diagnostics::Diagnostics,
    fallback_file: &str,
) {
    fn walk(code: &Value, data: &Data, found: &mut Vec<u32>) {
        if let Value::Call(d, _) = code.unspan()
            && uncovered(data, *d).is_some()
            && !found.contains(d)
        {
            found.push(*d);
        }
        code.for_each_child(&mut |c| walk(c, data, found));
    }
    /// Why this binding is outside the contract, or `None` when it is inside.
    fn uncovered(data: &Data, d_nr: u32) -> Option<String> {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        // A twin's body is what the interpreter runs; only the C backend calls its routine.
        if !def.is_c_binding(def_body) {
            return None;
        }
        let sig = match crate::c_signature::of(data, d_nr, crate::c_signature::CTarget::host()) {
            Some(Ok(s)) => s,
            // A signature that did not parse was already reported where it was
            // written; do not report it twice at every call site.
            _ => return None,
        };
        if sig.params.len() > crate::c_signature::MAX_C_ARITY {
            return Some(format!(
                "it takes {} C arguments and a `#c` binding covers 0..={}",
                sig.params.len(),
                crate::c_signature::MAX_C_ARITY
            ));
        }
        None
    }
    // Declarations in own code first, so the author's own build names it even
    // when nothing calls it; then call sites anywhere. `reported` keeps a
    // binding that is both declared here AND called here to one diagnostic.
    let mut reported: Vec<u32> = Vec::new();
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        let own = def.source == crate::data::STD_SOURCE || data.source_is_owned(def.source);
        if own && def.is_c_binding(def_body) && uncovered(data, d_nr).is_some() {
            reported.push(d_nr);
        }
    }
    let mut called: Vec<u32> = Vec::new();
    for d_nr in 0..data.definitions() {
        walk(data.body(d_nr).code(), data, &mut called);
    }
    for d_nr in called {
        if !reported.contains(&d_nr) {
            reported.push(d_nr);
        }
    }
    for d_nr in reported {
        let def = data.def(d_nr);
        let pos = def.position();
        let file = if pos.file.is_empty() {
            fallback_file
        } else {
            pos.file.as_str()
        };
        let why = uncovered(data, d_nr).unwrap_or_default();
        // @C106 — one `#c` arity ceiling for both backends (`c_signature::MAX_C_ARITY`).
        diags.add_at_coded(
            crate::diagnostics::Level::Error,
            Some("c-binding-not-interpretable"),
            &format!(
                "`{}` is bound to the C symbol `{}` with `#c`, which no backend can \
                 call: {why}",
                def.display_name(),
                def.c_symbol
            ),
            file,
            pos.line,
            pos.pos,
        );
        // @PLN131 — the fix does not spell an `edit`: it is C the compiler cannot
        // write. @PLN128 arc C removed the second fix that used to sit here —
        // "run it on `--native`, which can make the call as written" — because
        // that is no longer true, and a fix line naming a backend that does not
        // help is worse than no second option.
        diags.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Mechanical,
            title: format!(
                "wrap it in an ANSI-C shim taking at most {} parameters",
                crate::c_signature::MAX_C_ARITY
            ),
            condition: None,
            edit: None,
            concept: "direct C binding",
            concept_ref: "@F92",
        });
    }
}

/// The locals of `body` something WRITES THROUGH — a field or element write rooted at one
/// (`find_field_written_vars`), or the local handed to a callee that writes through that
/// parameter, at any depth of the call graph.  `view-copied`'s question: a view copied out of
/// its container is observable only where a write through it would have reached the
/// container (`Scopes::copy_is_observable`).
///
/// It errs toward WRITTEN: an argument to a `&` parameter, to a call through a function value,
/// or to a function with no loft body (a native), and a local returned bare, all count — each
/// hands the view to code this walk does not read.
pub(crate) fn written_through_locals(body: &Value, data: &Data) -> HashSet<u16> {
    let mut written = HashSet::default();
    crate::parser::find_field_written_vars(body, data, &mut written);
    let mut memo: HashMap<u32, HashSet<u16>> = HashMap::default();
    body.any_node(&mut |n| {
        match n {
            Value::Call(..) | Value::CallRef(..) => {
                written.extend(call_written_roots(n, data, &mut memo));
            }
            Value::Return(inner) => {
                if let Value::Var(v) = inner.unspan() {
                    written.insert(*v);
                }
            }
            _ => {}
        }
        false
    });
    written
}

/// The locals ONE call writes through, its own arguments only (a call nested in an argument is
/// its own call): [`written_through_locals`]'s answer for a single `Call` or `CallRef` node, and
/// the view walk's test of whether a call writes below this frame
/// (`ViewWalk::call_disturbs_below`), so the two never disagree on which calls write.  An
/// operator (`Op*`) answers none: its writes are the field writes `find_field_written_vars`
/// reads.  Any other node answers none.
pub(crate) fn call_written_roots(
    n: &Value,
    data: &Data,
    memo: &mut HashMap<u32, HashSet<u16>>,
) -> Vec<u16> {
    call_written_args(n, data, memo)
        .into_iter()
        .flat_map(|arg| arg_roots(data, arg))
        .collect()
}

/// Does the call `n` of a lambda whose closure is `cp` write a record the lambda captured?
/// A capture is read out of the closure, so [`call_written_roots`] names no variable for it.
pub(crate) fn call_writes_a_capture(n: &Value, data: &Data, cp: u16) -> bool {
    call_written_args(n, data, &mut HashMap::default())
        .into_iter()
        .any(|arg| !field_roots(data, arg, cp).is_empty())
}

/// The arguments the call `n` may write what they name through.
fn call_written_args<'a>(
    n: &'a Value,
    data: &Data,
    memo: &mut HashMap<u32, HashSet<u16>>,
) -> Vec<&'a Value> {
    match n.unspan() {
        Value::Call(callee, args) => {
            let def = data.def(*callee);
            if def.name().starts_with("Op") {
                return Vec::new();
            }
            let params = callee_written_params(data, *callee, memo, &mut Vec::new());
            args.iter()
                .enumerate()
                .filter(|&(i, _)| {
                    params.contains(&(i as u16))
                        || hands_to_a_value_call(data, *callee, i as u16, &mut Vec::new())
                        || (data.is_native_callee(*callee)
                            && !native_reads_its_arguments(def.name())
                            && !def.attributes.get(i).is_some_and(|a| a.constant))
                        || matches!(
                            def.attributes.get(i).map(|a| a.typedef.base()),
                            Some(Type::RefVar(_))
                        )
                })
                .map(|(_, arg)| arg)
                .collect()
        }
        Value::CallRef(_, args) => args.iter().collect(),
        _ => Vec::new(),
    }
}

/// The natives that READ their reference arguments and write none of the records they hold
/// (`@FR-B-Copy`), beside every parameter a native declares `const` (`len`).  Every other
/// argument of a native counts as written, since its body cannot be read.  The walk over a hash — `for e in h` lowers to `hash_sorted(h, tp)`, `unordered` and
/// `par` to `hash_unsorted` — builds its scratch in the hash's store and frees it after the
/// walk: no record of the argument changes, so a plain binding iterated so reads the same
/// from the place as from a copy, and needs none.
fn native_reads_its_arguments(name: &str) -> bool {
    matches!(name, "n_hash_sorted" | "n_hash_unsorted")
}

/// The locals of `body` a CLOSURE built in it writes through (`@FR-B-Copy`, `@FR-L-CapWrite`):
/// the closure writes through them when it is called, a site [`written_through_locals`] does
/// not see — the write sits in the lambda's own body, and the closure is not called by name.
/// Each build (`fn_ref_with_closure`) fills the record's capture fields
/// (`OpSetDbRef(record, offset, fill)`) and ends in the lambda's `FnRef`; a fill whose offset
/// the lambda writes through ([`lambda_written_fields`]) names the local written.  Matched by
/// the offset the build fills, never by name, so a split variable of the same name is not
/// reached.  Anything else answers no capture: a fn-ref to a named function captures nothing.
pub(crate) fn closure_written_captures(body: &Value, data: &Data) -> HashSet<u16> {
    let mut written = HashSet::default();
    let mut memo: HashMap<u32, HashSet<i32>> = HashMap::default();
    body.any_node(&mut |n| {
        if let Some((d_nr, fills)) = closure_build(n, data) {
            let fields = lambda_written_fields(data, d_nr, true, &mut memo, &mut Vec::new());
            for (off, fill) in fills {
                if fields.contains(&off) {
                    written.extend(arg_roots(data, fill));
                }
            }
        }
        false
    });
    written
}

/// `@FR-L-CapOwn` with `@FR-B-Copy` — the locals a closure of `body` captured that may be read
/// after the frame's other names let go (loft#3007): the captures of every build but one bound to
/// a name that is only called, or handed to a call that answers no closure and no record.
pub(crate) fn kept_captures(
    body: &Value,
    vars: &crate::variables::Function,
    data: &Data,
) -> HashSet<u16> {
    let record = |n: &Value| match n.unspan() {
        Value::Block(bl) if bl.name == "fn_ref_with_closure" => {
            match bl.operators.last().map(Value::unspan) {
                Some(Value::FnRef(_, w, _)) => Some(*w),
                _ => None,
            }
        }
        _ => None,
    };
    let mut named: HashSet<u16> = HashSet::default();
    let mut bound: Vec<(u16, u16)> = Vec::new();
    let mut stays: HashSet<u16> = HashSet::default();
    body.walk(&mut |n| match n.unspan() {
        Value::Var(v) => {
            named.insert(*v);
        }
        Value::Set(f, rhs) => bound.extend(record(rhs).map(|w| (*f, w))),
        Value::Call(d, args) if !data.def(*d).is_operator() => {
            let answer = data.def(*d).returned().base();
            if !matches!(answer, Type::Function(..)) && !crate::data::holds_dbref(answer) {
                stays.extend(args.iter().filter_map(record));
            }
        }
        _ => {}
    });
    stays.extend(
        bound
            .iter()
            .filter(|(f, _)| !named.contains(f))
            .map(|(_, w)| *w),
    );
    let mut kept = HashSet::default();
    body.walk(&mut |n| {
        // A closure in a fn field is built by a block of another kind: the fill is what they share.
        if let Value::Call(set, args) = n.unspan()
            && data.def(*set).name() == "OpSetDbRef"
            && let [w, _, fill] = args.as_slice()
            && let Value::Var(w) = w.unspan()
            && vars.label(*w).starts_with("___clos_")
            && !stays.contains(w)
        {
            kept.extend(arg_roots(data, fill));
        }
    });
    kept
}

/// A closure build (`fn_ref_with_closure`): the lambda it makes, and each capture field the
/// build fills with the value it is filled from.  Any other node is no build.
pub(crate) fn closure_build<'a>(n: &'a Value, data: &Data) -> Option<(u32, Vec<(i32, &'a Value)>)> {
    let Value::Block(bl) = n.unspan() else {
        return None;
    };
    let d_nr = match (bl.name, bl.operators.last().map(Value::unspan)) {
        ("fn_ref_with_closure", Some(Value::FnRef(d_nr, _, _))) => d_nr,
        // Built in place in a function field: the last statement writes the lambda's number.
        ("fn_ref_field_set" | crate::parser::FN_FIELD_REPLACE, Some(Value::Block(number))) => {
            match number.operators.first().map(Value::unspan) {
                Some(Value::Set(_, d)) => match d.unspan() {
                    Value::Int(d_nr) => d_nr,
                    _ => return None,
                },
                _ => return None,
            }
        }
        _ => return None,
    };
    if *d_nr < 0 || (*d_nr as usize) >= data.definitions.len() {
        return None;
    }
    let fills = bl
        .operators
        .iter()
        .filter_map(|op| match op.unspan() {
            Value::Call(set, args) if args.len() == 3 && data.def(*set).name() == "OpSetDbRef" => {
                match args[1].unspan() {
                    Value::Int(off) => Some((*off, &args[2])),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect();
    Some((*d_nr as u32, fills))
}

/// What each build in `body` of the closure of lambda `d_nr` puts into the fields of its record: a
/// captured place, and for a function value the function's number beside its closure.
pub(crate) fn closure_fills(body: &Value, d_nr: u32, data: &Data) -> Vec<Vec<(i32, Value)>> {
    let mut builds = Vec::new();
    body.any_node(&mut |n| {
        if let Some((built, _)) = closure_build(n, data)
            && built == d_nr
            && let Value::Block(bl) = n.unspan()
        {
            let mut fills = Vec::new();
            for op in &bl.operators {
                if let Value::Call(set, args) = op.unspan()
                    && matches!(data.def(*set).name(), "OpSetDbRef" | "OpSetInt4")
                    && let [_, off, fill] = args.as_slice()
                    && let Value::Int(off) = off.unspan()
                {
                    fills.push((*off, fill.clone()));
                }
            }
            builds.push(fills);
        }
        false
    });
    builds
}

/// Does lambda `d_nr` only read what it captured: no write through a capture or into its record,
/// no view of one written, none handed on in a closure of its own?  A copy of its closure then
/// answers what the closure does, whoever calls either (loft#2929).
pub(crate) fn only_reads_captures(data: &Data, d_nr: u32) -> bool {
    let def_body = data.body(d_nr);
    let vars = &def_body.variables;
    let Some(cp) = (0..vars.count()).find(|v| vars.label(*v) == "__closure") else {
        return false;
    };
    if !lambda_written_fields(data, d_nr, true, &mut HashMap::default(), &mut Vec::new()).is_empty()
    {
        return false;
    }
    let written = written_through_locals(def_body.code(), data);
    !written
        .iter()
        .any(|&v| v != cp && vars.tp(v).depend().contains(&cp))
        && reads_only(data, def_body.code(), cp, &written)
}

/// Does lambda `d_nr` write through the capture in the slot at `offset`?  Answering it whole is no
/// write: the caller gets a value of its own, unless the lambda answers a link.
pub(crate) fn writes_captured(data: &Data, d_nr: u32, offset: i32) -> bool {
    lambda_written_fields(data, d_nr, false, &mut HashMap::default(), &mut Vec::new())
        .contains(&offset)
}

fn reads_only(data: &Data, n: &Value, cp: u16, written: &HashSet<u16>) -> bool {
    let all = |items: &[Value]| items.iter().all(|c| reads_only(data, c, cp, written));
    match n.unspan() {
        Value::Var(v) => *v != cp,
        Value::FnRef(_, var, _) => *var == u16::MAX,
        Value::Call(op, args)
            if matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if *v == cp)
                && data.def(*op).name().starts_with("OpGet") =>
        {
            all(&args[1..])
        }
        u => {
            if let Value::Set(v, inner) = u
                && written.contains(v)
                && !field_roots(data, inner, cp).is_empty()
            {
                return false;
            }
            let mut ok = true;
            u.for_each_child(&mut |c| ok = ok && reads_only(data, c, cp, written));
            ok
        }
    }
}

/// The capture fields (record offsets) lambda `d_nr`'s body WRITES THROUGH — the closure-field
/// form of [`written_through_locals`], by the same rules: a field or element write rooted at
/// the capture, the capture handed to a callee that writes that parameter, to a `&` parameter,
/// a native or a call through a function value, the capture returned bare (with `answered`, or
/// where the lambda answers a link), and a nested closure built over the capture that writes it.  The body reads a capture as
/// `OpGetDbRef(__closure, offset)`.  A capture rebound in the lambda (`x = …`, an
/// `OpSetDbRef` INTO the record) is not a write through it (`@FR-L-CapRebind`).  `visiting`
/// breaks a recursion: a cycle adds nothing a body on it does not already write.
fn lambda_written_fields(
    data: &Data,
    d_nr: u32,
    answered: bool,
    memo: &mut HashMap<u32, HashSet<i32>>,
    visiting: &mut Vec<u32>,
) -> HashSet<i32> {
    if let Some(w) = memo.get(&d_nr) {
        return w.clone();
    }
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let Some(cp) =
        (0..def_body.variables.count()).find(|v| def_body.variables.label(*v) == "__closure")
    else {
        return HashSet::default();
    };
    if visiting.contains(&d_nr) {
        return HashSet::default();
    }
    visiting.push(d_nr);
    let mut written: HashSet<i32> = HashSet::default();
    let mut params_memo: HashMap<u32, HashSet<u16>> = HashMap::default();
    let mut nested: Vec<(u32, Vec<(i32, Value)>)> = Vec::new();
    def_body.code().any_node(&mut |n| {
        match n {
            Value::Call(callee, args) => {
                let cdef = data.def(*callee);
                if cdef.name().starts_with("Op") {
                    if crate::parser::writes_its_first_argument(cdef.name())
                        && let Some(place) = args.first()
                    {
                        written.extend(field_roots(data, place, cp));
                    }
                    if (crate::parser::op_writes_second_arg(cdef.name())
                        || cdef.name() == "OpMoveField")
                        && let Some(place) = args.get(1)
                    {
                        written.extend(field_roots(data, place, cp));
                    }
                    return false;
                }
                // Handed to a callee that can keep it in a function value or a generator, a
                // capture may be written wherever that one runs.
                let handed: Vec<i32> = args.iter().flat_map(|a| field_roots(data, a, cp)).collect();
                if !handed.is_empty() && crate::scopes::hands_to_code(data, *callee) {
                    written.extend(handed);
                }
                written.extend(
                    call_written_args(n, data, &mut params_memo)
                        .into_iter()
                        .flat_map(|arg| field_roots(data, arg, cp)),
                );
            }
            Value::CallRef(_, args) => {
                written.extend(args.iter().flat_map(|a| field_roots(data, a, cp)));
            }
            Value::Return(inner) if answered || def.returned_ref => {
                written.extend(field_roots(data, inner, cp));
            }
            Value::Block(_) => {
                if let Some((inner, fills)) = closure_build(n, data) {
                    nested.push((
                        inner,
                        fills.into_iter().map(|(o, f)| (o, f.clone())).collect(),
                    ));
                }
            }
            _ => {}
        }
        false
    });
    // A write through a name the lambda made of a capture (`l = &o.a`, the variable of a loop
    // over `o.items`) is one through the capture.
    let mut names = written_through_locals(def_body.code(), data);
    names_reach_their_places(def_body, data, &mut names);
    // A name can stand for a place of another one: a walk over a keyed collection reads its
    // elements off a list of them, which is what names the collection.
    loop {
        let known = names.len();
        def_body.code().walk(&mut |n| {
            if let Value::Set(v, rhs) = n
                && names.contains(v)
                && !crate::scopes::plain_bind(&def_body.variables, *v, rhs)
            {
                written.extend(field_roots(data, rhs, cp));
                names.extend(arg_roots(data, rhs));
            }
        });
        if names.len() == known {
            break;
        }
    }
    for (inner, fills) in nested {
        let inner_fields = lambda_written_fields(data, inner, answered, memo, visiting);
        for (off2, fill) in fills {
            if inner_fields.contains(&off2) {
                written.extend(field_roots(data, &fill, cp));
            }
        }
    }
    visiting.pop();
    memo.insert(d_nr, written.clone());
    written
}

/// Does lambda `d_nr` write through the capture at record offset `at`, or hand it to code that may?
pub(crate) fn lambda_writes_capture(data: &Data, d_nr: u32, at: i32) -> bool {
    lambda_written_fields(data, d_nr, true, &mut HashMap::default(), &mut Vec::new()).contains(&at)
}

/// Does lambda `d_nr` read the capture at record offset `at`?  A body that hands its closure
/// record on whole may.
pub(crate) fn lambda_reads_capture(data: &Data, d_nr: u32, at: i32) -> bool {
    let def_body = data.body(d_nr);
    let Some(cp) =
        (0..def_body.variables.count()).find(|v| def_body.variables.label(*v) == "__closure")
    else {
        return false;
    };
    let get = data.def_nr("OpGetDbRef");
    let (mut whole, mut fields, mut read) = (0usize, 0usize, false);
    def_body.code().walk(&mut |n| match n {
        Value::Var(v) if *v == cp => whole += 1,
        Value::Call(d, args) if *d == get => {
            if let [record, slot] = args.as_slice()
                && matches!(record.unspan(), Value::Var(v) if *v == cp)
                && let Value::Int(o) = slot.unspan()
            {
                fields += 1;
                read |= *o == at;
            }
        }
        _ => {}
    });
    read || whole > fields
}

/// The capture fields (record offsets) a lambda's argument is a place of — [`arg_roots`] with
/// the capture read (`OpGetDbRef(__closure, offset)`) in the place of a variable.
pub(crate) fn field_roots(data: &Data, arg: &Value, cp: u16) -> Vec<i32> {
    let mut out = ArgRoots {
        closure: Some(cp),
        ..ArgRoots::default()
    };
    collect_arg_roots(data, arg, &mut Vec::new(), 0, &mut out);
    out.fields
}

/// What [`collect_arg_roots`] finds: the variables, and in a lambda whose closure record is
/// `closure` the capture fields.
#[derive(Default)]
struct ArgRoots {
    closure: Option<u16>,
    vars: Vec<u16>,
    fields: Vec<i32>,
}

/// The variables an argument is a place of: the variable itself, the root of a projection
/// chain on it, what a `&` argument links (`OpCreateStack(Var(x))` / `OpVarRef(Var(x))`, the
/// link's spelling at a call: `poke(sc.els)` to a `&vector` parameter hands
/// `OpCreateStack(__ref_1)` with `__ref_1 = sc.els`, in an `Insert` that binds the temporary),
/// and every arm of a value branch — a `??` (`set(find() ?? w)`, an `ncc` block whose tail
/// chooses `__ncc_N` or `w`) or an `if` — since the callee writes whichever arm ran.  A
/// temporary the argument's own block binds to a value that is no place (`__ncc_N = find()`)
/// names nothing.  Any other shape answers none: a value the call computes, not a place of a
/// local, which leaves the bind a view only where nothing the walk can see writes it.
pub(crate) fn arg_roots(data: &Data, arg: &Value) -> Vec<u16> {
    let mut out = ArgRoots::default();
    collect_arg_roots(data, arg, &mut Vec::new(), 0, &mut out);
    out.vars
}

/// [`arg_roots`] with the statements of the sequences the argument sits in (`env`), so a
/// temporary one of them binds is read as what it was bound to.
fn collect_arg_roots<'a>(
    data: &Data,
    arg: &'a Value,
    env: &mut Vec<&'a Value>,
    depth: u8,
    out: &mut ArgRoots,
) {
    if depth > 16 {
        return;
    }
    match arg.unspan() {
        Value::Var(v) => {
            let bound = env.iter().rev().find_map(|it| match it.unspan() {
                Value::Set(t, val) if t == v => Some(&**val),
                _ => None,
            });
            match bound {
                Some(val) => collect_arg_roots(data, val, env, depth + 1, out),
                None => out.vars.push(*v),
            }
        }
        Value::Call(op, items)
            if out.closure.is_some()
                && data.def(*op).name() == "OpGetDbRef"
                && items.len() == 2 =>
        {
            if let (Value::Var(c), Value::Int(off)) = (items[0].unspan(), items[1].unspan())
                && out.closure == Some(*c)
            {
                out.fields.push(*off);
            }
        }
        // The answer of a `-> &T` function is a place in the argument it borrows.
        Value::Call(op, items) if data.def(*op).returned_ref => {
            if let Some(a) = items.get(usize::from(returned_param(data.def(*op)))) {
                collect_arg_roots(data, a, env, depth + 1, out);
            }
        }
        // A keyed walk's step answers a record of the collection it steps, its second operand:
        // the first is the walk's own position.
        Value::Call(op, items) if matches!(data.def(*op).name(), "OpStep" | "OpStepKey") => {
            if let Some(a) = items.get(1) {
                collect_arg_roots(data, a, env, depth + 1, out);
            }
        }
        // A discharged element (`k[0]!`) names the same place as the plain one: a callee that
        // writes it writes `k` (`@FR-B-Copy`: `k` must then be a copy, not a view).
        // The scratch a walk over a hash steps through holds the hash's own records, so a write
        // through the walk's variable is one into the hash.
        Value::Call(op, items)
            if names_a_place(data, *op) || native_reads_its_arguments(data.def(*op).name()) =>
        {
            if let Some(a) = items.first() {
                collect_arg_roots(data, a, env, depth + 1, out);
            }
        }
        Value::Call(op, items)
            if items.len() == 1 && matches!(data.def(*op).name(), "OpCreateStack" | "OpVarRef") =>
        {
            collect_arg_roots(data, &items[0], env, depth + 1, out);
        }
        // `LOFT_NO_ARG_BRANCH_ROOTS=1` reads no arm of a branch and no block's tail: a `??` or
        // `if` argument names no place again.
        Value::If(_, t, e) if !crate::keys::env_set("LOFT_NO_ARG_BRANCH_ROOTS") => {
            collect_arg_roots(data, t, env, depth + 1, out);
            collect_arg_roots(data, e, env, depth + 1, out);
        }
        Value::Block(_) if crate::keys::env_set("LOFT_NO_ARG_BRANCH_ROOTS") => {}
        Value::Insert(_) | Value::Block(_) => {
            let items: &'a [Value] = match arg.unspan() {
                Value::Insert(items) => items,
                Value::Block(bl) => &bl.operators,
                _ => return,
            };
            let Some((last, init)) = items.split_last() else {
                return;
            };
            let mark = env.len();
            env.extend(init);
            let before = (out.vars.len(), out.fields.len());
            collect_arg_roots(data, last, env, depth + 1, out);
            env.truncate(mark);
            // A `&` link's temporary bound to a value that names no place is still the place the
            // callee writes (`Insert([Set(t, mk()), OpCreateStack(t)])`): keep it, as a bare
            // local is kept.
            if (out.vars.len(), out.fields.len()) == before
                && matches!(arg.unspan(), Value::Insert(_))
                && let Value::Call(_, li) = last.unspan()
                && let Some(Value::Var(t)) = li.first().map(Value::unspan)
            {
                out.vars.push(*t);
            }
        }
        _ => {}
    }
}

/// The parameters `callee` writes through, its callees' writes included: the variable numbers
/// of its arguments.
pub(crate) fn params_written_through(data: &Data, callee: u32) -> HashSet<u16> {
    callee_written_params(data, callee, &mut HashMap::default(), &mut Vec::new())
}

/// [`write_through_params`] closed over the call graph: a parameter the callee writes through,
/// or hands on to a callee that does.  A native callee has no body to read, so a heap value
/// handed to one that does not declare the parameter `const` is written
/// (`crt::database(io, …)` hands `io` to the C function that fills it): read as only read, a
/// literal-bodied function's constant was handed to it and filled (`@FR-R-Const`).  `visiting`
/// breaks a recursion: a cycle adds nothing a body on it does not already write.
pub(crate) fn callee_written_params(
    data: &Data,
    callee: u32,
    memo: &mut HashMap<u32, HashSet<u16>>,
    visiting: &mut Vec<u32>,
) -> HashSet<u16> {
    if let Some(w) = memo.get(&callee) {
        return w.clone();
    }
    // A function placed from its header has no body here: the header says what it writes.
    if data.bodied_elsewhere.contains(&callee) {
        return data
            .written_elsewhere
            .get(&callee)
            .map(|w| w.iter().copied().collect())
            .unwrap_or_default();
    }
    if let Some(w) = summarised_written_params(data, callee) {
        return w;
    }
    let def_body = data.body(callee);
    if *def_body.code() == Value::Null || visiting.contains(&callee) {
        return HashSet::default();
    }
    visiting.push(callee);
    let mut written = write_through_params(data, callee);
    let func = &def_body.variables;
    let mut onward: Vec<(u32, usize, u16)> = Vec::new();
    let mut names = NamedParams::of(def_body, data);
    def_body.code().any_node(&mut |n| {
        if let Value::Call(c, args) = n
            && !data.def(*c).name().starts_with("Op")
        {
            for (i, arg) in args.iter().enumerate() {
                names.each_handed(data, arg, |v| onward.push((*c, i, v)));
            }
        }
        false
    });
    for (c, i, v) in onward {
        if writes_unread(data, c, i)
            && !matches!(func.tp(v).base(), Type::RefVar(_))
            && !func.label(v).starts_with("__")
        {
            written.insert(v);
        }
        if callee_written_params(data, c, memo, visiting).contains(&(i as u16)) {
            written.insert(v);
        }
    }
    visiting.pop();
    memo.insert(callee, written.clone());
    written
}

/// Does `c` write what it is handed at position `i` without its body being read for it: through
/// a `&` parameter (`@FR-F-ParamRef`), which its own row leaves out as the alias the caller spelled,
/// or as a native ([`native_writes`])?
fn writes_unread(data: &Data, c: u32, i: usize) -> bool {
    native_writes(data, c, i)
        || data
            .def(c)
            .attributes
            .get(i)
            .is_some_and(|at| !at.constant && matches!(at.typedef.base(), Type::RefVar(_)))
}

/// Does native `c` write the heap value it is handed at position `i`: a vector, a record or a
/// keyed collection it does not declare `const`?  `LOFT_NO_NATIVE_HAND_OFF_WRITE=1` answers no.
fn native_writes(data: &Data, c: u32, i: usize) -> bool {
    data.is_native_callee(c)
        && !crate::keys::native_hand_off_read_off()
        && data.def(c).attributes.get(i).is_some_and(|at| {
            !at.constant
                && (matches!(at.typedef.base(), Type::Vector(..) | Type::Reference(..))
                    || crate::parser::vectors::is_keyed(&at.typedef))
        })
}

/// Does `callee` hand its parameter `param` — itself or through a callee of its own, at any
/// depth — to a call through a function value?  Which function such a call runs is no fact of
/// the body, so it may write what it is handed; [`callee_written_params`] does not count it, and
/// a caller that treats the parameter as only READ (`read_only_uses`' `reads_param`) asks this
/// too.  A closure of the callee's own that writes the parameter counts ([`hand_to_closures`]).
/// A body-less callee hands nothing on; `visiting` breaks a recursion, as a cycle hands on
/// nothing a body on it does not.
pub(crate) fn hands_to_a_value_call(
    data: &Data,
    callee: u32,
    param: u16,
    visiting: &mut Vec<(u32, u16)>,
) -> bool {
    let def_body = data.body(callee);
    if data.bodied_elsewhere.contains(&callee) {
        return placed_hand_ons(data, callee).contains(&param);
    }
    if *def_body.code() == Value::Null || visiting.contains(&(callee, param)) {
        return false;
    }
    let summarised = data.written_params.with_lazy(
        || written_params_of(data),
        |m: Option<&mut WrittenParams>| {
            // A body made after the summary was taken is walked.
            m.filter(|m| m.written.contains_key(&callee))
                .map(|m| m.handed.get(&callee).is_some_and(|h| h.contains(&param)))
        },
    );
    if let Some(answer) = summarised {
        return answer;
    }
    visiting.push((callee, param));
    let mut onward: Vec<(u32, u16)> = Vec::new();
    let mut direct = false;
    let mut names = NamedParams::of(def_body, data);
    def_body.code().any_node(&mut |n| {
        match n {
            Value::CallRef(_, args) => {
                if args.iter().any(|a| names.handed(data, a).contains(&param)) {
                    direct = true;
                }
            }
            Value::Call(c, args) if !data.def(*c).name().starts_with("Op") => {
                for (i, a) in args.iter().enumerate() {
                    if names.handed(data, a).contains(&param) {
                        onward.push((*c, i as u16));
                    }
                }
            }
            _ => {}
        }
        direct
    });
    // `visiting` keeps every pair this query has walked: one walked to the end without a value
    // call answers no on every other path to it too, and a yes ends the query.  Popped, a call
    // graph with shared callees was walked once per path.
    direct
        || onward
            .into_iter()
            .any(|(c, i)| hands_to_a_value_call(data, c, i, visiting))
}

/// Is local `v` a link: does a write through it reach the place it names?
fn is_place_link(func: &crate::variables::Function, v: u16) -> bool {
    // A table the scope pass holds out of `data` while it rewrites that function reads
    // empty: nothing to follow there.
    v < func.count()
        && !func.is_argument(v)
        && (func.is_compiler_generated(v)
            || func.is_amp_link(v)
            || func.is_amp_container_link(v)
            // `@FR-I-Item` — a loop variable is a view of the element it was given
            || func.was_loop_var(v)
            // `@FR-P-Cap-View` — and a pattern's capture one of the part it names
            || func.pattern_captures.contains(&v)
            || matches!(func.tp(v).base(), Type::RefVar(_)))
}

/// `@FR-B-View` — a write through a LINK local reaches the place the link names
/// (`cur = &t.left; cur = Tree {…}` writes `t`): every written local that is a link — one the
/// compiler made (`_slot_cur_1`, a field temp), a `&` binding, a `RefVar` — adds the variables
/// its type depends on, to a fixpoint (a link re-pointed from another link).  A user's plain
/// bind is no link: it copies (`@FR-B-Copy`), and a write through it reaches nothing else.
pub(crate) fn links_reach_their_places(
    func: &crate::variables::Function,
    written: &mut HashSet<u16>,
) {
    // Allocation-free (the summary walks every function of every compile): each pass adds
    // one variable a written link reaches, until none is left; the sets are small.
    loop {
        let reached = written
            .iter()
            .copied()
            .filter(|&v| is_place_link(func, v))
            .find_map(|v| {
                direct_deps(func.tp(v))
                    .and_then(|deps| deps.iter().copied().find(|d| !written.contains(d)))
            });
        match reached {
            Some(d) => {
                written.insert(d);
            }
            None => break,
        }
    }
}

/// `@FR-B-View`, `@FR-I-Write` — what a body writes through the names it made itself:
/// `written` closed over the places its links stand for ([`links_reach_their_places`]), a
/// write through a link to a scalar (`l = &o.a.n; l = 9`) among them.  Such a write is a `Set`
/// of the link and its type names no variable, so what the link was bound to is read from the
/// body.
fn names_reach_their_places(def_body: &crate::data::Body, data: &Data, written: &mut HashSet<u16>) {
    let func = &def_body.variables;
    let is_link = |v: u16| !func.is_argument(v) && matches!(func.tp(v).base(), Type::RefVar(_));
    if !(0..func.count()).any(is_link) {
        links_reach_their_places(func, written);
        return;
    }
    let mut bound: Vec<(u16, Vec<u16>)> = Vec::new();
    def_body.code().walk(&mut |n| {
        if let Value::Set(v, rhs) = n
            && *v < func.count()
            && is_link(*v)
            && !matches!(rhs.unspan(), Value::Null)
        {
            if crate::scopes::link_set_repoints(data, func, *v, rhs) {
                bound.push((*v, arg_roots(data, rhs)));
            } else {
                written.insert(*v);
            }
        }
    });
    loop {
        links_reach_their_places(func, written);
        let before = written.len();
        for (v, roots) in &bound {
            if written.contains(v) {
                written.extend(roots.iter().copied());
            }
        }
        if written.len() == before {
            return;
        }
    }
}

/// The parameters of one body that its names stand for, asked once per name: what a write
/// through a name writes, as [`names_reach_their_places`] closes it for the body as a whole.
struct NamedParams<'a> {
    func: &'a crate::variables::Function,
    /// Each local link with what it was bound to.
    bound: Vec<(u16, Vec<u16>)>,
    known: HashMap<u16, Vec<u16>>,
}

impl<'a> NamedParams<'a> {
    fn of(def: &'a crate::data::Body, data: &Data) -> NamedParams<'a> {
        let func = def.variables();
        let mut bound: Vec<(u16, Vec<u16>)> = Vec::new();
        let is_link = |v: u16| !func.is_argument(v) && matches!(func.tp(v).base(), Type::RefVar(_));
        if (0..func.count()).any(is_link) {
            def.code().walk(&mut |n| {
                if let Value::Set(v, rhs) = n
                    && *v < func.count()
                    && is_link(*v)
                    && crate::scopes::link_set_repoints(data, func, *v, rhs)
                {
                    bound.push((*v, arg_roots(data, rhs)));
                }
            });
        }
        NamedParams {
            func,
            bound,
            known: HashMap::default(),
        }
    }

    /// The parameters a write through `v` writes: itself, or those it is a name for.
    fn behind(&mut self, v: u16) -> &[u16] {
        if !self.known.contains_key(&v) {
            let mut reached: HashSet<u16> = std::iter::once(v).collect();
            loop {
                links_reach_their_places(self.func, &mut reached);
                let before = reached.len();
                for (link, roots) in &self.bound {
                    if reached.contains(link) {
                        reached.extend(roots.iter().copied());
                    }
                }
                if reached.len() == before {
                    break;
                }
            }
            let mut params: Vec<u16> = reached
                .into_iter()
                .filter(|&p| self.func.is_argument(p))
                .collect();
            params.sort_unstable();
            self.known.insert(v, params);
        }
        &self.known[&v]
    }

    /// The parameters a callee that writes what it is handed as `arg` writes; one may come twice.
    /// A name that is a parameter, and one that is no link, are answered without a memo: the
    /// summary asks this of every argument of every call.
    fn each_handed(&mut self, data: &Data, arg: &Value, mut each: impl FnMut(u16)) {
        for v in arg_roots(data, arg) {
            if self.func.is_argument(v) {
                each(v);
            } else if is_place_link(self.func, v) {
                self.behind(v).iter().copied().for_each(&mut each);
            }
        }
    }

    fn handed(&mut self, data: &Data, arg: &Value) -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        self.each_handed(data, arg, |p| out.push(p));
        out
    }
}

/// The variables a type depends on, borrowed — [`Type::depend`] without its copy, for the
/// kinds a link can have; `None` for a tuple or a type with no deps.
fn direct_deps(tp: &Type) -> Option<&[u16]> {
    match tp {
        Type::Text(dep)
        | Type::Reference(_, dep)
        | Type::Index(_, _, dep)
        | Type::Radix(_, _, dep)
        | Type::Trie(_, _, dep)
        | Type::Hash(_, _, dep)
        | Type::Sorted(_, _, dep)
        | Type::Enum(_, _, dep)
        | Type::Vector(_, dep)
        | Type::Function(_, _, dep, ..) => Some(dep),
        Type::RefVar(inner) | Type::Optional(inner) => direct_deps(inner),
        _ => None,
    }
}

/// Which of `callee`'s parameters does its body WRITE THROUGH — `fn hurt(e: E) { e.taken = … }`?
///
/// Answered from the callee's own emitted body, so it covers any depth of field or element
/// write, and it stays right when the body changes. `find_field_written_vars` is the same
/// walk `check_ref_mutations` uses to decide whether a `&` parameter was really mutated, so
/// the two cannot disagree about what a write through a parameter IS.
///
/// Two kinds of parameter are excluded, both because a write through them is not lost:
/// a `&` reference (`RefVar`) is an explicit alias, and a compiler-introduced parameter
/// (`__retbuf` and friends) is how a return VALUE is delivered, not a caller's variable.
fn write_through_params(data: &Data, callee: u32) -> HashSet<u16> {
    let def_body = data.body(callee);
    let mut written = HashSet::default();
    crate::parser::find_field_written_vars(&def_body.code, data, &mut written);
    let func = &def_body.variables;
    names_reach_their_places(def_body, data, &mut written);
    written.retain(|&v| {
        func.is_argument(v)
            && !matches!(func.tp(v).base(), Type::RefVar(_))
            && !func.label(v).starts_with("__")
            && (func.rebind_orig(v).is_none()
                || written_before_rebind(&def_body.code, data, v, &mut false))
    });
    written
}

/// Does the body write through buffer parameter `p` BEFORE it first rebinds `p` (`(O-Buffer)`)?
/// After a rebind the binding may name a store of the callee's own, so a field write there
/// is not a write-through — a literal built by field writes into the fresh store, read as
/// writes through `p`, made a lost write.  A rebind counts only where EVERY path rebinds first: an `if`
/// whose one arm rebinds leaves the other path writing through.  Walked in program order, a
/// `Set`'s value before the `Set`.
fn written_before_rebind(code: &Value, data: &Data, p: u16, rebound: &mut bool) -> bool {
    if *rebound {
        return false;
    }
    let is_p =
        |a: Option<&Value>| a.is_some_and(|a| matches!(a.unspan(), Value::Var(v) if *v == p));
    match code {
        Value::Span(b) => written_before_rebind(&b.1, data, p, rebound),
        Value::Block(bl) => bl
            .operators
            .iter()
            .any(|o| written_before_rebind(o, data, p, rebound)),
        // A loop may run no pass, so a rebind inside it ends the proof only for the rest of
        // its own body.
        Value::Loop(bl) => {
            let mut in_pass = false;
            bl.operators
                .iter()
                .any(|o| written_before_rebind(o, data, p, &mut in_pass))
        }
        Value::Insert(list) => list
            .iter()
            .any(|o| written_before_rebind(o, data, p, rebound)),
        Value::If(c, t, e) => {
            if written_before_rebind(c, data, p, rebound) {
                return true;
            }
            let mut in_then = false;
            let mut in_else = false;
            let hit = written_before_rebind(t, data, p, &mut in_then)
                || written_before_rebind(e, data, p, &mut in_else);
            *rebound = in_then && in_else;
            hit
        }
        Value::Set(v, body) => {
            let hit = written_before_rebind(body, data, p, rebound);
            *rebound |= *v == p;
            hit
        }
        Value::Return(x) | Value::Drop(x) => written_before_rebind(x, data, p, rebound),
        Value::Call(op, args)
            if is_p(args.first())
                && matches!(
                    data.def(*op).name(),
                    "OpDatabase" | "OpInitRefSentinel" | "OpFreeRefIfDistinct"
                ) =>
        {
            *rebound = true;
            false
        }
        _ => {
            let mut w = crate::fxhash::FxHashSet::default();
            crate::parser::find_field_written_vars(code, data, &mut w);
            w.contains(&p)
        }
    }
}

/// Is `arg` a call that hands back a COPY of a place the caller can still reach?
///
/// This is the difference between a write that LOSES data and one that merely writes into
/// something nobody wanted. `first(s)` returns `E["s"]` — the dep says the value came out
/// of the caller's `s` — so a write into the returned copy is a write the caller meant for
/// `s` and will not find there. `mk()` returns a dep-free `E` it built itself, so a write
/// into it loses nothing that existed before the call: pointless, but not a lost write, and
/// warning about it would be noise.
///
/// A dep is only believed when it names a parameter the CALL SITE actually filled with a
/// real variable. A function that builds its result into a caller-provided return buffer
/// also carries a dep — `alloc_canvas(w, h, fill)` returns `Canvas["cv"]` — but `cv` is the
/// compiler's own work-ref, not a place the program can reach, so the copy is nobody's
/// data. Skipping `_`-prefixed names is what tells the two apart, and it is the same
/// convention [`warn_dead_stores`] uses to recognise a synthetic.
///
/// A result BOUND to a local first (`e = first(s)`) arrives as a `Var` and is deliberately
/// not matched — see [`warn_lost_temp_writes`].
fn copies_a_reachable_place(data: &Data, func: &Function, arg: &Value) -> bool {
    copied_place_callee(data, func, arg).is_some()
}

fn copied_place_callee(data: &Data, func: &Function, arg: &Value) -> Option<u32> {
    let Value::Call(fn_nr, inner_args) = arg.unspan() else {
        return None;
    };
    let def = data.def(*fn_nr);
    if def.returned_ref {
        // @FR-B-RefType-Return — returns the caller's place itself, not a temporary copy.
        return None;
    }
    // A function or a METHOD (`s.first()` is `t_5State_first`): a builtin has no body, so the
    // `code` test is what leaves those out.
    if !(def.name().starts_with("n_") || def.name().starts_with("t_"))
        || data.is_native_callee(*fn_nr)
    {
        return None;
    }
    // Deps are variable numbers in the CALLEE's frame, and its parameters come first, so a
    // dep below the argument count names the argument the caller supplied for it.  A copy
    // variant's return names none of the parameters it answers a copy of: its mask does.
    let copied = data.twins.copied_params(*fn_nr);
    let author_arg = |j: usize| {
        inner_args.get(j).is_some_and(|a| {
            let place = match a.unspan() {
                Value::Call(op, args) if data.def(*op).name() == "OpCreateStack" => args.first(),
                _ => Some(a),
            };
            place
                .and_then(|p| projected_base(data, p))
                .is_some_and(|v| !func.label(v).starts_with('_'))
        })
    };
    (def.returned()
        .depend()
        .iter()
        .any(|&j| author_arg(j as usize))
        || (0..64).any(|j| copied & (1u64 << j) != 0 && author_arg(j))
        || copied_list_params(data, *fn_nr)
            .iter()
            .any(|&j| author_arg(j as usize)))
    .then_some(*fn_nr)
}

/// `@FR-F-Ret` — the parameters whose list, or a list in them, function `fn_nr` answers a copy of.
///
/// The return type of such a function names the buffer the copy is made in, not the parameter,
/// so the body is asked: an exit empties the buffer, appends the one list to it and answers it.
/// A list put together of several appends is a new value and names nothing here; so does a
/// function without a body (one placed from its file's header), which only leaves a lost write
/// unreported.
fn copied_list_params(data: &Data, fn_nr: u32) -> Vec<u16> {
    let body = data.body(fn_nr);
    let func = &body.variables;
    let mut found = Vec::new();
    body.code.walk(&mut |n| {
        let statements = match n {
            Value::Block(bl) | Value::Loop(bl) => &bl.operators,
            // An arm of a `match` is written so.
            Value::Insert(ops) => ops,
            _ => return,
        };
        let ops: Vec<&Value> = statements
            .iter()
            .map(Value::unspan)
            .filter(|o| {
                !matches!(o, Value::Line(_))
                    && !matches!(o, Value::Call(d, _) if data.def(*d).name().starts_with("OpFree"))
            })
            .collect();
        for w in ops.windows(3) {
            if let Value::Call(clear, emptied) = w[0]
                && data.def(*clear).name() == "OpClearVector"
                && let [Value::Var(buffer)] = emptied.as_slice()
                && func.is_argument(*buffer)
                && let Value::Call(append, filled) = w[1]
                && data.def(*append).name() == "OpAppendVector"
                && matches!(filled.first(), Some(Value::Var(b)) if b == buffer)
                && let answer = match w[2] {
                    Value::Return(v) => v.unspan(),
                    other => other,
                }
                && matches!(answer, Value::Var(b) if b == buffer)
                && let Some(from) = filled.get(1).and_then(|f| projected_base(data, f))
                && func.is_argument(from)
                && !func.label(from).starts_with('_')
            {
                found.push(from);
            }
        }
    });
    found
}

/// The user call whose answer the place `n` lies in: the call itself, a part of it, or the block
/// that holds its answer for the rest of the statement (`inline_container`).
fn answering_call<'a>(data: &Data, n: &'a Value) -> Option<&'a Value> {
    match n.unspan() {
        Value::Call(op, args) if data.def(*op).name().starts_with("OpGet") => {
            answering_call(data, args.first()?)
        }
        Value::Call(op, _) if data.def(*op).name().starts_with("Op") => None,
        call @ Value::Call(..) => Some(call),
        Value::Block(bl) => {
            let Value::Var(held) = bl.operators.last()?.unspan() else {
                return None;
            };
            bl.operators.iter().find_map(|o| match o.unspan() {
                Value::Set(v, rhs) if v == held => answering_call(data, rhs),
                _ => None,
            })
        }
        _ => None,
    }
}

/// The call each `__lift_N` temporary (and each `__place_N` a compound assignment binds) holds,
/// with the line of the statement that bound it.
///
/// `scopes::check` lifts an inline call argument into a `__lift_N` it binds to that call one
/// statement before the call that uses it (`Scopes::new_lift_var`), and reserves the slot with a
/// `Set(v, Null)` at function entry.  Only a binding to a user call counts; a temporary bound to
/// more than one is left out, because which value reaches the call is then not one fact.
fn lifted_call_results(
    data: &Data,
    code: &Value,
    func: &Function,
) -> HashMap<u16, (Value, Option<Position>)> {
    // `Value::walk` is pre-order and passes through `Span`s, so a statement line reaches the
    // visitor as the `Value::Line` just before the statement it marks.
    let mut bound: HashMap<u16, Vec<(Value, Option<u32>)>> = HashMap::default();
    let mut line: Option<u32> = None;
    code.walk(&mut |n| {
        if let Value::Line(l) = n {
            line = Some(*l);
        } else if let Value::Set(v, rhs) = n
            // `__place_N` is a compound assignment's place, bound once (`s.first().hp -= 10`):
            // bound to a call, it is that call's result as a `__lift_N` is.
            && (func.label(*v).starts_with("__lift_") || func.label(*v).starts_with("__place_"))
            && let Some(call) = answering_call(data, rhs)
        {
            bound.entry(*v).or_default().push((call.clone(), line));
        }
    });
    bound
        .into_iter()
        .filter(|(_, calls)| calls.len() == 1)
        .map(|(v, mut calls)| {
            let (call, line) = calls.remove(0);
            let at = line.map(|line| Position {
                file: crate::lexer::no_file(),
                line,
                pos: 0,
            });
            (v, (call, at))
        })
        .collect()
}

/// loft#894 — a write through a struct RETURNED from a function, which reaches nothing.
///
/// `hurt(first(s), 10.0)` and `hurt(s.es[0] ?? E {}, 10.0)` are the same types, the same
/// call, and the same write — but the first one does nothing. Returning a struct hands back
/// a COPY (@C86), which lives in a temporary that is freed at the end of the statement, so
/// `hurt` writes the copy and the element keeps the value it had. Passing the element
/// directly hands over a view of it, so the same write lands.
///
/// Nothing at the call site distinguishes the two, which is what made this expensive
/// downstream: dryopea lost six tests to it at once, and every one read as a bug in the
/// thing being mutated rather than in the one-line accessor, because the read-back is
/// simply the value from before the call.
///
/// Two facts have to meet for data to be lost, and the lint requires both:
/// the callee must WRITE THROUGH the parameter ([`write_through_params`], read off its own
/// body), and the argument must be a copy of a place the caller can still REACH
/// ([`copies_a_reachable_place`], read off the return type's deps). Requiring the second is
/// what keeps `hurt(mk(), …)` quiet — a write into a freshly built value loses nothing —
/// and what keeps the builder idiom quiet, where the callee returns the value it wrote.
///
/// Binding the call result to a real local first (`e = first(s); hurt(e, …)`) is
/// deliberately SILENT too: `e` is a copy the program can still read, which makes it a
/// question about copies rather than a lost write, and [`warn_copies`] owns that.
///
/// `warning` tier, per the two-tier rule: ignoring it produces a wrong result. It is
/// therefore an UNDER-approximation — it reports the shape it can prove and stays silent on
/// a write lost through any other kind of temporary.
#[expect(
    clippy::too_many_lines,
    reason = "renders lost-write diagnostics and conditional fixes per shape"
)]
pub fn warn_lost_temp_writes(
    data: &Data,
    diags: &mut crate::diagnostics::Diagnostics,
    fallback_file: &str,
) {
    if !crate::keys::lost_temp_writes_enabled() {
        return;
    }
    let mut params: HashMap<u32, HashSet<u16>> = HashMap::default();
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) {
            continue;
        }
        crate::data::checkpoint_def("lints/lost-temp-writes", data, d_nr);
        // The file comes from the DEFINITION, not the entry file: this is a warning, and a
        // warning gates a library's CI, so a dependency's line paired with the consumer's
        // path would fail a consumer on a line it cannot see.
        let def_file = if def.position.file.is_empty() {
            fallback_file
        } else {
            def.position.file.as_str()
        };
        let mut found = Vec::new();
        let lifted = lifted_call_results(data, &def_body.code, &def_body.variables);
        scan_lost_temp_writes(
            data,
            &def_body.variables,
            &def_body.code,
            &mut params,
            &lifted,
            None,
            &mut found,
        );
        for (callee, param, accessor, at) in found {
            let file = match &at {
                Some(p) if !p.file.is_empty() => p.file.as_str(),
                _ => def_file,
            };
            let (line, col) = at
                .as_ref()
                .map_or((def.position.line, 0), |p| (p.line, p.pos));
            let add_place_return_fix = |diags: &mut crate::diagnostics::Diagnostics, acc: u32| {
                if acc != u32::MAX {
                    let acc_def = data.def(acc);
                    let acc_name = acc_def.original_name();
                    let ret_tp = data.display_type_name(acc_def.returned());
                    diags.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Conditional,
                        title: format!("declare `{acc_name}`'s return `-> &{ret_tp}`"),
                        condition: Some(format!(
                            "every caller of `{acc_name}` means to reach the element: a plain \
                                 bind of its result then views the element instead of copying it"
                        )),
                        edit: None,
                        concept: "reference",
                        concept_ref: "@F21",
                    });
                }
            };
            if callee == u32::MAX {
                diags.add_at_coded(
                    crate::diagnostics::Level::Warning,
                    Some("lost-write"),
                    "this writes into the value RETURNED by a call — a temporary that is freed at \
                     the end of this statement, so the write is LOST. A function that returns a \
                     struct or a list hands back a COPY; write the element itself, or bind the result and read it back.",
                    file,
                    line,
                    col,
                );
                diags.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Conditional,
                    title: "write the element itself instead of a call that returns it".to_string(),
                    condition: Some(
                        "the write is meant to reach what the call read it from".to_string(),
                    ),
                    edit: None,
                    concept: "reference",
                    concept_ref: "@F21",
                });
                add_place_return_fix(diags, accessor);
                continue;
            }
            let callee_def = data.def(callee);
            let callee_def_body = data.body(callee);
            let fn_name = callee_def.original_name();
            let param_name = callee_def_body.variables.name(param);
            let msg = format!(
                "`{fn_name}` writes to `{param_name}`, but the argument here is a value RETURNED \
                 by a call — a temporary that is freed at the end of this statement, so the write \
                 is LOST. A function that returns a struct or a list hands back a COPY; pass the element itself, or \
                 bind the result and read it back."
            );
            diags.add_at_coded(
                crate::diagnostics::Level::Warning,
                Some("lost-write"),
                &msg,
                file,
                line,
                col,
            );
            diags.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "pass the element itself instead of a call that returns it".to_string(),
                condition: Some(
                    "the write is meant to reach what the call read it from".to_string(),
                ),
                edit: None,
                concept: "reference",
                concept_ref: "@F21",
            });
            diags.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!("declare the parameter `&{param_name}` so the write is delivered"),
                condition: Some("the accessor is meant to be written through".to_string()),
                edit: None,
                concept: "reference",
                concept_ref: "@F21",
            });
            add_place_return_fix(diags, accessor);
        }
    }
}

/// The variable a written place is projected from: `v` itself, or the base of a field or
/// element read of it (`OpGet*`'s first argument), at any depth.  `None` for anything else —
/// a place reached through a call or a literal is not a variable's, and the lint stays silent
/// on what it cannot name (it is an under-approximation, `warn_lost_temp_writes`).
fn projected_base(data: &Data, place: &Value) -> Option<u16> {
    match place.unspan() {
        Value::Var(v) => Some(*v),
        Value::Call(op, args) if data.def(*op).name().starts_with("OpGet") => {
            projected_base(data, args.first()?)
        }
        _ => None,
    }
}

/// Walk `node` for calls whose argument at a write-through parameter is a `__lift_N`
/// temporary, and for writes into such a temporary itself. Collects `(callee, parameter
/// var, position)`; a write into the answer itself is `(u32::MAX, u16::MAX, position)`.
fn scan_lost_temp_writes(
    data: &Data,
    func: &Function,
    node: &Value,
    params: &mut HashMap<u32, HashSet<u16>>,
    lifted: &HashMap<u16, (Value, Option<Position>)>,
    at: Option<&Position>,
    out: &mut Vec<(u32, u16, u32, Option<Position>)>,
) {
    let here = node.span_pos().or(at);
    if let Value::Call(op, args) = node
        && crate::parser::writes_its_first_argument(data.def(*op).name())
        && let Some(target) = args.first()
        && let Some((rhs, lift_at)) = match projected_base(data, target) {
            Some(v) => lifted.get(&v).map(|(rhs, p)| (rhs, p.as_ref())),
            None => answering_call(data, target).map(|call| (call, None)),
        }
        && let Some(acc) = copied_place_callee(data, func, rhs)
    {
        out.push((
            u32::MAX,
            u16::MAX,
            acc,
            node.span_pos().or(lift_at).or(at).copied(),
        ));
    }
    if let Value::Call(callee, args) = node {
        let def = data.def(*callee);
        let def_body = data.body(*callee);
        if matches!(def.def_type, DefType::Function) && *def_body.code() != Value::Null {
            let written = params
                .entry(*callee)
                .or_insert_with(|| write_through_params(data, *callee));
            if !written.is_empty() {
                for (i, arg) in args.iter().enumerate() {
                    let (asked, lift_at) = match arg.unspan() {
                        Value::Var(v) => lifted
                            .get(v)
                            .map_or((arg, None), |(rhs, p)| (rhs, p.as_ref())),
                        _ => (arg, None),
                    };
                    if written.contains(&(i as u16))
                        && let Some(acc) = copied_place_callee(data, func, asked)
                        // A list that is written and then answered from is not lost:
                        // `longer(tail(v))` counts what it appended.
                        && (matches!(def.returned().base(), Type::Void)
                            || !matches!(data.def(acc).returned().base(), Type::Vector(..)))
                    {
                        out.push((
                            *callee,
                            i as u16,
                            acc,
                            node.span_pos().or(lift_at).or(at).copied(),
                        ));
                    }
                }
            }
        }
    }
    // A statement without a span of its own is at the line marked before it.
    let mut marked: Option<Position> = None;
    node.for_each_child(&mut |child| {
        if let Value::Line(line) = child {
            marked = Some(Position {
                file: crate::lexer::no_file(),
                line: *line,
                pos: 0,
            });
        }
        scan_lost_temp_writes(
            data,
            func,
            child,
            params,
            lifted,
            marked.as_ref().or(here),
            out,
        );
    });
}

#[expect(clippy::too_many_lines, reason = "inherited")]
pub fn superseded_fold_diagnostics(
    data: &Data,
    diags: &mut crate::diagnostics::Diagnostics,
    fallback_file: &str,
) {
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        let succ = def.superseded();
        // Scope to loft's OWN code — the stdlib (`STD_SOURCE`, checked by loft's `make ci`) or the
        // entry project being built (`MAIN_SOURCE`, a library author's own lib / a user's program).
        // A THIRD-PARTY dependency (source `2..`) is excluded: a consumer cannot fix a dependency's
        // fold, so it must not error their compile (the dependency's author catches it in their own
        // build, where their lib is the entry).
        let own = def.source == crate::data::STD_SOURCE || data.source_is_owned(def.source);
        if succ.is_empty() || !own {
            continue;
        }
        let pos = def.position();
        let file = if pos.file.is_empty() {
            fallback_file
        } else {
            pos.file.as_str()
        };
        let shown = def.display_name();
        // (a) the successor must resolve — as a free fn `n_<succ>`, or (if X is a
        // method) the same-receiver method `t_<LEN><Type>_<succ>`.  Each tried in
        // X's own source, then the stdlib (`STD_SOURCE`, visible everywhere).
        let mut candidates = vec![format!("n_{succ}")];
        if let Some(prefix) = def.method_type_prefix() {
            candidates.push(format!("{prefix}{succ}"));
        }
        let y_nr = candidates
            .iter()
            .map(|name| {
                let n = data.source_nr(def.source, name);
                if n == u32::MAX {
                    data.source_nr(crate::data::STD_SOURCE, name)
                } else {
                    n
                }
            })
            .find(|&n| n != u32::MAX)
            .unwrap_or(u32::MAX);
        // (A name with several forms is a set, its free forms under keys of their own.)
        let forms: Vec<u32> = [def.source, crate::data::STD_SOURCE]
            .iter()
            .flat_map(|&source| data.set_members(data.source_nr(source, succ)))
            .collect();
        if y_nr == u32::MAX && forms.is_empty() {
            diags.add_at_coded(
                crate::diagnostics::Level::Error,
                Some("superseded-unknown-successor"),
                &format!(
                    "`#superseded \"{succ}\"` on `{shown}`: no such successor `{succ}` — the \
                     steer would ship dangling"
                ),
                file,
                pos.line,
                pos.pos,
            );
            // @PLN131 — neither spells an `edit`, for two different reasons. The successor
            // name is the thing the compiler just failed to find, so any spelling it
            // offered would be a guess. And dropping the attribute is a deletion it cannot
            // PLACE: the diagnostic sits at the definition, not at the attribute's span, so
            // an edit here would tell an applier to delete the function.
            diags.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!("name a successor that exists, in place of `{succ}`"),
                condition: Some(format!(
                    "`{shown}` really is superseded — the successor is a bare symbol name, so \
                     a renamed or not-yet-written `{succ}` reads the same as a wrong one"
                )),
                edit: None,
                concept: "superseded",
                concept_ref: "@F109",
            });
            diags.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!("drop the `#superseded` attribute from `{shown}`"),
                condition: Some(format!("`{shown}` is not actually superseded by anything")),
                edit: None,
                concept: "superseded",
                concept_ref: "@F109",
            });
            continue;
        }
        // (b) the shim check — X's body must CALL Y (fold the old form onto the new).
        // For a GENERIC successor the body's call targets the monomorphised
        // instantiation (`t_<Type>_sum`), not the `n_sum` template `y_nr` resolved to,
        // so also match by the user-facing name (both render as `sum`). Gate that loose
        // match on the successor ACTUALLY being generic, so an unrelated same-named
        // symbol can't masquerade as the fold — a non-generic successor must be the
        // direct call to `y_nr`, or to another of its forms.
        let succ_generic = forms
            .iter()
            .chain((y_nr != u32::MAX).then_some(&y_nr))
            .any(|&d| matches!(data.def(d).def_type, crate::data::DefType::Generic));
        let folds = def_body.code.any_node(&mut |n| {
            matches!(n, Value::Call(d, _)
                if *d == y_nr || forms.contains(d) || (succ_generic && data.def(*d).display_name() == succ))
        });
        if !folds {
            diags.add_at_coded(
                crate::diagnostics::Level::Warning,
                Some("superseded-not-folded"),
                &format!(
                    "`{shown}` is `#superseded` by `{succ}` but its body never calls `{succ}` — \
                     two implementations of one idea, and they will drift"
                ),
                file,
                pos.line,
                pos.pos,
            );
            // @PLN131 — the fold LEADS, because it is what makes the steer true: an
            // un-folded pair is two implementations of one idea, and they drift. Dropping
            // the attribute is sound but gives up the steer, so it ranks second.
            diags.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!("reimplement `{shown}` as a shim that calls `{succ}`"),
                condition: Some(format!(
                    "`{succ}` can express what `{shown}` does — a successor that CANNOT is not \
                     a supersession, and belongs behind a contract bump instead"
                )),
                edit: None,
                concept: "superseded",
                concept_ref: "@F109",
            });
            diags.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!("drop the `#superseded` attribute from `{shown}`"),
                condition: Some(format!(
                    "`{shown}` is meant to stay an independent implementation, not a shim"
                )),
                edit: None,
                concept: "superseded",
                concept_ref: "@F109",
            });
        }
    }
}

/// The rewrite an `avoidable-copy` can offer at its site (DIAGNOSTICS.md § Fix lines: a fix is
/// a rewrite usable where it is offered, and a copy no rewrite removes is necessary, so it is
/// not advised).
enum CopyRewrite {
    /// The source's one later use is a statement that can run before the copy's: moved there,
    /// the copy is the source's last use and becomes a move.
    Reorder { use_line: u32 },
    /// The source's one later use is a statement whose result nothing reads.
    DropDead { use_line: u32, var: u16 },
}

/// The statement list in `code` that holds the copy at `site` as one statement and the
/// source's next read as a LATER one, innermost first: `(statements, copy index, use index)`.
fn copy_statements(code: &Value, site: usize, src: u16) -> Option<(&[Value], usize, usize)> {
    let holds_site = |op: &Value| op.any_node(&mut |n| std::ptr::from_ref(n) as usize == site);
    let mut found = None;
    code.walk(&mut |n| {
        // A literal's own block (a record, a vector, an enum value, a format string) lowers
        // ONE expression: its operators are not statements the author can reorder.
        let ops: &[Value] = match n {
            Value::Block(bl) | Value::Loop(bl)
                if !matches!(
                    bl.name,
                    "Object"
                        | "Vector"
                        | "VectorRef"
                        | "Vector Index"
                        | "EnumUnitLit"
                        | "Formatted string"
                ) =>
            {
                &bl.operators
            }
            _ => return,
        };
        let Some(i) = ops.iter().position(&holds_site) else {
            return;
        };
        // A pre-order walk meets an outer list first: the innermost list that also holds a
        // later read is the last one met.
        if let Some(off) = ops[i + 1..].iter().position(|op| op.reads_var(src)) {
            found = Some((ops, i, i + 1 + off));
        }
    });
    found
}

/// The variables `ops` writes, with every variable a written one views and every variable
/// that views a written one: a write through a view is a write of what it views.
fn written_closure(ops: &[Value], data: &Data, function: &Function) -> HashSet<u16> {
    let mut w = crate::fxhash::FxHashSet::default();
    let mut cache = crate::fxhash::FxHashMap::default();
    for op in ops {
        crate::parser::find_written_vars(op, data, function, &mut w, &mut cache);
    }
    let mut out: HashSet<u16> = w.into_iter().collect();
    loop {
        let before = out.len();
        let snapshot: Vec<u16> = out.iter().copied().collect();
        for v in snapshot {
            out.extend(function.tp(v).depend().iter().copied());
        }
        for v in 0..function.next_var() {
            if function.tp(v).depend().iter().any(|d| out.contains(d)) {
                out.insert(v);
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// Every variable `ops` names.
fn named_vars(ops: &[Value]) -> HashSet<u16> {
    let mut out = HashSet::default();
    for op in ops {
        op.walk(&mut |n| {
            if let Some(v) = n.var_named_here() {
                out.insert(v);
            }
        });
    }
    out
}

/// Does `op` call a function — something with an effect a reorder could move — or leave the
/// statement list (`return`, `break`, `continue`)?
fn calls_or_leaves(op: &Value, data: &Data) -> (bool, bool) {
    let mut calls = false;
    let mut leaves = false;
    op.walk(&mut |n| match n {
        Value::Call(d, _) => {
            let name = data.def(*d).name.as_str();
            if !name.starts_with("Op") {
                calls = true;
            }
        }
        Value::CallRef(..) => calls = true,
        Value::Return(_) | Value::Break(_) | Value::Continue(_) => leaves = true,
        _ => {}
    });
    (calls, leaves)
}

/// The rewrite that removes the copy of `src` at `site`, or `None` when no rewrite usable at
/// that site does — the copy is then necessary as written.
fn copy_rewrite(
    data: &Data,
    def_body: &crate::data::Body,
    frame: &crate::lease::Frame,
    site: usize,
    src: u16,
) -> Option<CopyRewrite> {
    let function = &def_body.variables;
    let (ops, i, j) = copy_statements(&def_body.code, site, src)?;
    // The copy's own statement reads the source once — the copy.  A second read there (`[v, v]`)
    // is a later use no statement move can separate.
    let mut reads_here = 0;
    ops[i].walk(&mut |n| {
        if n.names_var_here(src) {
            reads_here += 1;
        }
    });
    if reads_here != 1 {
        return None;
    }
    // The statement at `j` must be the source's LAST use, on every path.
    if frame.read_after(&ops[j], src) != Some(None) {
        return None;
    }
    let use_line = frame.read_after_addr(site, src).flatten()?;
    // A dead use: `y = <reads of src>` with `y` read nowhere, and nothing called on the way.
    if let Value::Set(y, rhs) = ops[j].unspan()
        && *y != src
        && !function.is_argument(*y)
        && !def_body
            .code
            .any_node(&mut |n| matches!(n, Value::Var(x) if x == y))
        && calls_or_leaves(rhs, data) == (false, false)
    {
        return Some(CopyRewrite::DropDead { use_line, var: *y });
    }
    // A reorder: the use moves above the copy.  Nothing between them (the copy included)
    // writes what the use reads, the use writes nothing they name, no statement involved
    // leaves the list, and at most one side calls anything.
    let between = &ops[i..j];
    let (use_calls, use_leaves) = calls_or_leaves(&ops[j], data);
    let mut between_calls = false;
    for op in between {
        let (c, l) = calls_or_leaves(op, data);
        if l {
            return None;
        }
        between_calls |= c;
    }
    if use_leaves || (use_calls && between_calls) {
        return None;
    }
    let use_ops = std::slice::from_ref(&ops[j]);
    let use_names = named_vars(use_ops);
    if written_closure(between, data, function)
        .iter()
        .any(|v| *v != src && use_names.contains(v))
    {
        return None;
    }
    let between_names = named_vars(between);
    if written_closure(use_ops, data, function)
        .iter()
        .any(|v| between_names.contains(v))
    {
        return None;
    }
    Some(CopyRewrite::Reorder { use_line })
}

/// @PLN90 W5 — the ENFORCED copy lint (`LOFT_WARN_COPIES`). Routes every **Avoidable** unbound
/// structure copy (a still-live value duplicated where a borrow/move would remove it — the
/// worklist) through the normal `Level::Warning` diagnostics channel, so it surfaces during a
/// normal compile with a source location, the copied type, and the `&`/restructure hint. `Forced`
/// (required as written) and `Implicit`/`Eliminated`/`Internal` stay silent here — only the
/// actionable set warns. Shares the survival-split verdict with `report_copies`; a no-op unless
/// `warn_copies_enabled()`. Populates `diags`; the caller renders them with the other diagnostics.
pub fn warn_copies(data: &Data, diags: &mut crate::diagnostics::Diagnostics, fallback_file: &str) {
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) {
            continue;
        }
        crate::data::checkpoint_def("lints/copies", data, d_nr);
        let mut lease_frame: Option<crate::lease::Frame> = None;
        for r in analyze_fn_survival(
            d_nr,
            &def_body.code,
            &def_body.variables,
            data,
            env_tier(),
            true,
        )
        .0
        {
            // Only survival-split (source-duplicating) copies are user-facing, and only the
            // Avoidable class is the actionable worklist — mirror `report_copies`'s filter.
            if !r.survival || !matches!(r.class, CopyClass::Avoidable) {
                continue;
            }
            // @PLN164 B2 — a copy `place_result` will turn into a relocation is no copy to
            // report: on the program path this lint reads the parser's IR, before the scope
            // pass decides, so it asks the deciding pass for its verdict in preview.
            if r.source != u16::MAX && crate::place_result::admits(data, d_nr, r.source) {
                continue;
            }
            // @FR-H-Move — an owned droppable placed into a structure MOVES, read off the line
            // whatever follows it; the byte copy here IS that move (its source is not released
            // a second time), so "still used after this point, so it could not be moved" was
            // false at every such site — a read in the same literal, a move under one branch
            // and a read on the other (loft#2039).
            if r.source != u16::MAX
                && data.type_owns_droppable_anywhere(def_body.variables.tp(r.source).base())
                && lease_frame
                    .get_or_insert_with(|| crate::lease::Frame::new(data, def, def_body))
                    .written_var_verdict(r.source, crate::lease::Placement::Structure)
                    == crate::lease::Lease::Move
            {
                continue;
            }
            // loft#2342 — "still used after this point" is a PATH question: a read in an arm
            // exclusive with the copy's, or one after the source is assigned again (a loop's
            // next turn included), is not a later use.  The liveness pass follows the paths;
            // where none reads the source after the copy there is nothing to advise.  And a
            // copy is advised only with a rewrite usable at its site — the later use moved
            // above the copy, or a dead one dropped; with neither, the copy is necessary as
            // written and there is nothing to say (DIAGNOSTICS.md § Fix lines).
            let rewrite = if r.source != u16::MAX && r.site != 0 {
                let frame = lease_frame
                    .get_or_insert_with(|| crate::lease::Frame::new(data, def, def_body));
                let Some(rw) = site_rewrite(data, def, def_body, frame, &r) else {
                    continue;
                };
                Some(rw)
            } else {
                None
            };
            let ty = if r.source == u16::MAX {
                "a structure".to_string()
            } else {
                data.display_type_name(def_body.variables.tp(r.source))
            };
            // The copy op carries no span; it borrows the nearest span or (S5.2) the enclosing
            // line marker. A line-only fallback has an empty `file`, and the file that line
            // belongs to is the one THIS DEFINITION was parsed from — not the entry file.
            // Pairing a dependency's line number with the consumer's path is a real line in
            // the wrong file, so it lands on whatever happens to sit there: a comment or a
            // `const`. `fallback_file` is
            // the last resort, for a definition carrying no position either.
            let def_file = if def.position.file.is_empty() {
                fallback_file
            } else {
                def.position.file.as_str()
            };
            // When even the line is unknown, fall back to line 0 + the fn name.
            let (file, line, col) = r.loc.as_ref().map_or((def_file, 0, 0), |p| {
                let f = if p.file.is_empty() {
                    def_file
                } else {
                    p.file.as_str()
                };
                (f, p.line, p.pos)
            });
            let where_ = if r.loc.is_some() {
                String::new()
            } else {
                format!(" in `{}`", def.name)
            };
            // Name the LEVER, not the analysis. "a borrow/move would avoid this copy" is true
            // and useless to an author: they wrote no copy and cannot write a borrow. What
            // they CAN do is measured (@PLN130 F5) — both of these take the row to zero:
            //
            //   src = [1,2,3]; h = Holder { v: src }; use(src)   <- copies
            //   src = [1,2,3]; h = Holder { v: src };            <- move, no copy
            //   h = Holder { v: [1,2,3] };                       <- built in place, no copy
            //
            // So the message names the surviving variable and the two ways out. Advice, not
            // Warning: the program is CORRECT, it just pays a copy — and the repo rule is
            // that a diagnostic gates only when ignoring it can produce a wrong result.
            let src_name = if r.source == u16::MAX {
                String::new()
            } else {
                format!(" `{}`", def_body.variables.written_name(r.source))
            };
            let msg = match &rewrite {
                // No named source, so no fix attaches below — this branch KEEPS its
                // resolution in the prose. Handing the fix to `--explain` only works where
                // there is a fix to hand it to; stripping it here would leave the reader
                // with nothing at all (@PLN131).
                None => format!(
                    "copy of {ty}{where_} — the value is still in use after this point, so it \
                     could not be moved. Build it in place, or stop using the source \
                     afterwards, and the copy becomes a move"
                ),
                Some(
                    CopyRewrite::Reorder { use_line } | CopyRewrite::DropDead { use_line, .. },
                ) => {
                    format!(
                        "copy of {ty}{where_} —{src_name} is used again at line {use_line}, so it \
                         could not be moved"
                    )
                }
            };
            // @PLN131 prerequisite arc — the copy notice gets the FIRST code, because it is
            // the diagnostic the suggestions work builds on. The code is the frozen
            // identity a fix attaches to; the prose above stays free to improve.
            diags.add_at_coded(
                crate::diagnostics::Level::Advice,
                Some("avoidable-copy"),
                &msg,
                file,
                line,
                col,
            );

            // @PLN131 ship steps 1–2 — what to write instead: the one rewrite that holds here.
            if let Some(rw) = rewrite {
                copy_fix(diags, def_body, &r, &rw);
            }
        }
    }
}

/// The rewrite usable at the copy `r` of a named source, or `None` when the notice says nothing
/// there: no path reads the source after the copy (a move), or no rewrite holds (a necessary
/// copy).  `LOFT_TRACE_COPY_ADVICE=1` names each silenced site and why.
fn site_rewrite(
    data: &Data,
    def: &crate::data::Definition,
    def_body: &crate::data::Body,
    frame: &crate::lease::Frame,
    r: &VerdictRow,
) -> Option<CopyRewrite> {
    let trace = |why: &str| {
        if crate::env_once!(std::env::var_os("LOFT_TRACE_COPY_ADVICE").is_some()) {
            eprintln!(
                "copy-advice: {}:{} `{}` {why}",
                r.loc
                    .as_ref()
                    .map(|p| p.file.as_str())
                    .filter(|f| !f.is_empty())
                    .unwrap_or(def.position.file.as_str()),
                r.loc.as_ref().map_or(0, |p| p.line),
                def_body.variables.name(r.source)
            );
        }
    };
    if frame.read_after_addr(r.site, r.source) == Some(None) {
        trace("silent: no path reads it after the copy");
        return None;
    }
    let rw = copy_rewrite(data, def_body, frame, r.site, r.source);
    if rw.is_none() {
        trace("silent: no rewrite usable here — the copy is necessary");
    }
    rw
}

/// The fix line of the copy notice just added: the rewrite `rw` usable at the copy `r`.
fn copy_fix(
    diags: &mut crate::diagnostics::Diagnostics,
    def_body: &crate::data::Body,
    r: &VerdictRow,
    rw: &CopyRewrite,
) {
    let copy_line = r.loc.as_ref().map_or(0, |p| p.line);
    let (kind, title, condition) = match *rw {
        CopyRewrite::Reorder { use_line } => {
            let name = def_body.variables.name(r.source);
            // Conditional: the analysis proves no variable conflict between the two
            // statements, not what the author MEANT by their order.
            let (title, condition) = if use_line == copy_line {
                (
                    format!("move the statement that reads `{name}` again above the copy"),
                    "the two statements may run in the other order".to_string(),
                )
            } else {
                (
                    format!("move line {use_line} above line {copy_line}"),
                    format!("line {use_line} does not need line {copy_line} to run first"),
                )
            };
            (
                crate::diagnostics::FixKind::Conditional,
                title,
                Some(condition),
            )
        }
        CopyRewrite::DropDead { use_line, var } => (
            crate::diagnostics::FixKind::Mechanical,
            format!(
                "drop line {use_line} — `{}` is never read",
                def_body.variables.name(var)
            ),
            None,
        ),
    };
    diags.fix_last(crate::diagnostics::Fix {
        kind,
        title,
        condition,
        edit: None,
        concept: "move",
        concept_ref: "@F106",
    });
}

/// @PLN90 Step 5 — the USER-FACING copy report (`LOFT_REPORT_COPIES` / `--report-copies`).
///
/// Unlike `dump_all` (the raw developer trace), this surfaces ONLY the *unbound* structure
/// copies the user can act on — `Avoidable` (a borrow/move would remove it — the worklist) and
/// `Forced` (required as written, informational) — each with a source location, the copied
/// type, and a fix hint, followed by a rollup and the ranked Avoidable worklist. `Implicit`
/// (moves / literals) and `Internal` (compiler-generated sources) are excluded — they are not
/// the user's to fix. Diagnostic only; called from `scopes::check`, a no-op unless enabled.
pub fn report_copies(data: &Data) {
    if !crate::keys::report_copies_enabled() {
        return;
    }
    struct Row {
        fname: String,
        loc: String,
        ty: String,
        avoidable: bool,
        reason: &'static str,
    }
    let mut rows: Vec<Row> = Vec::new();
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) {
            continue;
        }
        for r in analyze_fn(d_nr, &def_body.code, &def_body.variables, data, env_tier()).0 {
            // Only survival-split copies (source duplications) are user-facing; the var-buffer /
            // return-buffer copies are a separate elision class (and where the stdlib's copies
            // land — the survival baseline is 0), kept to the developer dump.
            if !r.survival {
                continue;
            }
            let avoidable = match r.class {
                CopyClass::Avoidable => true,
                CopyClass::Forced => false,
                // Eliminated / Implicit (move, literal) / Internal (compiler-gen) — not the
                // user's to act on.
                _ => continue,
            };
            // S5.2 — a line-only fallback carries an empty `file` (the copy sat under no span);
            // render it as `line N` rather than the raw `:N:0`.
            let loc = r.loc.as_ref().map_or_else(
                || "<location unknown>".to_string(),
                |p| {
                    if p.file.is_empty() {
                        format!("line {}", p.line)
                    } else {
                        p.to_string()
                    }
                },
            );
            let ty = if r.source == u16::MAX {
                "a structure".to_string()
            } else if r.projection {
                format!(
                    "a field of {}",
                    data.display_type_name(def_body.variables.tp(r.source))
                )
            } else {
                data.display_type_name(def_body.variables.tp(r.source))
            };
            rows.push(Row {
                fname: def.name.clone(),
                loc,
                ty,
                avoidable,
                reason: r.reason,
            });
        }
    }

    eprintln!(
        "loft copy report — unbound structure copies (a copy the alias-default did not make silently)"
    );
    if rows.is_empty() {
        eprintln!("  none — every structure copy is a move, a literal, or already borrowed.");
        return;
    }
    for row in &rows {
        let tag = if row.avoidable {
            "avoidable"
        } else {
            "forced "
        };
        eprintln!(
            "  {}  fn {}  copies {}  [{tag}]  {}",
            row.loc, row.fname, row.ty, row.reason
        );
    }
    let avoidable = rows.iter().filter(|r| r.avoidable).count();
    let forced = rows.len() - avoidable;
    eprintln!(
        "  ── {} unbound {}: {avoidable} avoidable, {forced} forced (moves & literals are silent)",
        rows.len(),
        if rows.len() == 1 { "copy" } else { "copies" }
    );
    if avoidable > 0 {
        eprintln!("  Avoidable — a `&` borrow or a small restructure would remove these:");
        for row in rows.iter().filter(|r| r.avoidable) {
            eprintln!("    {}  {}", row.loc, row.ty);
        }
    }
}

/// @PLN103 (temporal extension) — static free-before-dependent-read detector.
///
/// The `--show-ownership` overlay classifies WHO owns each store, but the verdict is
/// temporal-agnostic: it renders identically whether a store's `OpFreeRef` lands
/// before or after the last read of a view into it. The captured-group element-access
/// UAF (`plans/captured-group-elem-uaf.md`) was invisible to it for exactly that
/// reason — the correct and the use-after-free lowering share every ownership verdict.
/// This walk adds the missing temporal check.
///
/// Invariant enforced: along each straight-line path of the committed IR, an
/// `OpFreeRef(S)` must not be followed by a genuine READ of any binding `B` whose
/// static deps include `S` (`B` is a live view into the freed store), unless `S` is
/// re-allocated (`OpDatabase(S)`) between the free and the read.
///
/// Returns `(store, via)` pairs — the freed store var and the view read after it —
/// sorted + deduped. Empty = clean. Conservative by construction (branch state is
/// intersected at joins; only an UNCONDITIONAL `OpFreeRef` frees), so it under-reports
/// rather than false-positives.
pub fn free_before_dependent_read(data: &Data, d_nr: u32) -> Vec<(u16, u16)> {
    let def_body = data.body(d_nr);
    let vars = &def_body.variables;
    let free_ref = data.def_nr("OpFreeRef");
    let op_db = data.def_nr("OpDatabase");
    // Reverse map: store var `S` -> bindings `B` that VIEW `S`, TRANSITIVELY. A view
    // of a view keeps `S` live through an intermediate local — a nested `match arg {…}`
    // binds `_match_subj_2 = arg`, and `arg` deps `__vdb_1`, so a deref of
    // `_match_subj_2` reads `__vdb_1`. A single-hop map misses it (`arg` is only
    // bare-MOVED into `_match_subj_2`, never deref'd), so walk the dep graph to a
    // fixpoint — the same closure `scopes::transitive_depers` uses for reclaim.
    // Skip marker deps (the u16::MAX one-buffer sentinel, the 0x8000 callee-frame tag)
    // and self-deps (work-refs carry their own var in the dep list).
    let n = vars.count();
    let direct = |b: u16| -> Vec<u16> {
        vars.tp(b)
            .depend()
            .into_iter()
            .filter(|&d| d != u16::MAX && d & 0x8000 == 0 && d != b)
            .collect::<Vec<u16>>()
    };
    let mut reaches: Vec<HashSet<u16>> = (0..n).map(|b| direct(b).into_iter().collect()).collect();
    loop {
        let mut changed = false;
        for b in 0..n as usize {
            for m in reaches[b].iter().copied().collect::<Vec<u16>>() {
                if (m as usize) < n as usize {
                    for a in reaches[m as usize].iter().copied().collect::<Vec<u16>>() {
                        if reaches[b].insert(a) {
                            changed = true;
                        }
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    let mut dependents: HashMap<u16, Vec<u16>> = HashMap::default();
    for b in 0..n {
        for &s in &reaches[b as usize] {
            dependents.entry(s).or_default().push(b);
        }
    }
    if dependents.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(u16, u16)> = Vec::new();
    let mut freed: HashSet<u16> = HashSet::default();
    scan_uaf(
        &def_body.code,
        &mut freed,
        &dependents,
        free_ref,
        op_db,
        &mut out,
    );
    out.sort_unstable();
    out.dedup();
    out
}

fn scan_uaf(
    node: &Value,
    freed: &mut HashSet<u16>,
    dependents: &HashMap<u16, Vec<u16>>,
    free_ref: u32,
    op_db: u32,
    out: &mut Vec<(u16, u16)>,
) {
    match node.unspan() {
        Value::Block(bl) | Value::Loop(bl) => {
            for op in &bl.operators {
                scan_uaf(op, freed, dependents, free_ref, op_db, out);
            }
        }
        Value::Insert(ops) => {
            for op in ops {
                scan_uaf(op, freed, dependents, free_ref, op_db, out);
            }
        }
        Value::If(c, t, e) => {
            scan_uaf(c, freed, dependents, free_ref, op_db, out);
            let mut ft = freed.clone();
            scan_uaf(t, &mut ft, dependents, free_ref, op_db, out);
            let mut fe = freed.clone();
            scan_uaf(e, &mut fe, dependents, free_ref, op_db, out);
            // Definitely-freed after the join = freed on BOTH branches. A store freed
            // on only one path is live on the other, so it is NOT carried as freed.
            *freed = ft.intersection(&fe).copied().collect();
        }
        Value::Return(inner) | Value::Drop(inner) | Value::Yield(inner) => {
            scan_uaf(inner, freed, dependents, free_ref, op_db, out);
        }
        Value::Call(op, args) if *op == free_ref => {
            if let Some(Value::Var(s)) = args.first().map(Value::unspan) {
                freed.insert(*s);
            }
        }
        Value::Call(op, args) if *op == op_db => {
            if let Some(Value::Var(s)) = args.first().map(Value::unspan) {
                freed.remove(s); // re-allocated — the store is live again
            }
        }
        // Any other op is a read-leaf for this walk: it neither frees/allocs a store
        // nor branches, so check whether it DEREFERENCES a view of a freed store.
        other => check_reads(other, freed, dependents, out),
    }
}

fn check_reads(
    node: &Value,
    freed: &HashSet<u16>,
    dependents: &HashMap<u16, Vec<u16>>,
    out: &mut Vec<(u16, u16)>,
) {
    if freed.is_empty() {
        return;
    }
    for &s in freed {
        if let Some(views) = dependents.get(&s) {
            for &b in views {
                if deref_read(node, b, false) {
                    out.push((s, b));
                }
            }
        }
    }
}

/// True when `node` DEREFERENCES var `target` — reads the CONTENTS of its store,
/// as opposed to merely delivering the reference. The distinction is what separates
/// a real use-after-free from a benign stale dep:
///
///   * A bare `Var(target)` in a DELIVERY position — `return v`, `x = v` (a move),
///     a block tail — hands the *reference* on. The ownership / retbuf machinery
///     moves it safely, so a stale dep on an already-freed store there is NOT a UAF
///     (the return-hoist `__ret_N` false positives, `85-...` / `562-...`).
///   * `target` consumed inside a `Call` (`OpGetVector(v, …)`, `OpGetText(…v…)`, a
///     fn arg) reads the store's contents — a genuine deref that IS a UAF once the
///     store is freed (the captured-group `arg[0]` access).
///
/// So a bare `Var` only counts when it is already inside a call (`in_call`); the
/// inherently-dereferencing slots (`TupleGet` / `CallRef` / `Iter` / `FnRef` /
/// always count. Write targets (`Set`/`TuplePut` LHS) never do —
/// `for_each_child` restricts those to their RHS.
fn deref_read(node: &Value, target: u16, in_call: bool) -> bool {
    let n = node.unspan();
    let hit = match n {
        Value::Var(x) => in_call && *x == target,
        Value::TupleGet(x, _) | Value::FnRefDnr(x) => *x == target,
        Value::CallRef(x, _) | Value::Iter(x, _, _, _) => *x == target,
        Value::FnRef(_, w, _) => *w == target,
        _ => false,
    };
    if hit {
        return true;
    }
    // A Call / CallRef consumes its arguments, so a bare `Var` beneath one is a read.
    let child_in_call = in_call || matches!(n, Value::Call(_, _) | Value::CallRef(_, _));
    let mut found = false;
    n.for_each_child(&mut |c| {
        if !found && deref_read(c, target, child_in_call) {
            found = true;
        }
    });
    found
}

#[cfg(test)]
mod uaf_overlay_tests {
    //! Injected-fault controls for the free-before-dependent-read walk (`scan_uaf`),
    //! parser-free so the positive control does not depend on the compiler still
    //! EMITTING the bug (the materialisation fix removed the only real-code trigger).
    use super::{HashMap, HashSet, check_reads, scan_uaf};
    use crate::data::{Type, Value, v_block};

    // Arbitrary op-numbers for the walk; the walk only compares against these.
    const FREE_REF: u32 = 100;
    const OP_DB: u32 = 101;
    const GETTER: u32 = 200; // stands in for OpGetVector / OpGetField / OpGetText

    fn deps(store: u16, view: u16) -> HashMap<u16, Vec<u16>> {
        let mut d = HashMap::default();
        d.insert(store, vec![view]);
        d
    }
    fn run(code: &Value, dependents: &HashMap<u16, Vec<u16>>) -> Vec<(u16, u16)> {
        let mut freed = HashSet::default();
        let mut out = Vec::new();
        scan_uaf(code, &mut freed, dependents, FREE_REF, OP_DB, &mut out);
        out.sort_unstable();
        out.dedup();
        out
    }
    fn free(s: u16) -> Value {
        Value::Call(FREE_REF, vec![Value::Var(s)])
    }
    fn deref(v: u16) -> Value {
        Value::Call(GETTER, vec![Value::Var(v)])
    }

    /// POSITIVE control — a deref of view `B` AFTER `OpFreeRef(S)` (S ∈ deps(B)) is flagged.
    #[test]
    fn flags_deref_after_free() {
        let code = v_block(vec![free(10), deref(3)], Type::Void, "body");
        assert_eq!(run(&code, &deps(10, 3)), vec![(10, 3)]);
    }

    /// NEGATIVE — a bare `Var` DELIVERY (`return b`) after the free is a safe move, not a deref.
    #[test]
    fn silent_on_bare_delivery_after_free() {
        let code = v_block(
            vec![free(10), Value::Return(Box::new(Value::Var(3)))],
            Type::Void,
            "body",
        );
        let unexpected = run(&code, &deps(10, 3));
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }

    /// NEGATIVE — a deref BEFORE the free is correctly ordered.
    #[test]
    fn silent_when_deref_precedes_free() {
        let code = v_block(vec![deref(3), free(10)], Type::Void, "body");
        let unexpected = run(&code, &deps(10, 3));
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }

    /// NEGATIVE — re-allocating the store (`OpDatabase(S)`) between free and deref clears it.
    #[test]
    fn silent_after_realloc() {
        let code = v_block(
            vec![free(10), Value::Call(OP_DB, vec![Value::Var(10)]), deref(3)],
            Type::Void,
            "body",
        );
        let unexpected = run(&code, &deps(10, 3));
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }

    /// NEGATIVE — a store freed on only ONE branch is live on the other; a deref after the
    /// join is not a definite UAF (branch state is intersected).
    #[test]
    fn silent_when_free_on_one_branch_only() {
        let code = v_block(
            vec![
                Value::If(
                    Box::new(Value::Var(0)),
                    Box::new(v_block(vec![free(10)], Type::Void, "then")),
                    Box::new(v_block(vec![], Type::Void, "else")),
                ),
                deref(3),
            ],
            Type::Void,
            "body",
        );
        let unexpected = run(&code, &deps(10, 3));
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }

    /// The `check_reads` leaf helper agrees with the walk on a lone deref.
    #[test]
    fn check_reads_matches_walk() {
        let mut freed = HashSet::default();
        freed.insert(10);
        let mut out = Vec::new();
        check_reads(&deref(3), &freed, &deps(10, 3), &mut out);
        assert_eq!(out, vec![(10, 3)]);
    }
}

/// @PLN35 — static return-source-free detector (sibling of `free_before_dependent_read`).
///
/// A record work-ref that the return value ALIASES (is transferred as) must not be freed
/// with a PLAIN `OpFreeRef` before the return — that hands the caller a freed store (35c
/// sub-class A: `[Kw { word }, ..] => LetS{…}` froze the returned `LetS` record). The
/// P4-records safe form is `OpFreeRefIfDistinct(S, ret)`, which is never a plain free and
/// so is not flagged. This class is invisible to `free_before_dependent_read`: the return
/// does not DEREFERENCE the store in-frame, it delivers a reference the caller reads.
///
/// Returns the freed return-source vars, sorted + deduped. Empty = clean.
pub fn return_source_freed(data: &Data, d_nr: u32) -> Vec<u16> {
    let def_body = data.body(d_nr);
    let sets = data.op_sets();
    let ops = FreeOps {
        fr: std::sync::Arc::clone(&sets.unconditional_ref_frees),
        ft: sets.text_free,
        fif: std::sync::Arc::clone(&sets.conditional_ref_frees),
        db: data.def_nr("OpDatabase"),
    };
    let mut out: Vec<u16> = Vec::new();
    let mut freed: HashSet<u16> = HashSet::default();
    scan_rsf(&def_body.code, &def_body.code, &ops, &mut freed, &mut out);
    out.sort_unstable();
    out.dedup();
    out
}

/// loft#759 — the `&`-parameter twin of [`return_source_freed`].
///
/// A callee has exactly two ways to hand a heap value to its caller: a `return`, and a
/// write through a `&` parameter. `return_source_freed` covers the first; without this
/// the second was asserted nowhere, which is how a `&File` rebind shipped freeing the
/// record its caller went on writing through.
///
/// The shape: a work-ref buffer `__ref_N` is passed to a call whose result is published
/// through a `&` parameter. No deep copy stands between the two — codegen writes the
/// returned `DbRef` straight into the caller's slot — so whenever the callee returns the
/// buffer it was handed, `__ref_N` IS what the caller now holds, and a plain
/// `OpFreeRef(__ref_N)` after that publish frees the caller's record.
///
/// `OpFreeRefIfDistinct(__ref_N, f)` is the safe form (`scan_set` pairs it) and is not
/// flagged, nor is a store re-allocated by `OpDatabase` after the publish.
///
/// The publish set is a MAY-alias union across branches: a buffer published on only one
/// arm of an `if` is still the caller's record on that arm, so a plain free after the
/// join is a real fault there. That is the mirror of `scan_rsf`'s intersection, which
/// tracks "definitely freed" rather than "may have escaped".
///
/// Returns the offending work-ref vars, sorted + deduped. Empty = clean.
pub fn ref_param_publish_freed(data: &Data, d_nr: u32) -> Vec<u16> {
    let def_body = data.body(d_nr);
    let sets = data.op_sets();
    let ops = FreeOps {
        fr: std::sync::Arc::clone(&sets.unconditional_ref_frees),
        ft: sets.text_free,
        fif: std::sync::Arc::clone(&sets.conditional_ref_frees),
        db: data.def_nr("OpDatabase"),
    };
    let mut out: Vec<u16> = Vec::new();
    let mut published: HashSet<u16> = HashSet::default();
    scan_rpf(
        &def_body.code,
        def_body.variables(),
        &ops,
        &mut published,
        &mut out,
    );
    out.sort_unstable();
    out.dedup();
    out
}

/// Is `v` a `&` parameter — a place a set writes THROUGH, into storage the caller owns?
fn is_ref_param(vars: &Function, v: u16) -> bool {
    v < vars.count() && matches!(vars.tp(v), Type::RefVar(_))
}

/// The work-ref buffers a call's argument list hands to the callee. Named by convention
/// (`__ref_N` / `__rref_N`), the same key `scan_set` pairs its witness off.
fn work_ref_args(rhs: &Value, vars: &Function, out: &mut Vec<u16>) {
    let Value::Call(_, args) = rhs.unspan() else {
        return;
    };
    for arg in args {
        let av = match arg.unspan() {
            Value::Var(av) | Value::Set(av, _) => *av,
            _ => continue,
        };
        if av < vars.count() {
            let n = vars.label(av);
            if n.starts_with("__ref_") || n.starts_with("__rref_") {
                out.push(av);
            }
        }
    }
}

/// Path-sensitive walk: track the work-ref buffers PUBLISHED through a `&` parameter on
/// the current path, and flag each one a plain `OpFreeRef` then frees.
fn scan_rpf(
    node: &Value,
    vars: &Function,
    ops: &FreeOps,
    published: &mut HashSet<u16>,
    out: &mut Vec<u16>,
) {
    match node.unspan() {
        Value::Block(bl) | Value::Loop(bl) => {
            for op in &bl.operators {
                scan_rpf(op, vars, ops, published, out);
            }
        }
        Value::Insert(items) => {
            for op in items {
                scan_rpf(op, vars, ops, published, out);
            }
        }
        Value::Set(v, rhs) => {
            scan_rpf(rhs, vars, ops, published, out);
            if is_ref_param(vars, *v) {
                let mut buffers = Vec::new();
                work_ref_args(rhs, vars, &mut buffers);
                published.extend(buffers);
            }
        }
        Value::If(c, t, e) => {
            scan_rpf(c, vars, ops, published, out);
            let mut pt = published.clone();
            scan_rpf(t, vars, ops, &mut pt, out);
            let mut pe = published.clone();
            scan_rpf(e, vars, ops, &mut pe, out);
            // MAY-alias: published on either arm is published for the free that follows.
            *published = pt.union(&pe).copied().collect();
        }
        Value::Call(d, args) if ops.fr.contains(d) => {
            if let Some(Value::Var(s)) = args.first().map(Value::unspan)
                && published.contains(s)
            {
                out.push(*s);
            }
        }
        Value::Call(d, args) if ops.fif.contains(d) || *d == ops.db => {
            // IfDistinct is the SAFE free; OpDatabase re-allocates — both end the alias.
            if let Some(Value::Var(s)) = args.first().map(Value::unspan) {
                published.remove(s);
            }
        }
        Value::Return(r) | Value::Drop(r) => scan_rpf(r, vars, ops, published, out),
        Value::Span(b) => scan_rpf(&b.1, vars, ops, published, out),
        _ => {}
    }
}

/// The scope-free / alloc op numbers the return-source walk keys off — read off
/// [`OpSets`], the one home of the free-op notion, so a new spelling reaches this walk too.
struct FreeOps {
    fr: std::sync::Arc<HashSet<u32>>, // the UNCONDITIONAL reference frees
    ft: u32,                          // OpFreeText
    fif: std::sync::Arc<HashSet<u32>>, // the witness-GUARDED frees (the SAFE conditional ones)
    db: u32,                          // OpDatabase (re-alloc)
}

/// Path-sensitive walk: track the stores plain-`OpFreeRef`-freed on the current path
/// (an `OpFreeRefIfDistinct` or a re-`OpDatabase` clears one), and at each `Return R`
/// flag any record `R` aliases that is currently in the freed set. Path-sensitive so a
/// plain free on a `return null` path (where the freed record is NOT the return) is not
/// a false positive — only a free of the store that IS the returned value is a bug.
fn scan_rsf(
    node: &Value,
    code: &Value,
    ops: &FreeOps,
    freed: &mut HashSet<u16>,
    out: &mut Vec<u16>,
) {
    match node.unspan() {
        Value::Block(bl) | Value::Loop(bl) => {
            for op in &bl.operators {
                scan_rsf(op, code, ops, freed, out);
            }
        }
        Value::Insert(items) => {
            for op in items {
                scan_rsf(op, code, ops, freed, out);
            }
        }
        Value::Set(_, rhs) => scan_rsf(rhs, code, ops, freed, out),
        Value::If(c, t, e) => {
            scan_rsf(c, code, ops, freed, out);
            let mut ft = freed.clone();
            scan_rsf(t, code, ops, &mut ft, out);
            let mut fe = freed.clone();
            scan_rsf(e, code, ops, &mut fe, out);
            *freed = ft.intersection(&fe).copied().collect();
        }
        Value::Call(d, args) if ops.fr.contains(d) => {
            if let Some(Value::Var(s)) = args.first().map(Value::unspan) {
                freed.insert(*s);
            }
        }
        Value::Call(d, args) if ops.fif.contains(d) || *d == ops.db => {
            // IfDistinct is the SAFE free; OpDatabase re-allocates — both clear the store.
            if let Some(Value::Var(s)) = args.first().map(Value::unspan) {
                freed.remove(s);
            }
        }
        Value::Return(r) | Value::Drop(r) => {
            let mut sources: HashSet<u16> = HashSet::default();
            let mut seen: HashSet<u16> = HashSet::default();
            ret_alias_sources(r, code, ops, &mut seen, &mut sources);
            for &s in &sources {
                if freed.contains(&s) {
                    out.push(s);
                }
            }
        }
        Value::Span(b) => scan_rsf(&b.1, code, ops, freed, out),
        _ => {}
    }
}

fn is_free_op(node: &Value, fops: &FreeOps) -> bool {
    matches!(node.unspan(), Value::Call(d, _) if fops.fr.contains(d) || *d == fops.ft || fops.fif.contains(d))
}

/// The last op of a sequence that carries the block's VALUE — skipping trailing
/// scope-exit frees and `Line` markers (the same rule as `scopes::last_non_free_result`).
fn last_value_op<'a>(ops: &'a [Value], fops: &FreeOps) -> Option<&'a Value> {
    ops.iter()
        .rev()
        .find(|op| !is_free_op(op, fops) && !matches!(op.unspan(), Value::Line(_)))
}

/// Collect the record work-refs the return value aliases: a returned `Var` is traced
/// through its last `Set` to the RHS (the arm Objects), a returned `If` unions both arms,
/// a block yields its last value op. A var with no `Set` assignment is a leaf source
/// (a directly-built work-ref or a param — harmless if not actually freed).
fn ret_alias_sources(
    node: &Value,
    code: &Value,
    fops: &FreeOps,
    seen: &mut HashSet<u16>,
    out: &mut HashSet<u16>,
) {
    match node.unspan() {
        Value::Var(v) => {
            if seen.insert(*v) {
                if let Some(rhs) = last_set_rhs(*v, code) {
                    ret_alias_sources(rhs, code, fops, seen, out);
                } else {
                    out.insert(*v);
                }
            }
        }
        Value::If(_, t, e) => {
            ret_alias_sources(t, code, fops, seen, out);
            ret_alias_sources(e, code, fops, seen, out);
        }
        Value::Block(bl) | Value::Loop(bl) => {
            if let Some(l) = last_value_op(&bl.operators, fops) {
                ret_alias_sources(l, code, fops, seen, out);
            }
        }
        Value::Insert(ops) => {
            if let Some(l) = last_value_op(ops, fops) {
                ret_alias_sources(l, code, fops, seen, out);
            }
        }
        Value::Span(b) => ret_alias_sources(&b.1, code, fops, seen, out),
        _ => {}
    }
}

/// The RHS of the LAST `Set(v, rhs)` for var `v` anywhere in `code` (pre-order; later
/// wins). Explicit recursion rather than `for_each_child` — the callback form cannot
/// escape a `&'a` reference to the RHS.
fn last_set_rhs<'a>(v: u16, code: &'a Value) -> Option<&'a Value> {
    let mut found: Option<&'a Value> = None;
    collect_last_set(v, code, &mut found);
    found
}

fn collect_last_set<'a>(v: u16, node: &'a Value, found: &mut Option<&'a Value>) {
    match node {
        Value::Set(t, rhs) => {
            // Skip the hoisted null-init `Set(v, Null)`: a record work-ref is BUILT by
            // `OpDatabase` (a Call, not a Set), and its only `Set` is the declaration
            // `= null`. Tracing through that loses the build and drops the source (35c).
            // The last NON-null Set is the real value (`__ret_1 = if{…}`).
            if *t == v && !matches!(rhs.unspan(), Value::Null) {
                *found = Some(rhs);
            }
            collect_last_set(v, rhs, found);
        }
        Value::Block(bl) | Value::Loop(bl) => {
            for o in &bl.operators {
                collect_last_set(v, o, found);
            }
        }
        Value::Insert(ops)
        | Value::Call(_, ops)
        | Value::CallRef(_, ops)
        | Value::Tuple(ops)
        | Value::Parallel(ops) => {
            for o in ops {
                collect_last_set(v, o, found);
            }
        }
        Value::If(c, t, e) => {
            collect_last_set(v, c, found);
            collect_last_set(v, t, found);
            collect_last_set(v, e, found);
        }
        Value::Return(inner)
        | Value::Drop(inner)
        | Value::Yield(inner)
        | Value::TuplePut(_, _, inner) => collect_last_set(v, inner, found),
        Value::Iter(_, a, b, c) => {
            collect_last_set(v, a, found);
            collect_last_set(v, b, found);
            collect_last_set(v, c, found);
        }
        Value::Span(b) => collect_last_set(v, &b.1, found),
        _ => {}
    }
}

#[cfg(test)]
mod return_source_tests {
    //! Injected-fault controls for the path-sensitive return-source-free walk (`scan_rsf`),
    //! parser-free — the compiler no longer emits the bug, so the positive control must be
    //! synthetic. Op-numbers are arbitrary; the walk only compares against them.
    use super::{FreeOps, HashSet, scan_rsf};
    use crate::data::{Type, Value, v_block, v_if, v_set};

    const FR: u32 = 100;
    const FT: u32 = 101;
    const FIF: u32 = 102;
    const DB: u32 = 103;
    fn ops() -> FreeOps {
        FreeOps {
            fr: std::sync::Arc::new(HashSet::from_iter([FR])),
            ft: FT,
            fif: std::sync::Arc::new(HashSet::from_iter([FIF])),
            db: DB,
        }
    }
    fn run(code: &Value) -> Vec<u16> {
        let mut out = Vec::new();
        let mut freed = HashSet::default();
        scan_rsf(code, code, &ops(), &mut freed, &mut out);
        out.sort_unstable();
        out.dedup();
        out
    }
    fn free(s: u16) -> Value {
        Value::Call(FR, vec![Value::Var(s)])
    }
    fn free_if(s: u16, r: u16) -> Value {
        Value::Call(FIF, vec![Value::Var(s), Value::Var(r)])
    }
    fn ret(v: u16) -> Value {
        Value::Return(Box::new(Value::Var(v)))
    }
    // A record work-ref built into a block that yields it (the arm `Object`).
    fn obj(v: u16) -> Value {
        v_block(vec![Value::Var(v)], Type::Void, "Object")
    }

    /// POSITIVE — `ret` aliases {1,2}; both plain-freed before `return ret` (the 35c bug).
    #[test]
    fn flags_plain_free_of_return_source() {
        let code = v_block(
            vec![
                v_set(10, v_if(Value::Var(0), obj(1), obj(2))),
                free(1),
                free(2),
                ret(10),
            ],
            Type::Void,
            "body",
        );
        assert_eq!(run(&code), vec![1, 2]);
    }

    /// NEGATIVE — `OpFreeRefIfDistinct` is the safe conditional free (post-fix shape).
    #[test]
    fn silent_on_free_if_distinct() {
        let code = v_block(
            vec![
                v_set(10, v_if(Value::Var(0), obj(1), obj(2))),
                free_if(1, 10),
                free_if(2, 10),
                ret(10),
            ],
            Type::Void,
            "body",
        );
        let unexpected = run(&code);
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }

    /// NEGATIVE — path-sensitive: a plain free on a `return null` path (the freed record is
    /// NOT the return there) is safe — the 497/98 false-positive shape.
    #[test]
    fn silent_when_other_path_returns_it() {
        let code = v_block(
            vec![v_if(
                Value::Var(0),
                v_block(vec![free_if(2, 1), ret(1)], Type::Void, "then"),
                v_block(
                    vec![free(1), free(2), Value::Return(Box::new(Value::Null))],
                    Type::Void,
                    "else",
                ),
            )],
            Type::Void,
            "body",
        );
        let unexpected = run(&code);
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }

    /// NEGATIVE — re-`OpDatabase` between the free and the return clears it.
    #[test]
    fn silent_after_realloc_before_return() {
        let code = v_block(
            vec![free(1), Value::Call(DB, vec![Value::Var(1)]), ret(1)],
            Type::Void,
            "body",
        );
        let unexpected = run(&code);
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }
}

#[cfg(test)]
mod ref_param_publish_tests {
    //! Injected-fault controls for the `&`-publish walk (`scan_rpf`, loft#759). The
    //! compiler no longer emits the bug, so the positive control is synthetic — without
    //! one, "no findings" would read the same whether the walk is clean or blind.
    use super::{FreeOps, scan_rpf};
    use crate::data::{Deps, Type, Value, v_block, v_if, v_set};
    use crate::variables::Function;
    use std::collections::HashSet;

    const FR: u32 = 100;
    const FT: u32 = 101;
    const FIF: u32 = 102;
    const DB: u32 = 103;
    const CALLEE: u32 = 200;

    fn ops() -> FreeOps {
        FreeOps {
            fr: std::sync::Arc::new(HashSet::from_iter([FR])),
            ft: FT,
            fif: std::sync::Arc::new(HashSet::from_iter([FIF])),
            db: DB,
        }
    }

    /// `f` (var 0) is a `&Rec` parameter, `__ref_1` (var 1) the work-ref buffer, and
    /// `loc` (var 2) a plain local of the same record type — the a1-vs-a2 contrast.
    fn vars() -> Function {
        let rec = Type::Reference(1, Deps::none());
        let mut f = Function::new("reb", "t.loft");
        f.add_temp_var("f", &Type::RefVar(Box::new(rec.clone())));
        f.add_temp_var("__ref_1", &rec);
        f.add_temp_var("loc", &rec);
        f
    }

    fn run(code: &Value) -> Vec<u16> {
        let mut out = Vec::new();
        let mut published = HashSet::default();
        scan_rpf(code, &vars(), &ops(), &mut published, &mut out);
        out.sort_unstable();
        out.dedup();
        out
    }

    /// `<target> = callee(__ref_1)` — the publish.
    fn publish(target: u16) -> Value {
        v_set(target, Value::Call(CALLEE, vec![Value::Var(1)]))
    }
    fn free(s: u16) -> Value {
        Value::Call(FR, vec![Value::Var(s)])
    }
    fn free_if(s: u16, w: u16) -> Value {
        Value::Call(FIF, vec![Value::Var(s), Value::Var(w)])
    }

    /// POSITIVE — published through the `&`, then plain-freed: the loft#759 shape.
    #[test]
    fn flags_plain_free_after_ref_param_publish() {
        let code = v_block(vec![publish(0), free(1)], Type::Void, "body");
        assert_eq!(run(&code), vec![1]);
    }

    /// NEGATIVE — `OpFreeRefIfDistinct` is the safe form the fix emits.
    #[test]
    fn silent_on_free_if_distinct() {
        let code = v_block(vec![publish(0), free_if(1, 0)], Type::Void, "body");
        let unexpected = run(&code);
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }

    /// NEGATIVE — the same call assigned to a LOCAL deep-copies into a store the local
    /// owns, so the buffer is genuinely this frame's to free (matrix cell a1).
    #[test]
    fn silent_when_target_is_a_local() {
        let code = v_block(vec![publish(2), free(1)], Type::Void, "body");
        let unexpected = run(&code);
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }

    /// POSITIVE — published on ONE arm only. MAY-alias: the free after the join still
    /// hits the caller's record on the arm that published (matrix cell c1).
    #[test]
    fn flags_free_after_conditional_publish() {
        let code = v_block(
            vec![v_if(Value::Var(9), publish(0), Value::Null), free(1)],
            Type::Void,
            "body",
        );
        assert_eq!(run(&code), vec![1]);
    }

    /// NEGATIVE — nothing published at all; a bare buffer free is the normal shape.
    #[test]
    fn silent_without_a_publish() {
        let code = v_block(vec![free(1)], Type::Void, "body");
        let unexpected = run(&code);
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }
}

/// `(H-Copy-Lease)` — run `OpCopy` on the new structure every copy of a leasing type makes.
/// Enforces @FR-H-Copy-Lease.
///
/// The copies are the census's (`drop_copy_census`): the one walk that sees every copy site with
/// its `(H-Move)` verdict, proved complete against what both generators emit (`copy_manifest`).
/// A site with a copy verdict on a type whose every droppable declares `OpCopy` gets the type's
/// copy cascade called on the new structure as the statement right after the copy — in the IR,
/// so both backends run it.  A move, the scope pass's `__disp_` snapshot and an elided copy have
/// no copy verdict and run nothing.
///
/// Runs at the end of the scope pass, over `fresh`, the functions that pass is checking.  Also
/// idempotent: a copy already followed by its call is left alone.
pub fn lease_calls(data: &mut Data, fresh: &[u32]) {
    if !(0..data.definitions()).any(|d| {
        data.def(d).def_type == DefType::Function
            && data.def(d).name.ends_with(crate::data::Data::COPY_SUFFIX)
    }) {
        return;
    }
    let copy_d = data.def_nr("OpCopyRecord");
    for &d_nr in fresh {
        if !matches!(data.def(d_nr).def_type, DefType::Function) {
            continue;
        }
        let sites = {
            let def = data.def(d_nr);
            let def_body = data.body(d_nr);
            let mut cx = Census {
                data,
                d_nr,
                func: &def_body.variables,
                frame: crate::lease::Frame::new(data, def, def_body),
                fname: &def.name,
                copy_d,
                op_append: data.def_nr("OpAppendVector"),
                returned: (!def.returned_ref
                    && data.type_owns_droppable_anywhere(def.returned.base()))
                .then(|| data.display_type_name(&def.returned)),
                whole_tuple: None,
                rhs_of: None,
                placement: crate::lease::Placement::Structure,
                blocks: Vec::new(),
                line: 0,
                pos: None,
                refusals: Vec::new(),
                sites: 0,
                pending_site: None,
                pending_fresh: false,
                pending_tail: None,
                lease_sites: Vec::new(),
                quiet: true,
            };
            cx.scan(&def_body.code);
            cx.lease_sites
        };
        if sites.is_empty() {
            continue;
        }
        let mut code = std::mem::replace(&mut data.bodies[d_nr as usize].code, Value::Null);
        insert_lease_calls(&mut code, &sites);
        data.bodies[d_nr as usize].code = code;
    }
}

/// Insert each lease site's call as the statement after its copy, where it is not there already.
fn insert_lease_calls(node: &mut Value, sites: &[(Value, Value)]) {
    node.for_each_child_mut(&mut |c| insert_lease_calls(c, sites));
    let list = match node {
        Value::Block(bl) | Value::Loop(bl) => &mut bl.operators,
        Value::Insert(items) => items,
        _ => return,
    };
    let old = std::mem::take(list);
    let mut i = 0;
    while i < old.len() {
        let item = &old[i];
        list.push(item.clone());
        if let Some((_, call)) = sites.iter().find(|(n, _)| n == item || n == item.unspan())
            && old.get(i + 1) != Some(call)
        {
            list.push(call.clone());
        }
        i += 1;
    }
}

/// @PLN107 S1 — observable dump of the dead-store access classification (value-observing
/// READS vs `OpSet*` WRITE-TARGET bases), gated on `LOFT_DUMP_READS`. Purely diagnostic:
/// no warning is emitted, so the classifier can be verified against the shape corpus
/// before S2 wires it into a lint. `uses` is printed alongside to make the read /
/// write-target split visible against the codegen counter it deliberately does NOT change
/// (`reads == 0 && write_targets > 0` is the future S2 dead-store signal — see
/// `doc/claude/plans/107-dead-code-lint/`).
pub fn debug_dead_store_dump(
    vars: &crate::variables::Function,
    fn_name: &str,
    body: &Value,
    data: &Data,
) {
    if crate::env_once!(std::env::var_os("LOFT_DUMP_READS").is_none()) {
        return;
    }
    vars.print_dead_store_accesses(fn_name, &dead_store_accesses(body, vars, data));
}

/// [`callee_written_params`] for every function at once, as the LEAST FIXPOINT over the call
/// graph, from the bodies as the scope pass receives them — the twin of
/// `parser::closures::param_writes_summary` (loft#2620): one answer per function, not one per
/// asking function and the order it walked the graph in.
pub(crate) type WrittenParamsSummary = crate::data::ScopedSpan;

/// A parameter a body hands on: `param` goes to `callee` at position `at`.
struct HandOn {
    callee: u32,
    at: u16,
    param: u16,
    /// The functions this call gives `callee` to run; `None` where one of them is not known.
    runs: Option<std::rc::Rc<Runs>>,
}

/// The function values a call gives its callee, each a parameter of the calling body or written
/// out at the call.
#[derive(Default)]
struct Runs {
    own_parameter: bool,
    written_out: Vec<u32>,
}

/// The [`Runs`] of a call of `callee`, or `None` where it takes no function value or one is
/// neither a parameter of `func` nor written out at the call.
fn runs_given(
    data: &Data,
    func: &Function,
    callee: u32,
    args: &[Value],
) -> Option<std::rc::Rc<Runs>> {
    let takes = &data.def(callee).attributes;
    let mut given = Runs::default();
    for (at, arg) in takes.iter().zip(args) {
        if !matches!(at.typedef.base(), Type::Function(..)) {
            continue;
        }
        match arg.unspan() {
            Value::Var(f) if is_function_parameter(func, *f) => given.own_parameter = true,
            // One that captures nothing is its number.
            Value::FnRef(f, ..) | Value::Int(f) => given.written_out.push(u32::try_from(*f).ok()?),
            build => given.written_out.push(closure_build(build, data)?.0),
        }
    }
    (given.own_parameter || !given.written_out.is_empty()).then(|| std::rc::Rc::new(given))
}

/// Is `f` a parameter that holds a function value?  A parameter is not assigned, so it is the one
/// the caller gave.
fn is_function_parameter(func: &Function, f: u16) -> bool {
    func.is_argument(f) && matches!(func.tp(f).base(), Type::Function(..))
}

/// Can `callee` tell the value it is handed at position `i` from a copy of it
/// ([`crate::tells_copy`])?
pub(crate) fn tells_copy(data: &Data, callee: u32, i: u16) -> bool {
    data.written_params.with_lazy(
        || written_params_of(data),
        |m: Option<&mut WrittenParams>| m.is_none_or(|m| m.tells.tells(data, callee, i)),
    )
}

/// The locals of `code` that name a place, and that it can tell from a copy of it with nothing
/// written, here or in a function it calls.
pub(crate) fn told_locals(code: &Value, func: &Function, data: &Data) -> Vec<u16> {
    data.written_params.with_lazy(
        || written_params_of(data),
        |m: Option<&mut WrittenParams>| match m {
            Some(m) => m.tells.told_locals(code, func, data),
            None => written_params_of(data).tells.told_locals(code, func, data),
        },
    )
}

/// What the functions do with their parameters (`Data::written_params`).
#[derive(Clone, Default)]
pub(crate) struct WrittenParams {
    /// Per function, the parameters it writes through.
    written: HashMap<u32, HashSet<u16>>,
    /// Per function that has any, the parameters it hands to a call through a function value
    /// ([`hands_to_a_value_call`]).
    handed: HashMap<u32, HashSet<u16>>,
    /// Of those, the ones that go to another function value than one the function takes as a
    /// parameter: what runs there no caller can know.
    handed_unknown: HashMap<u32, HashSet<u16>>,
    /// The parameters a function can tell from a copy of them ([`tells_copy`]).
    tells: crate::tells_copy::Answers,
    /// What may run code no body names ([`runs_unseen_code`], [`release_runs_unseen_code`]).
    unseen: crate::unseen_code::Answers,
    /// The number of functions it was taken for.
    rows: u32,
}

pub(crate) fn written_params_summary(data: &Data) -> WrittenParamsSummary {
    data.written_params
        .open(crate::data::Lazy::Ready(written_params_of(data)))
}

/// [`written_params_summary`], computed on the span's first read: for a span whose code holds
/// the `Data` shared, where a phase that never asks should not pay for it.
pub(crate) fn written_params_summary_lazy(data: &Data) -> WrittenParamsSummary {
    data.written_params
        .open(crate::data::Lazy::<WrittenParams>::Pending)
}

/// Compute a lazy [`written_params_summary_lazy`] span now, if it is still pending: a pass that
/// changes bodies calls it before its first change, so the summary describes the bodies the
/// pass found, as an eager one would.
pub(crate) fn settle_written_params(data: &Data) {
    data.written_params.with_lazy(
        || written_params_of(data),
        |_: Option<&mut WrittenParams>| (),
    );
}

fn written_params_of(data: &Data) -> WrittenParams {
    // Per function: its own write-through parameters, and the (callee, position, parameter)
    // hand-ons — both read from its body once.
    let mut base: HashMap<u32, HashSet<u16>> = HashMap::default();
    let mut onward: HashMap<u32, Vec<HandOn>> = HashMap::default();
    let mut handed: HashMap<u32, HashSet<u16>> = HashMap::default();
    let mut handed_unknown: HashMap<u32, HashSet<u16>> = HashMap::default();
    let mut tells = crate::tells_copy::Gather::new(data);
    let mut unseen = crate::unseen_code::Unseen::default();
    for d in 0..data.definitions() {
        let def_body = data.body(d);
        // @PLN249 — a function placed from its header writes what the header says; it has no
        // body here to hand anything on from.
        if data.bodied_elsewhere.contains(&d) {
            base.insert(
                d,
                data.written_elsewhere
                    .get(&d)
                    .map(|w| w.iter().copied().collect())
                    .unwrap_or_default(),
            );
            let to_values: HashSet<u16> = placed_hand_ons(data, d).into_iter().collect();
            if !to_values.is_empty() {
                handed.insert(d, to_values.clone());
                handed_unknown.insert(d, to_values);
            }
            tells.placed(data, d);
            unseen.placed(data, d);
            continue;
        }
        if *def_body.code() == Value::Null {
            unseen.no_body(data, d);
            continue;
        }
        base.insert(d, write_through_params(data, d));
        unseen.body(data, d);
        tells.body(data, d);
        let func = &def_body.variables;
        let mut on = Vec::new();
        let mut names = NamedParams::of(def_body, data);
        def_body.code().any_node(&mut |n| {
            if let Value::CallRef(f, args) = n {
                let known = is_function_parameter(func, *f);
                for a in args {
                    names.each_handed(data, a, |v| {
                        handed.entry(d).or_default().insert(v);
                        if !known {
                            handed_unknown.entry(d).or_default().insert(v);
                        }
                    });
                }
            }
            if let Value::Call(c, args) = n
                && !data.def(*c).name().starts_with("Op")
            {
                let from = on.len();
                for (i, arg) in args.iter().enumerate() {
                    names.each_handed(data, arg, |param| {
                        on.push(HandOn {
                            callee: *c,
                            at: i as u16,
                            param,
                            runs: None,
                        });
                    });
                }
                if on.len() > from
                    && let Some(runs) = runs_given(data, func, *c, args)
                {
                    for h in &mut on[from..] {
                        h.runs = Some(runs.clone());
                    }
                }
            }
            false
        });
        // What a native or a `&` parameter takes is written there, as `callee_written_params`
        // counts it.
        let natively: Vec<u16> = on
            .iter()
            .filter(|h| {
                writes_unread(data, h.callee, usize::from(h.at))
                    && !matches!(func.tp(h.param).base(), Type::RefVar(_))
                    && !func.label(h.param).starts_with("__")
            })
            .map(|h| h.param)
            .collect();
        if let Some(w) = base.get_mut(&d) {
            w.extend(natively);
        }
        onward.insert(d, on);
    }
    close_over_calls(&mut base, &onward);
    let mut rows = WrittenParams {
        written: base,
        handed,
        handed_unknown,
        tells: tells.close(data),
        unseen: unseen.close(data),
        rows: data.definitions(),
    };
    close_hand_ons(data, &mut rows, &onward);
    hand_to_closures(data, rows, &onward)
}

/// May a call of `d` run code that no body names (`crate::unseen_code`)?  A function whose row is
/// not at hand may.
pub(crate) fn runs_unseen_code(data: &Data, d: u32) -> bool {
    data.written_params
        .with_lazy(
            || written_params_of(data),
            |m: Option<&mut WrittenParams>| {
                // A function made after the summary was taken has no row.
                m.map(|m| d >= m.rows || m.unseen.runs(d))
            },
        )
        .unwrap_or(true)
}

/// May the release of a value of type `tp` run code that no body names, in a drop hook?
pub(crate) fn release_runs_unseen_code(data: &Data, tp: &Type) -> bool {
    data.written_params
        .with_lazy(
            || written_params_of(data),
            |m: Option<&mut WrittenParams>| m.map(|m| m.unseen.release_runs(data, tp)),
        )
        .unwrap_or_else(|| data.any_drop_hook() && crate::data::type_may_hold(data, tp, &[]))
}

/// `@FR-L-CapWrite` — a parameter that a closure built in the body captured, itself or by a link
/// into it, and writes, counts as handed to the closure:
/// `fn f(s: S) { h = fn() { s.n = 1; }; h(); }` writes `s` where the closure runs, in the body or
/// in a drop hook at the end of a block.  What a closure writes may
/// hang on what the functions it calls do with theirs, so the rows are read and closed until none
/// grows.
fn hand_to_closures(
    data: &Data,
    mut rows: WrittenParams,
    onward: &HashMap<u32, Vec<HandOn>>,
) -> WrittenParams {
    let builders: Vec<u32> = onward
        .keys()
        .copied()
        .filter(|&d| {
            let def_body = data.body(d);
            let mut names = NamedParams::of(def_body, data);
            def_body.code().any_node(&mut |n| {
                closure_build(n, data).is_some_and(|(_, fills)| {
                    fills
                        .iter()
                        .any(|(_, fill)| !names.handed(data, fill).is_empty())
                })
            })
        })
        .collect();
    if builders.is_empty() {
        return rows;
    }
    loop {
        let mut more: Vec<(u32, HashSet<u16>)> = Vec::new();
        {
            let _rows = data
                .written_params
                .open(crate::data::Lazy::Ready(rows.clone()));
            for &d in &builders {
                let def_body = data.body(d);
                let mut names = NamedParams::of(def_body, data);
                let mut by_closure: HashSet<u16> = HashSet::default();
                for v in closure_written_captures(def_body.code(), data) {
                    by_closure.extend(names.behind(v));
                }
                by_closure.retain(|&v| !holds_param(&rows.handed_unknown, d, v));
                if !by_closure.is_empty() {
                    more.push((d, by_closure));
                }
            }
        }
        if more.is_empty() {
            return rows;
        }
        for (d, by_closure) in more {
            rows.handed.entry(d).or_default().extend(&by_closure);
            rows.handed_unknown.entry(d).or_default().extend(by_closure);
        }
        close_hand_ons(data, &mut rows, onward);
    }
}

fn holds_param(rows: &HashMap<u32, HashSet<u16>>, d: u32, param: u16) -> bool {
    rows.get(&d).is_some_and(|w| w.contains(&param))
}

/// May function `f` write a value a call through it gives it, or tell it from a copy, itself or
/// through what it hands it on to?  What it does to its captures is the building body's to answer ([`hand_to_closures`]).
fn may_write_a_parameter(data: &Data, rows: &WrittenParams, f: u32) -> bool {
    !rows.written.contains_key(&f)
        || rows.tells.tells_any(f)
        || data.def(f).attributes.iter().enumerate().any(|(i, at)| {
            !at.name.starts_with("__")
                && (holds_param(&rows.written, f, i as u16)
                    || holds_param(&rows.handed, f, i as u16)
                    || writes_unread(data, f, i))
        })
}

/// Close [`WrittenParams::handed`] and [`WrittenParams::handed_unknown`] over the calls: a
/// parameter handed on to a position the callee hands to a function value is in the caller's,
/// unless the callee hands it only to the functions the call gives it and each of those is
/// written out there and writes nothing it is given (`walk(s.list, |x| { n += x.k })`).
fn close_hand_ons(data: &Data, rows: &mut WrittenParams, onward: &HashMap<u32, Vec<HandOn>>) {
    if rows.handed.is_empty() {
        return;
    }
    loop {
        let mut changed = false;
        for (&d, hands) in onward {
            for h in hands {
                if !holds_param(&rows.handed, h.callee, h.at)
                    || holds_param(&rows.handed_unknown, d, h.param)
                {
                    continue;
                }
                let unknown = match &h.runs {
                    None => true,
                    Some(runs) => {
                        holds_param(&rows.handed_unknown, h.callee, h.at)
                            || runs
                                .written_out
                                .iter()
                                .any(|&f| may_write_a_parameter(data, rows, f))
                    }
                };
                if unknown {
                    rows.handed_unknown.entry(d).or_default().insert(h.param);
                }
                if unknown || h.runs.as_ref().is_some_and(|r| r.own_parameter) {
                    changed |= rows.handed.entry(d).or_default().insert(h.param) || unknown;
                }
            }
        }
        if !changed {
            return;
        }
    }
}

/// Close a per-function set of parameters over the calls: a parameter handed on (`onward`:
/// callee, position, parameter) to a position in the callee's set is in the caller's.
fn close_over_calls(cur: &mut HashMap<u32, HashSet<u16>>, onward: &HashMap<u32, Vec<HandOn>>) {
    loop {
        let mut changed = false;
        for (d, hands) in onward {
            let mut add = Vec::new();
            for h in hands {
                if holds_param(cur, h.callee, h.at) && !holds_param(cur, *d, h.param) {
                    add.push(h.param);
                }
            }
            if !add.is_empty() {
                changed = true;
                cur.entry(*d).or_default().extend(add);
            }
        }
        if !changed {
            break;
        }
    }
}

/// The parameters a function placed from its header hands to a call through a function value.
fn placed_hand_ons(data: &Data, d: u32) -> Vec<u16> {
    crate::scopes::placed_params(data, d, crate::scopes::FACT_HANDS_ON).unwrap_or_default()
}

/// [`crate::scopes::FACT_TELLS_COPY`] of `d`.
pub(crate) fn told_params(data: &Data, d: u32) -> Vec<u16> {
    (0..data.def(d).attributes.len() as u16)
        .filter(|&p| tells_copy(data, d, p))
        .collect()
}

/// [`crate::scopes::FACT_HANDS_ON`] of `d`: the parameters it hands to a call through a
/// function value, itself or through a callee.
pub(crate) fn hand_ons(data: &Data, d: u32) -> Vec<u16> {
    (0..data.def(d).attributes.len() as u16)
        .filter(|&p| hands_to_a_value_call(data, d, p, &mut Vec::new()))
        .collect()
}

fn summarised_written_params(data: &Data, callee: u32) -> Option<HashSet<u16>> {
    data.written_params.with_lazy(
        || written_params_of(data),
        |m: Option<&mut WrittenParams>| match m {
            Some(map) => match map.written.get(&callee) {
                Some(w) => Some(w.clone()),
                // A native (no loft body) writes nothing a walk could read: `callee_written_params`
                // answers it empty, and so does the summary.  A body made after the summary was
                // taken is walked as before.
                None if *data.body(callee).code() == Value::Null => Some(HashSet::default()),
                None => None,
            },
            _ => None,
        },
    )
}

/// May evaluating this one node — not its children — write variable `slot`'s SLOT (see
/// `opt::buffer_guards::writes_slot`)?  The query form of [`slots_written_here`], which holds
/// the rule.
pub(crate) fn writes_slot_here(node: &Value, slot: u16, data: &Data, fresh: bool) -> bool {
    let mut hit = false;
    slots_written_here(node, data, fresh, &mut |w| {
        hit |= w.is_none_or(|x| x == slot);
    });
    hit
}

/// Every slot evaluating this one node — not its children — may write, each handed to `out`:
/// `Some(slot)`, or `None` for every slot at once (a call through a function value).  A `Set`
/// (unless `fresh`: then only one of a non-null value); an operator taking the slot as its
/// first argument and destination (an init, a clear, an append, a create, a put, and — unless
/// `fresh` — a mint or a free); a user call handing it to a `&` parameter; an iterator, tuple
/// or function-value use.  One walk with this answers [`writes_slot_here`] for every slot.
pub(crate) fn slots_written_here(
    node: &Value,
    data: &Data,
    fresh: bool,
    out: &mut dyn FnMut(Option<u16>),
) {
    match node {
        Value::Set(target, val) => {
            if !(fresh
                && (matches!(val.unspan(), Value::Null)
                    || matches!(val.unspan(), Value::Call(d, a) if a.is_empty()
                        && data.def(*d).name() == "OpNullRefSentinel")))
            {
                out(Some(*target));
            }
        }
        Value::CallRef(..) => out(None),
        Value::Iter(x, _, _, _)
        | Value::TupleGet(x, _)
        | Value::TuplePut(x, _, _)
        | Value::FnRef(_, x, _)
        | Value::FnRefDnr(x) => out(Some(*x)),
        Value::Call(d, args) => {
            let def = data.def(*d);
            let name = def.name();
            if name.starts_with("Op") {
                if let Some(Value::Var(x)) = args.first().map(Value::unspan)
                    && (name.starts_with("OpInit")
                        || name.starts_with("OpClear")
                        || name.starts_with("OpAppend")
                        || name.starts_with("OpCreate")
                        || name.starts_with("OpPut")
                        || (!fresh
                            && (name.starts_with("OpDatabase") || name.starts_with("OpFree"))))
                {
                    out(Some(*x));
                }
            } else {
                for (k, a) in args.iter().enumerate() {
                    if let Value::Var(x) = a.unspan()
                        && def
                            .attributes
                            .get(k)
                            .is_none_or(|p| matches!(p.typedef.base(), Type::RefVar(_)))
                    {
                        out(Some(*x));
                    }
                }
            }
        }
        _ => {}
    }
}
