// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — the op-number sets the use analysis consults

//! The op-number sets the use, dead-store and ownership walks consult — each a pure function
//! of the definition NAME table, so [`crate::data::Data::op_sets`] builds them once and caches
//! them; which is why they sit with `Data` in the core layer.
use crate::data::Data;
use crate::fxhash::FxHashSet as HashSet;

pub(crate) fn def_nrs(data: &Data, names: &[&str]) -> HashSet<u32> {
    let mut s = HashSet::default();
    for name in names {
        let nr = data.def_nr(name);
        if nr != u32::MAX {
            s.insert(nr);
        }
    }
    s
}

/// PROJECTION ops return a *reference into* their base container (arg 0) — so the
/// base is accessed in whatever context the projection's RESULT is: a projection
/// inside a write (`OpSetInt(OpGetVector(t,…), …)`) writes `t`; inside a read
/// (`OpGetInt(OpGetVectorNullable(t,…), …)`) reads `t`. They therefore PROPAGATE the
/// incoming context to arg 0 (the remaining args — an index — are pure reads).
///
/// **The membership test is the op's own declaration: `-> reference[arg0]`.** Every
/// element read carries it in both spellings (`OpGetVector` / `OpVectorRef` and their
/// nullable twins), as does the keyed lookup `OpGetRecord` and the field read
/// `OpGetField`. `OpGetDbRef` is the one member without it and is deliberate: it reads a
/// STORED `DbRef` out of a record, which may name any store, and it is here because a
/// closure's `__closure` read must still resolve to the record the caller holds.
///
/// [`Ownership::borrow_base_guarded`] roots a borrow through this set, so a
/// store-preserving read MISSING from it makes the oracle call a view of somebody
/// else's container `Owned` — the over-free direction (loft#1318, where `h[k].v` handed
/// to a fn-ref emptied the caller's hash, and the `sorted` and `index` kinds faulted).
///
/// [`is_projection_op`] asks the narrower ROOT-NAMING question over an overlapping list,
/// and the two are not the same set: this one carries `OpGetDbRef`, that one
/// `OpRefFromChildRec`. Where they differ, say which fact the site
/// wants — `@FR-O-Oracle` for own-vs-borrow, root-naming for which container a view came
/// out of.
pub(crate) fn projection_ops(data: &Data) -> HashSet<u32> {
    def_nrs(
        data,
        &[
            "OpGetVector",
            "OpGetVectorNullable",
            "OpGetField",
            "OpVectorRef",
            "OpVectorRefNullable",
            "OpGetRecord",
            "OpGetDbRef",
            "OpWalkVec",
        ],
    )
}

/// Ops that WRITE THROUGH THEIR FIRST ARGUMENT (mirrors the `first_arg_write`
/// set in `parser::find_written_vars`).  Builds `mut_max_pos`, the position-aware
/// fact recording whether the source is mutated after a copy.  `OpCopyRecord`
/// writes its SECOND arg (the dest), handled separately.
pub(crate) fn is_first_arg_write_name(n: &str) -> bool {
    n.starts_with("OpSet")
        || n.starts_with("OpPush")
        || n.starts_with("OpAppendStack")
        || n.starts_with("OpClearStack")
        || matches!(
            n,
            "OpNewRecord"
                | "OpAppendCopy"
                | "OpAppendVector"
                | "OpClearVector"
                | "OpClearKeyed"
                | "OpSetKeyed"
                | "OpHashRemove"
                | "OpInsertVector"
                | "OpRemoveVector"
                | "OpKeepVectorRange"
                | "OpPrependVector"
                // A part kept in place (`v = v[a..b]`) and a part appended in one block
                // (`v += w[a..b]`, `(Slice-Value)`).
                | "OpKeepRange"
                | "OpSliceVector"
                // The out-of-line field writes the rewrites lower to (@PLN219): each writes
                // the field its first argument names, as the `OpSetChildRec` it replaces does.
                | "OpAdoptChildRec"
                | "OpMoveChildRec"
                | "OpChildRecInPlace"
                | "OpDemoteRec"
        )
}

/// LENGTH ops — the collection `len` methods (`t_6vector_len`, `t_6sorted_len`, …).
///
/// They observe how MANY elements a collection has, never what any of them is, so a
/// `len` read cannot witness an element write.  The dead-store lint therefore does not
/// let one discharge its signal: `d = self.data; if i < len(d) { d[i] = x }` is the
/// copy-mutate footgun in full, and counting `len(d)` as "the copy was read" made the
/// lint silent on exactly the shape it exists to catch.  Not hypothetical — the shipped
/// `graphics` canvas is written this way, so every `set_pixel` was a no-op and a
/// `--html` page rendered a blank texture with no diagnostic anywhere.
///
/// The bound guard is not the author's mistake, either: it is the idiom the `v[i]`
/// may-be-null warning ASKS for (skip-pattern 5), so the two lints were in tension —
/// satisfying one silenced the other.
pub(crate) fn is_length_op_name(n: &str) -> bool {
    // Method naming is `t_<LEN><Type>_<method>` (CODE.md), so match the suffix — and the
    // collection length OPERATORS those methods are (`@FR-R-Wrapper` turns `len(v)` into
    // `OpLengthVector(v)` in the IR): one fact, both spellings.  A text's `OpLengthText` is not
    // here: `len(t)` stays a call, and that spelling is not this rule's to change.
    (n.starts_with("t_") && n.ends_with("_len"))
        || matches!(
            n,
            "OpLengthVector"
                | "OpLengthHash"
                | "OpLengthIndex"
                | "OpLengthSorted"
                | "OpLengthSpatial"
                | "OpLengthTrie"
        )
}

/// VALUE-READER ops return a fresh value, not a reference into a container — their
/// arguments are pure reads regardless of the surrounding context.
pub(crate) fn value_reader_ops(data: &Data) -> HashSet<u32> {
    def_nrs(data, VALUE_READER_NAMES)
}

/// The names [`value_reader_ops`] numbers.
const VALUE_READER_NAMES: &[&str] = &[
    "OpGetInt",
    "OpGetByte",
    "OpGetEnum",
    "OpGetSingle",
    "OpGetCharacter",
    "OpLengthVector",
    "t_6vector_len",
    "OpWalkBegin",
    "OpWalkStep",
    "OpWalkIsLast",
    "OpWalkReordered",
    "OpCursorStageVecRemove",
    "OpCursorStageKeyedRemove",
];

/// Is `name` one of the value-reader ops — the name test of [`value_reader_ops`], for a
/// caller that holds the name and asks while definitions are still being added.
pub(crate) fn is_value_reader_name(name: &str) -> bool {
    VALUE_READER_NAMES.contains(&name)
}

/// The op-number sets the use / dead-store / ownership walks consult.
///
/// Every one of them is a pure function of the definition **name** table, so for a
/// given [`Data`] they are constant — yet each walk rebuilt them, and the walks ask
/// once per FUNCTION. Two of the four are a full scan of every definition doing
/// string prefix matches, so the cost is O(functions × definitions): a
/// `println`-sized program rebuilt them **9 000 times over 708 definitions**, which
/// measured ~40 % of a warm-cache startup run (the rebuild itself plus the
/// `HashSet<u32>` inserts and rehashes it drives).
///
/// Cached on [`Data::op_sets`]. That is sound here for the reason it is NOT sound for
/// `function_defs` (loft#854): these derive from def names, which never change once a
/// definition exists, whereas `function_defs` derives from `Definition::code`, which
/// `scopes.rs` rewrites — so a `Data`-lived cache of that serves a stale body after
/// any rewrite. It is the same reason `caller_index` may live on `Data`.
///
/// The sets are `Arc`-shared so a consumer that needs to OWN them (`Uses`) pays a
/// refcount bump instead of a rebuild.
#[derive(Clone)]
pub(crate) struct OpSets {
    /// Projection ops — see [`projection_ops`].
    pub(crate) projections: std::sync::Arc<HashSet<u32>>,
    /// Value-reader ops — see [`value_reader_ops`].
    pub(crate) value_readers: std::sync::Arc<HashSet<u32>>,
    /// Ops writing through arg 0 — see [`is_first_arg_write_name`].
    pub(crate) write_first_arg: std::sync::Arc<HashSet<u32>>,
    /// Collection `len` methods — see [`is_length_op_name`].
    pub(crate) lengths: std::sync::Arc<HashSet<u32>>,
    /// The ops that RELEASE their first argument — one notion, several spellings: the plain
    /// reference free, its tag-checked twin, the record free, the text free, and the
    /// witness-guarded conditional free.  Every matcher that asks *"is this a free?"* reads
    /// THIS set, because a hand-spelled name list goes blind to a new spelling at once.  @FR-O-Override's contract is stated
    /// over this notion, not over the one name the rule spells.
    pub(crate) frees: std::sync::Arc<HashSet<u32>>,
    /// The UNCONDITIONAL reference frees — `OpFreeRef` and `OpFreeRefTag`.  A check that asks
    /// *"is this store released here, whatever the run"* reads this one.
    pub(crate) unconditional_ref_frees: std::sync::Arc<HashSet<u32>>,
    /// The witness-GUARDED reference free — `OpFreeRefIfDistinct`: a
    /// no-op where the placeholder aliases its witness, so a path walk reads one as CLEARING a
    /// pending free rather than as a free.
    pub(crate) conditional_ref_frees: std::sync::Arc<HashSet<u32>>,
    /// `OpFreeText` — the text release, or `u32::MAX` where the table has none.
    pub(crate) text_free: u32,
    /// The functions a drop site calls — a type's `OpDrop` hook and its cascades
    /// ([`Data::is_drop_function`]).  A release, like the frees above, and never a use of what
    /// it releases.
    pub(crate) drop_functions: std::sync::Arc<HashSet<u32>>,
    /// The copies that FREE their source store once the copy is made, where their type
    /// argument carries `keys::COPY_FREE_SOURCE`: `(op, source, destination, type argument)`.
    /// Read through [`OpSets::freed_source_arg`].
    pub(crate) source_freeing: [(u32, usize, usize, usize); 3],
}

impl OpSets {
    /// Build every set. The two prefix-matched sets share ONE pass over the
    /// definition table — they scanned it separately before.
    pub(crate) fn build(data: &Data) -> Self {
        let mut write_first_arg = HashSet::default();
        let mut lengths = HashSet::default();
        let mut drop_functions = HashSet::default();
        for d in 0..data.definitions() {
            let n = data.def(d).name();
            if is_first_arg_write_name(n) {
                write_first_arg.insert(d);
            }
            if is_length_op_name(n) {
                lengths.insert(d);
            }
            if data.is_drop_function(d) {
                drop_functions.insert(d);
            }
        }
        let nrs = |names: &[&str]| -> HashSet<u32> {
            names
                .iter()
                .map(|n| data.def_nr(n))
                .filter(|&d| d != u32::MAX)
                .collect()
        };
        // `OpFreeRecordIn` is @PLN164 B2's exit free of a PLACED result (`place_result`): the
        // local's record is released, unconditionally, exactly as `OpFreeRef` releases a
        // store — read as one here so the copy lint sees the local die at the exit rather
        // than survive its move.
        let unconditional_ref_frees = nrs(&["OpFreeRef", "OpFreeRefTag", "OpFreeRecordIn"]);
        let conditional_ref_frees = nrs(&["OpFreeRefIfDistinct"]);
        let text_free = data.def_nr("OpFreeText");
        let mut frees: HashSet<u32> = unconditional_ref_frees
            .iter()
            .chain(conditional_ref_frees.iter())
            .copied()
            .collect();
        if text_free != u32::MAX {
            frees.insert(text_free);
        }
        Self {
            projections: std::sync::Arc::new(projection_ops(data)),
            value_readers: std::sync::Arc::new(value_reader_ops(data)),
            write_first_arg: std::sync::Arc::new(write_first_arg),
            lengths: std::sync::Arc::new(lengths),
            frees: std::sync::Arc::new(frees),
            unconditional_ref_frees: std::sync::Arc::new(unconditional_ref_frees),
            conditional_ref_frees: std::sync::Arc::new(conditional_ref_frees),
            text_free,
            drop_functions: std::sync::Arc::new(drop_functions),
            source_freeing: [
                (data.def_nr("OpCopyRecord"), 0, 1, 2),
                (data.def_nr("OpReplaceKeyed"), 0, 1, 2),
                (data.def_nr("OpSetChildRec"), 1, 0, 2),
            ],
        }
    }

    /// The argument whose STORE the call `op(args)` frees whole for itself, through the
    /// `COPY_FREE_SOURCE` bit on its constant type argument
    /// (`Stores::release_copy_source`: the store, not the record).  A variable passed there
    /// names a freed store once the call returns, so its own later free is a second release
    /// (`@FR-H-FreeTwice`).  The one home for the question: the scope pass retires the
    /// source's free with it (`Scopes::scan_args`), and the store records end the source's
    /// store at the call.  A copy that declines its release (the destination's own store, a
    /// stack, free, read-only or free-protected store) releases nothing the source owns
    /// either, so a caller that drops the source's free there loses nothing.
    pub(crate) fn freed_source_arg(&self, op: u32, args: &[crate::data::Value]) -> Option<usize> {
        self.freed_source(op, args).map(|(src, _)| src)
    }

    /// [`Self::freed_source_arg`] with the destination argument beside it: the copy declines
    /// its release where the source is the destination's own store.
    pub(crate) fn freed_source(
        &self,
        op: u32,
        args: &[crate::data::Value],
    ) -> Option<(usize, usize)> {
        let &(_, src, dst, tp) = self
            .source_freeing
            .iter()
            .find(|(d, _, _, _)| *d == op && *d != u32::MAX)?;
        matches!(
            args.get(tp).map(crate::data::Value::unspan),
            Some(crate::data::Value::Int(t))
                if t & i32::from(crate::keys::COPY_FREE_SOURCE) != 0
        )
        .then_some((src, dst))
    }
}

/// Is `op` a RELEASE statement — a free, a drop cascade, a guarded one (`if <holds a record>
/// <release> else null`, or `if <a record holds it> null else <release>`), or a release with its reset (`{ OpFreeRef(w); w =
/// OpNullRefSentinel() }`, an owner witness's at a scope exit)?  Such a statement yields no
/// value, so a value block's value is the last statement before its releases.  The one
/// reading the C writer (`is_free`), the rustc writer (`is_void_value`) and the store records
/// (`seq`) share: each had its own, and a witness release after a value was misread by all
/// three.
#[must_use]
pub fn is_release_statement(data: &Data, op: &crate::data::Value) -> bool {
    use crate::data::Value;
    match op.unspan() {
        Value::Call(d, _) => {
            if (*d as usize) >= data.definitions.len() {
                return false;
            }
            let name = data.def(*d).name();
            name.starts_with("OpFree")
                || name == "OpDropFnRef"
                || (name.starts_with("t_")
                    && (name.ends_with(crate::data::Data::DROP_SUFFIX)
                        || name.ends_with("_OpDropAll")))
        }
        Value::If(_, t, e) => {
            (matches!(e.unspan(), Value::Null) && is_release_statement(data, t))
                || (matches!(t.unspan(), Value::Null) && is_release_statement(data, e))
        }
        Value::Insert(items) => {
            items.iter().any(|i| is_release_statement(data, i))
                && items.iter().all(|i| {
                    is_release_statement(data, i)
                        || matches!(i.unspan(), Value::Set(..) | Value::Line(_))
                })
        }
        _ => false,
    }
}

/// Is `op` the guard a release starts with, which empties the owner where another name holds its
/// store (`if OpDistinctStore(owner, t.0) null else owner = null`)?  It yields no value, as the
/// release after it does not ([`is_release_statement`]).
#[must_use]
pub fn is_release_guard(data: &Data, op: &crate::data::Value) -> bool {
    use crate::data::Value;
    let Value::If(_, t, e) = op.unspan() else {
        return false;
    };
    let idle = |v: &Value| matches!(v.unspan(), Value::Null);
    let empties = |v: &Value| {
        matches!(v.unspan(), Value::Set(_, held) if idle(held)
            || matches!(held.unspan(), Value::Call(d, _)
                if (*d as usize) < data.definitions.len()
                    && data.def(*d).name() == "OpNullRefSentinel"))
    };
    (idle(t) && empties(e)) || (idle(e) && empties(t))
}
