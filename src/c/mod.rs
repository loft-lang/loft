// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native C99 generator: a second compiled target, C

//! The C backend (@PLN91 strand 5): loft programs written as C99 and built with
//! `cc`.  It is a part of its own, beside the Rust writer (`generation`) and the interpreter:
//! it reads the IR, the analyses in `opt` and the plans in `lower`, and names neither sibling
//! (`@C153`, `scripts/crate_layers.py`).
//!
//! It starts PLAIN (the owner's decision in the plan): every value takes the general form,
//! and no per-function decision is shared yet.  It carries what its runtime (`loft_rt.h`)
//! carries — integers, booleans, text with its formatting, the operators over them, control
//! flow, calls and returns — and refuses the rest with a [`Refusal`] that names the function
//! and the construct.  Values follow the interpreter's rules; the runtime ports
//! `src/ops.rs`.  What the C does NOT do yet is report: a division by zero the interpreter
//! raises as a recoverable error is a null here and nothing more, because how a C program
//! reaches loft's runtime is @PLN91's decision.

pub mod bodies;
mod body;
pub mod component;
mod deliver;
mod eq;
mod files;
mod fnval;
pub mod hosted;
mod link;
mod parse;
mod place_form;
mod reflect;
mod reltable;
mod show;
mod split;
mod tail;
mod tidy;
pub(crate) mod tls;
mod unicode;
mod units;
pub use link::{
    DROP_CLOSURE, NET_DEFINE, SIDECAR_OPEN, TYPE_NAMED, adopt_seed_types, dispatcher_code,
};
pub use units::COPY_MARK;
mod wide_ledger;

use crate::data::{Data, DefType, PROGRAM_RECORD, Type, Value};
use crate::database::Stores;
use std::fmt::Write as _;

/// The C runtime every unit starts with — whole, on every tier: a unit compiles alone and no
/// build compiles the runtime apart (`@C169`).
const RUNTIME: &str = concat!(
    include_str!("loft_os.h"),
    include_str!("loft_width.h"),
    include_str!("loft_cc.h"),
    include_str!("loft_cx.h"),
    include_str!("loft_text.h"),
    include_str!("loft_store.h"),
    include_str!("loft_rt.h"),
    include_str!("loft_keys.h"),
    include_str!("loft_hash.h"),
    include_str!("loft_btree.h"),
    include_str!("loft_radix.h"),
    include_str!("loft_radix_walk.h"),
    include_str!("loft_radix_db.h"),
    include_str!("loft_image.h"),
    include_str!("loft_paged.h"),
    include_str!("loft_radix_walk.h"),
    include_str!("loft_paged_load.h"),
    include_str!("loft_keyed.h"),
    include_str!("loft_par_move.h"),
    include_str!("loft_json.h"),
    include_str!("loft_parse.h"),
    include_str!("loft_upgrade.h"),
    include_str!("loft_reflect.h"),
    include_str!("loft_io.h"),
    include_str!("loft_host_io.h"),
    include_str!("loft_deliver_web.h"),
    include_str!("loft_web_page.h"),
    include_str!("loft_log.h"),
    include_str!("loft_lazy.h"),
    include_str!("loft_sock.h"),
    include_str!("loft_https.h"),
    include_str!("loft_net.h"),
    include_str!("loft_process.h"),
    // After `windows.h`, which loft_process.h brings in on Windows.
    include_str!("loft_mapped.h"),
    include_str!("loft_engine.h"),
    // The test ledger (`@F38`), compiled into a ledger build only.
    include_str!("loft_ledger.h"),
    // A library's native part behind the loft-ffi ABI (@PLN205): the ABI's own header, then
    // the host side.
    "#ifdef LOFT_FFI\n",
    include_str!("../../loft-ffi/include/loft_ffi.h"),
    include_str!("loft_ffi_host.h"),
    "#endif\n"
);

/// Why a function cannot be written as C yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The loft name of the function.
    pub function: String,
    /// The construct the C backend does not carry, in a few words.
    pub why: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.function, self.why)
    }
}

/// The start of a refusal's `why` that is a CONTRACT — the program asks for something no
/// backend gives on this target (a `#c` call on wasm) — rather than a construct
/// the C backend does not carry yet.  [`Refusal::message`] says it as the sentence alone.
pub(crate) const CONTRACT: &str = "\u{0}contract:";

impl Refusal {
    /// What the author reads: a contract refusal's own sentence, or that the C backend does
    /// not carry this program yet, naming the function and the construct.
    #[must_use]
    pub fn message(&self) -> String {
        match self.why.split_once(CONTRACT) {
            Some((_, sentence)) => sentence.to_string(),
            None => format!("the C backend does not carry this program yet: {self}"),
        }
    }
}

/// `@FR-B-RefType-Return` — target kind of a stack-backed `-> &scalar` / `-> &text` pointer return.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkTarget {
    Int,
    Int32,
    Bool,
    Text,
    Enum,
    Float,
    Single,
    Char,
}

impl LinkTarget {
    pub(crate) fn of(c: CType) -> Option<Self> {
        Some(match c {
            CType::Int => Self::Int,
            CType::Int32 => Self::Int32,
            CType::Bool => Self::Bool,
            CType::Text => Self::Text,
            CType::Enum => Self::Enum,
            CType::Float => Self::Float,
            CType::Single => Self::Single,
            CType::Char => Self::Char,
            _ => return None,
        })
    }

    pub(crate) fn ctype(self) -> CType {
        match self {
            Self::Int => CType::Int,
            Self::Int32 => CType::Int32,
            Self::Bool => CType::Bool,
            Self::Text => CType::Text,
            Self::Enum => CType::Enum,
            Self::Float => CType::Float,
            Self::Single => CType::Single,
            Self::Char => CType::Char,
        }
    }
}

/// The C shapes a loft value takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CType {
    /// A 64-bit integer, `int64_t`; null is `LOFT_NULL`.
    Int,
    /// @PLN204 — an integer whose type fits 32 bits (`i32`, `u8`, a `limit` inside `i32`,
    /// every plain `integer` of a `#width 32` file), `int32_t`; null is `LOFT_NULL32`.  Read
    /// where a 64-bit value is wanted it widens (`loft_w64`), and a 64-bit value stored into
    /// one narrows (`loft_n32`), so only the operations written for it run in 32 bits.
    Int32,
    /// A boolean, stored as `uint8_t` (0, 1, `LOFT_BOOL_NULL`).
    Bool,
    /// A text: an owned `loft_text` where it is held, a `loft_str` view where it is passed.
    Text,
    /// A reference into a store — a struct, a vector — as `loft_ref`; null has `rec == 0`.
    Ref,
    /// A plain enum value, `uint8_t`; 255 is null, and so is 0 where a value is read.
    Enum,
    /// A float, `double`; NaN is null.
    Float,
    /// A single, `float`; NaN is null.
    Single,
    /// A character, its code point as `uint32_t`; 0 is null.
    Char,
    /// A function value, `loft_fn`: a definition number and a closure record.
    Fn,
    /// A tuple: the C struct [`Cx::tuple_shapes`] numbers, held and passed by value.
    Tuple(u32),
    /// `@FR-B-RefType-Return` — a stack-backed `&scalar` / `&text` pointer returned by a
    /// pass-through `-> &T` function (`int64_t *`, `loft_text *`, …); null is 0.
    Ptr(LinkTarget),
    /// `@FR-R-Transient` — a record held outside the store: a pointer to the struct of this
    /// group (`lt_<group> *`); null is 0.
    Tr(u16),
    /// `@FR-R-Transient` — a vector held outside the store, `loft_ta_vec *`; null is 0.
    TrVec,
    /// No value.
    Void,
}

/// @PLN217 — a 32-bit build (`--width 32`) whose C holds 32-bit integers in `int32_t`: every
/// body is under the regime, so a parameter, a result, a tuple member and a field read are
/// 32-bit too, not only a local.
pub(crate) fn width32_c() -> bool {
    crate::keys::width32_all() && !no_c_int32()
}

/// @PLN204 — `LOFT_NO_C_INT32=1` holds every integer in `int64_t`, as before `CType::Int32`:
/// the first bisect step for a C-only wrong answer on a program with 32-bit integers.
pub(crate) fn no_c_int32() -> bool {
    static NO: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *NO.get_or_init(|| std::env::var_os("LOFT_NO_C_INT32").is_some_and(|v| v != "0"))
}

/// The C shape a native runtime function takes or answers for loft shape `c`: the runtime is
/// written in `int64_t`, so a 32-bit integer crosses it widened.
pub(crate) fn native_shape(c: CType) -> CType {
    if c == CType::Int32 { CType::Int } else { c }
}

/// The C type a local or a result of shape `c` is held in.  A transient record's struct is
/// named from its type ([`Cx::type_ident`]), never its number in the program's type table
/// (@PLN229 B0), so `cx` is the unit it is written in.
pub(crate) fn held(cx: &Cx, c: CType) -> String {
    match c {
        CType::Int => "int64_t".into(),
        CType::Int32 => "int32_t".into(),
        CType::Bool => "uint8_t".into(),
        CType::Text => "loft_text".into(),
        CType::Ref => "loft_ref".into(),
        CType::Enum => "uint8_t".into(),
        CType::Float => "double".into(),
        CType::Single => "float".into(),
        CType::Char => "uint32_t".into(),
        CType::Fn => "loft_fn".into(),
        CType::Tuple(id) => format!("loft_tup{id}"),
        CType::Ptr(lt) => format!("{} *", held(cx, lt.ctype())),
        CType::Tr(g) => format!("lt_{} *", cx.type_ident(g)),
        CType::TrVec => "loft_ta_vec *".into(),
        CType::Void => "void".into(),
    }
}

/// The C type a parameter of shape `c` is passed as.
pub(crate) fn passed(cx: &Cx, c: CType) -> String {
    match c {
        CType::Text => "loft_str".into(),
        other => held(cx, other),
    }
}

/// What every function of a unit shares: the program, its stores' layouts and the tuple
/// structs the unit's functions name.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is one independent fact about the unit being written"
)]
pub(crate) struct Cx<'a> {
    pub(crate) data: &'a Data,
    /// The `#c_twin`s, whose bodies `data` does not hold (`Data::with_c_twins_bound`).
    pub(crate) c_twins: Vec<u32>,
    pub(crate) stores: &'a Stores,
    tuples: std::cell::RefCell<Vec<Vec<CType>>>,
    /// @PLN217 — the tuple conversions `tuple_cast` handed out, as (from, to): one C function each.
    tuple_casts: std::cell::RefCell<std::collections::BTreeSet<(u32, u32)>>,
    /// `@FR-R-Destination`'s callee shapes, by `(callee, moved field offset)`.
    pub(crate) dest_memo: std::cell::RefCell<
        std::collections::HashMap<(u32, i64), Option<crate::lower::destination::Shape>>,
    >,
    /// Every type the unit's deep copies walk, by type number (`loft_types`).
    copy_types: std::cell::RefCell<std::collections::BTreeSet<u16>>,
    /// Types the runtime reads the shape of — a store's root type, which `OpClearVector` asks
    /// (`Stores::clear_vector_release`) — and every type they reach: rows of the type table,
    /// never a promise that a copy of them is carried (that is `copy_types`' question).
    described: std::cell::RefCell<std::collections::BTreeSet<u16>>,
    /// The program names `loft_types` where no type may be registered (`OpClearVector`): an
    /// empty table is then still written, and only then — an unused one fails `-Werror`.
    names_types: std::cell::Cell<bool>,
    /// Every plain enum type whose value names the unit spells, by type number.
    enum_names: std::cell::RefCell<std::collections::BTreeSet<u16>>,
    /// A copy of the stores the default walk runs in, made on first use.
    scratch: std::cell::RefCell<Option<Stores>>,
    /// Every record type's default bytes the unit names, by type number.
    defaults: std::cell::RefCell<std::collections::BTreeMap<u16, Vec<u8>>>,
    /// Every type the unit renders as text (`loft_show{tp}`), by type number.
    show_types: std::cell::RefCell<std::collections::BTreeSet<u16>>,
    /// Every type a `deliver` walks (`loft_dlv{tp}`, `deliver.rs`).
    deliver_types: std::cell::RefCell<std::collections::BTreeSet<u16>>,
    /// A page's delivery descriptors (`loft_dlvd{tp}`): each delivered or exposed type's layout
    /// descriptor as JSON, its keyed collections rewritten to the arrays they are flattened to.
    deliver_descs: std::cell::RefCell<std::collections::BTreeMap<u16, String>>,
    /// A page's flatten walkers (`loft_dlk{tp}`), by type: the body of each.
    deliver_flats: std::cell::RefCell<std::collections::BTreeMap<u16, String>>,
    /// Every compile-time constant the unit reads (`loft_const_<ident>`, [`Cx::const_ident`]), by definition number.
    consts: std::cell::RefCell<std::collections::BTreeSet<u32>>,
    /// The signatures the unit calls function values through: `loft_call_<code>`.
    /// The dispatcher signatures: each parameter's shape and whether it is a `&` link.
    fn_sigs: std::cell::RefCell<Vec<(Vec<(CType, u8)>, CType)>>,
    /// `@FR-R-FnRefBuffer`: the signatures a call asked for with the caller's record buffer —
    /// each gets a `loft_call_<code>b` dispatcher beside `loft_call_<code>`.
    pub(crate) fn_sigs_buf: std::cell::RefCell<std::collections::BTreeSet<usize>>,
    /// Per definition, each variable's rank among the variables C writes (`Cx::c_rank`).
    c_ranks: std::cell::RefCell<std::collections::HashMap<u32, Vec<Option<u16>>>>,
    /// Every function the unit uses as a value, by definition number.
    fn_values: std::cell::RefCell<std::collections::BTreeSet<u32>>,
    /// @PLN249 B8: the functions a split build's units name as values by a constant the shared
    /// unit defines (`loft_fnid_<name>`, [`Cx::fn_number`]), by definition number.
    pub(crate) fn_ids: std::cell::RefCell<std::collections::BTreeSet<u32>>,
    /// The types a split build's units name by constant (`Cx::type_number`): the shared unit
    /// defines `loft_tp_<ident>` for each.
    pub(crate) tp_ids: std::cell::RefCell<std::collections::BTreeSet<u16>>,
    /// Every type the unit compares by content (`loft_eq{tp}`), by type number.
    eq_types: std::cell::RefCell<std::collections::BTreeSet<u16>>,
    /// Every keyed collection type whose key parts the unit names (`loft_keys_<ident>`).
    key_types: std::cell::RefCell<std::collections::BTreeSet<u16>>,
    /// The root types a `store_persist_copy` writes an image of: one sidecar each.
    sidecars: std::cell::RefCell<std::collections::BTreeSet<u16>>,
    /// The roots a store named only by an untyped `reference` is persisted or loaded as: its
    /// own type picks the sidecar at run time (`loft_sidecar_open`).
    open_sidecars: std::cell::RefCell<Option<std::collections::BTreeSet<u16>>>,
    /// Every type the unit writes to or reads from a file (`loft_ser{tp}` / `loft_de{tp}`).
    ser_types: std::cell::RefCell<std::collections::BTreeSet<u16>>,
    /// The Unicode tables the unit reads (`crate::c::unicode`).
    unicode: std::cell::RefCell<std::collections::BTreeSet<String>>,
    /// The generators' frames and prototypes, written before the unit's functions.
    pub(crate) gen_decls: std::cell::RefCell<String>,
    /// The generators' resume and release functions, written after them.
    pub(crate) gen_bodies: std::cell::RefCell<String>,
    /// @PLN229 B1: this unit is cut into the units of a split build, so a function's body
    /// (`<name>__fr`) is marked with the file it is declared in, as the function is.
    pub(crate) split_units: std::cell::Cell<bool>,
    /// `@FR-R-Version`: each function's leaf plan, and the leaves whose precondition is written
    /// (into `gen_decls`, `body::version`).
    pub(crate) version_leaves: std::cell::RefCell<
        std::collections::HashMap<u32, Option<std::rc::Rc<crate::opt::version::Leaf>>>,
    >,
    /// `@FR-R-Version`'s callee clause: the part of a caller's plan each called leaf's own fast
    /// twin is written from (its decided `if`s, accesses and plain operators).
    pub(crate) version_callees:
        std::cell::RefCell<std::collections::HashMap<u32, std::rc::Rc<crate::opt::version::Leaf>>>,
    pub(crate) version_pres: std::cell::RefCell<std::collections::HashSet<u32>>,
    /// `@FR-R-Transient`'s twins and the structs they use (`body::transient`).
    pub(crate) tr: std::cell::RefCell<body::transient::TrState>,
    /// The `LOFT_TRACE_BIND_C` rows and the bind findings of the writer attempts in progress,
    /// innermost last ([`Cx::trace_attempt`]).
    bind_trace_pending: std::cell::RefCell<Vec<Vec<BindNote>>>,
    /// `@FR-R-AppendTwin`'s window clause: per function, the element size its append twin's
    /// window carries, or `None` where the twin finds its buffer through the store.
    ap_windows: std::cell::RefCell<std::collections::HashMap<u32, Option<u32>>>,
    /// `@FR-R-Inline`'s twin clause, its helper half: the small plain functions written with a
    /// `/*loft_hot:D*/` storage marker, resolved once every twin is written (`hot_helpers`).
    hot_candidates: std::cell::RefCell<std::collections::BTreeSet<u32>>,
    /// `@FR-R-Inline`'s cycle clause: per function, whether its calls reach it again.
    on_cycle: std::cell::RefCell<std::collections::HashMap<u32, bool>>,
    /// The cycle clause's edges for a function placed from its header, which has no body to
    /// walk: the calls its header carries (`headers::placed_calls`), resolved once.
    placed_calls: std::cell::OnceCell<std::collections::HashMap<u32, Vec<u32>>>,
    /// `@FR-R-RangedCall`'s gain test per callee (`opt::ranged_call::variant_gains`), memoised.
    pub(crate) rg_gains: std::cell::RefCell<std::collections::HashMap<u32, bool>>,
    /// The functions called in the body of a loop that calls an `__inv` twin: the twin is
    /// taken into that loop, so they are roots of `hot_helpers` as much as the twin is.
    pub(crate) loop_callees: std::cell::RefCell<std::collections::BTreeSet<u32>>,
    /// The types a `T.parse` reaches (`parse.rs`): their rows of `loft_ptypes`.
    parse_types: std::cell::RefCell<std::collections::BTreeSet<u16>>,
    /// The types a split build's bodies name as a parse's target (`Cx::parse_number`).
    parse_ids: std::cell::RefCell<std::collections::BTreeSet<u16>>,
    /// The store root types a whole-image load converts from another layout (@PLN196,
    /// `loft_upgrade.h`): each one's sidecar carries the program's own description.
    upgrades: std::cell::RefCell<std::collections::BTreeSet<u16>>,
    /// The world types a `swap_world` call names (`loft_engine.h`): each gets the JSON render
    /// a world that shares its store goes over as (`loft_swap_show<tp>`).
    pub(crate) swap_worlds: std::cell::RefCell<std::collections::BTreeSet<u16>>,
    /// The unit reaches `stack_trace()`: every function keeps a frame (`loft_frame_push`).
    pub(crate) frames: std::cell::Cell<bool>,
    /// The unit binds a collection to a lazy source (`store_bind_lazy`): every keyed lookup
    /// consults the binding on a miss (`loft_lazy_miss`).
    pub(crate) lazy: std::cell::Cell<bool>,
    /// The unit runs a `par` loop on threads (`loft_par_run`): without one, and without an
    /// engine kernel, no thread runs loft code and the runtime's tables are plain statics
    /// (`(R-NoThreads)`).
    pub(crate) threads: std::cell::Cell<bool>,
    /// The prebuilt native parts the unit calls ([`library_native`]), each as its package
    /// directory and file: a unit that calls one is compiled with `LOFT_FFI`, and a shipped
    /// program opens each at start by search order (`loft_cboundlibs`).
    pub(crate) ffi_libs: std::cell::RefCell<std::collections::BTreeSet<(String, String)>>,
    /// The unit is a browser page's module (`--native-c --html`, @PLN203 C6): a library native
    /// the page supplies is a `loft_gl` import (`host_imports`), and the program starts from
    /// the exported `loft_start`.
    /// The unit marks each statement with its loft line (`#line`), for a debugger
    /// ([`emit_program_with_source_lines`]).
    pub(crate) source_lines: bool,
    /// Every statement records its line as the frame's site (`LOFT_C_TRACE_SITES`), for the
    /// allocation trace's store sites; otherwise only a statement that calls a frame does.
    pub(crate) trace_sites: bool,
    /// The unit's functions are called from outside it (a hosted unit's exports, `@PLN206 P5`):
    /// an OPEN unit, which takes no whole-program rewrite that changes a signature, as an
    /// `open_world` program takes none (NATIVE.md § Optimisation tiers).
    pub(crate) open: bool,
    /// The roots the unit names its source files from (`Self::source_name`): a program's main
    /// directory, or — `@PLN206 P5` — a hosted unit's package parent, so a fault site reads
    /// `<library>/src/<file>.loft` on every machine the unit is adopted on; and the standard
    /// library's directory.
    pub(crate) source_roots: crate::source_name::Roots,
    /// Each type's C name ([`Cx::type_ident`]), worked out once per unit.
    type_idents: std::cell::OnceCell<Vec<String>>,
    /// The part of a C name that stands for each built constant: [`Cx::const_ident`].
    const_idents: std::cell::OnceCell<std::collections::HashMap<u32, String>>,
    pub(crate) browser: bool,
    /// The unit is compiled to wasm32 — a page's module or a `--native-wasm` program
    /// ([`emit_wasm_program`]): no shared library can be opened there.
    pub(crate) wasm: bool,
    /// The unit keeps every function whole: a shipped artefact ([`UnitShape::whole`]).
    pub(crate) whole: bool,
    /// The `par` sites written on threads so far, which numbers each one's body and context.
    pub(crate) par_sites: std::cell::Cell<u32>,
    /// The keyed collection types a `sqlite:` plan was written for (`loft_sqlplan{tp}`).
    pub(crate) sql_plans: std::cell::RefCell<std::collections::BTreeSet<u16>>,
    /// The lazy fetch functions written so far (`loft_lazy_fetch{n}`).
    pub(crate) lazy_fetchers: std::cell::Cell<usize>,
    /// `@FR-Fact-Twin` — the specialised writer twins the unit calls (`spell_twin`), in request
    /// order so transitive requests from a twin's own body append cleanly.
    twins: std::cell::RefCell<crate::twins::Twins>,
    /// Per function a call hands a place, the group of each parameter (`place_form::Links`).
    place_joins: std::cell::RefCell<std::collections::HashMap<u32, Vec<u16>>>,
    /// The compiled-target rewrite switches (`LOFT_NO_*`), read once, as native reads them.
    pub(crate) switches: crate::lower::switches::Switches,
    /// `@FR-Fact-One` — one long-lived cross-call fact handle for the unit (`hoist::hoistable`,
    /// `hoist::callee_inputs`, `writes::call_writes_store`, per-body slots pushed by `FnWriter`).
    pub(crate) facts: std::cell::RefCell<crate::opt::facts::Facts<'static>>,
    /// `@FR-R-ValueRecord`'s plan (`opt::value_records`), computed on first use: empty under
    /// `LOFT_NO_VALUE_RECORD=1` and for a program whose plan holds a form the C does not
    /// write (`Cx::value_records`).
    vr: std::cell::OnceCell<std::rc::Rc<crate::opt::value_records::layout::ValueRecords>>,
    /// `vr_ptr_params`'s answers, per function.
    vr_ptr: std::cell::RefCell<std::collections::HashMap<u32, std::rc::Rc<Vec<usize>>>>,
    apr: std::cell::OnceCell<std::rc::Rc<crate::lower::apart_records::RecPlan>>,
    ap2: std::cell::OnceCell<std::rc::Rc<crate::lower::apart_value::ApartPlan>>,
    dv: std::cell::OnceCell<std::rc::Rc<crate::lower::decode_view::DvPlan>>,
    ps: std::cell::OnceCell<std::rc::Rc<crate::lower::decode_structure::PsPlan>>,
}

/// The record collections beside a plain vector the C carries; each layout is described in
/// `loft_keyed.h`.  An `array` and an `ordered` are the forms a vector and a sorted take when
/// their element type is shared (`@FR-Col-Group`, a stored reference).  A `spatial` and a
/// `trie` are radix trees (`loft_radix.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Keyed {
    Hash,
    Sorted,
    Index,
    Ordered,
    Array,
    Spatial,
    Trie,
}

/// A plain enum's variant count, which a loaded image's bytes are held to; 0 for any other type.
fn plain_enum_top(parts: &crate::database::Parts) -> usize {
    match parts {
        crate::database::Parts::Enum(values) if values.iter().all(|(v, _)| *v == u16::MAX) => {
            values.len()
        }
        _ => 0,
    }
}

/// What a writer attempt holds until it is kept or declined ([`Cx::trace_attempt`]): a
/// `LOFT_TRACE_BIND_C` row (function, variable, first bind, line, arm), or a checker finding.
enum BindNote {
    Row(String, String, bool, u32, String),
    Finding(String),
}

impl<'a> Cx<'a> {
    /// Run one ATTEMPT of the writer — a form it may decline and then write the function again
    /// without (a transient twin or site, a positional consumer, a cold-exit plan) — so the
    /// lowering census reads only what was emitted: the attempt's `LOFT_TRACE_BIND_C` rows are
    /// kept when it succeeds and dropped when it is declined.  Without this, a declined
    /// attempt's rows paired against the interpreter's as if they were emitted code.
    pub(crate) fn trace_attempt<T, E>(
        &self,
        attempt: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        self.bind_trace_pending.borrow_mut().push(Vec::new());
        let r = attempt();
        let rows = self
            .bind_trace_pending
            .borrow_mut()
            .pop()
            .unwrap_or_default();
        if r.is_ok() {
            for note in rows {
                match note {
                    BindNote::Row(function, var, first, line, arm) => {
                        self.trace_bind_row(&function, &var, first, line, &arm);
                    }
                    BindNote::Finding(text) => self.bind_finding(text),
                }
            }
        }
        r
    }

    /// One checker finding about a bind the writer lowered (a `RED` line under
    /// `LOFT_OWN_ORACLE=check-records`): held while an attempt is open, printed otherwise, so a
    /// declined attempt reports nothing it did not emit.
    pub(crate) fn bind_finding(&self, text: String) {
        if let Some(rows) = self.bind_trace_pending.borrow_mut().last_mut() {
            rows.push(BindNote::Finding(text));
            return;
        }
        eprintln!("{text}");
    }

    /// One `LOFT_TRACE_BIND_C` row: held while an attempt is open, written otherwise.
    pub(crate) fn trace_bind_row(
        &self,
        function: &str,
        var: &str,
        first: bool,
        line: u32,
        arm: &str,
    ) {
        if let Some(rows) = self.bind_trace_pending.borrow_mut().last_mut() {
            rows.push(BindNote::Row(
                function.to_string(),
                var.to_string(),
                first,
                line,
                arm.to_string(),
            ));
            return;
        }
        crate::bind_lowering::trace_row("LOFT_TRACE_BIND_C", function, var, first, line, arm);
    }

    fn new(data: &'a Data, stores: &'a Stores, browser: bool) -> Cx<'a> {
        Cx {
            data,
            c_twins: Vec::new(),
            stores,
            browser,
            wasm: browser,
            whole: crate::ship_tier::shipped_units(),
            source_lines: false,
            trace_sites: crate::keys::c_trace_sites(),
            open: false,
            // The roots a job or a placed worker is handed, as the function names take them
            // (`opt::names`), else the program's own: a file is named alike in every process.
            source_roots: crate::source_name::program_roots()
                .unwrap_or_else(|| data.source_roots(None)),
            type_idents: std::cell::OnceCell::new(),
            const_idents: std::cell::OnceCell::new(),
            tuples: std::cell::RefCell::new(Vec::new()),
            tuple_casts: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            copy_types: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            described: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            names_types: std::cell::Cell::new(false),
            dest_memo: std::cell::RefCell::new(std::collections::HashMap::new()),
            enum_names: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            scratch: std::cell::RefCell::new(None),
            defaults: std::cell::RefCell::new(std::collections::BTreeMap::new()),
            show_types: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            deliver_types: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            deliver_descs: std::cell::RefCell::new(std::collections::BTreeMap::new()),
            deliver_flats: std::cell::RefCell::new(std::collections::BTreeMap::new()),
            consts: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            fn_sigs: std::cell::RefCell::new(Vec::new()),
            fn_sigs_buf: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            c_ranks: std::cell::RefCell::new(std::collections::HashMap::new()),
            fn_values: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            fn_ids: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            tp_ids: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            eq_types: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            key_types: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            sidecars: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            open_sidecars: std::cell::RefCell::new(None),
            ser_types: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            unicode: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            gen_decls: std::cell::RefCell::new(String::new()),
            gen_bodies: std::cell::RefCell::new(String::new()),
            split_units: std::cell::Cell::new(false),
            version_leaves: std::cell::RefCell::new(std::collections::HashMap::new()),
            version_callees: std::cell::RefCell::new(std::collections::HashMap::new()),
            version_pres: std::cell::RefCell::new(std::collections::HashSet::new()),
            tr: std::cell::RefCell::new(body::transient::TrState::default()),
            bind_trace_pending: std::cell::RefCell::new(Vec::new()),
            ap_windows: std::cell::RefCell::new(std::collections::HashMap::new()),
            hot_candidates: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            on_cycle: std::cell::RefCell::new(std::collections::HashMap::new()),
            placed_calls: std::cell::OnceCell::new(),
            rg_gains: std::cell::RefCell::new(std::collections::HashMap::new()),
            loop_callees: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            parse_types: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            parse_ids: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            upgrades: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            swap_worlds: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            frames: std::cell::Cell::new(false),
            lazy: std::cell::Cell::new(false),
            threads: std::cell::Cell::new(false),
            ffi_libs: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            par_sites: std::cell::Cell::new(0),
            sql_plans: std::cell::RefCell::new(std::collections::BTreeSet::new()),
            lazy_fetchers: std::cell::Cell::new(0),
            twins: std::cell::RefCell::new(crate::twins::Twins::default()),
            place_joins: std::cell::RefCell::default(),
            switches: crate::lower::switches::Switches::from_env(),
            facts: std::cell::RefCell::new(crate::opt::facts::Facts::fresh()),
            vr: std::cell::OnceCell::new(),
            vr_ptr: std::cell::RefCell::new(std::collections::HashMap::new()),
            apr: std::cell::OnceCell::new(),
            ap2: std::cell::OnceCell::new(),
            dv: std::cell::OnceCell::new(),
            ps: std::cell::OnceCell::new(),
        }
    }

    /// The value-record plan the C writes from, native's own (`opt::value_records`), or an
    /// empty one: the plan is program-wide, so the C takes it whole or not at all, and it
    /// declines a plan with a function-value dispatch answering a tuple
    /// (`@FR-R-FnRefValue`), which it does not write yet.
    /// `@FR-R-Apart` instance 4's plan for the program (`lower::apart_records::plan`, native's
    /// decision): the records of record vectors held apart, their owners and their twins.
    /// Empty under `LOFT_NO_APART_RECORDS=1`.
    pub(crate) fn apr_plan(&self) -> std::rc::Rc<crate::lower::apart_records::RecPlan> {
        self.apr
            .get_or_init(|| {
                std::rc::Rc::new(if crate::lower::apart_records::disabled() {
                    crate::lower::apart_records::RecPlan::default()
                } else {
                    crate::lower::apart_records::plan(self.data, self.stores)
                })
            })
            .clone()
    }

    /// `@FR-R-Apart` instance 2's plan for the program (`lower::apart_value::plan`, native's
    /// decision), after the value records, whose functions it leaves alone.  Empty under
    /// `LOFT_NO_APART=1`.
    pub(crate) fn ap2_plan(&self) -> std::rc::Rc<crate::lower::apart_value::ApartPlan> {
        self.ap2
            .get_or_init(|| {
                let vr = self.value_records();
                let value_fns: crate::fxhash::FxHashSet<u32> = vr
                    .fns
                    .keys()
                    .copied()
                    .chain(vr.params.keys().copied())
                    .collect();
                std::rc::Rc::new(crate::lower::apart_value::plan(
                    self.data,
                    self.stores,
                    &value_fns,
                ))
            })
            .clone()
    }

    /// `@FR-R-DecodeView`'s plan for the program (`lower::decode_view::plan`): the roots that
    /// name their frame, the region written again as `__dv` twins, and the view types' span
    /// words.  Empty for an OPEN unit (no whole-program rewrite, NATIVE.md § Optimisation
    /// tiers), under `LOFT_NO_DECODE_VIEW=1`, and when a region function is also an
    /// `@FR-R-Apart` instance 2 twin, which would need a twin of a twin.
    pub(crate) fn dv_plan(&self) -> std::rc::Rc<crate::lower::decode_view::DvPlan> {
        self.dv
            .get_or_init(|| {
                use crate::lower::decode_view::{DvPlan, plan};
                if self.data.open_world || self.open {
                    return std::rc::Rc::new(DvPlan::default());
                }
                let dv = plan(self.data, self.stores);
                let ap2 = self.ap2_plan();
                std::rc::Rc::new(if dv.region.iter().any(|d| ap2.twins.contains_key(d)) {
                    DvPlan::default()
                } else {
                    dv
                })
            })
            .clone()
    }

    /// `@FR-R-DecodeView`'s structure clause, over the region [`Self::dv_plan`] admitted:
    /// the producers' shape and walk twins, the consumers, the roots read at a position.
    pub(crate) fn ps_plan(&self) -> std::rc::Rc<crate::lower::decode_structure::PsPlan> {
        self.ps
            .get_or_init(|| {
                std::rc::Rc::new(crate::lower::decode_structure::plan(
                    self.data,
                    self.stores,
                    &self.dv_plan(),
                ))
            })
            .clone()
    }

    /// The C struct of instance 2's type `rec`, by its layout's name.
    pub(crate) fn ap2_ctype(&self, rec: u32) -> Option<String> {
        self.ap2_plan()
            .types
            .get(&rec)
            .map(|l| format!("loft_ap_{}", l.rust))
    }

    /// The name a fault site, a frame and a line mark give source `file`: from its root, never
    /// from where the unit was built ([`crate::source_name::name`]), so the unit is the same
    /// text wherever it is built (@PLN229, reproducible builds).
    pub(crate) fn source_name(&self, file: &str) -> String {
        crate::source_name::name(file, &self.source_roots)
    }

    pub(crate) fn value_records(
        &self,
    ) -> std::rc::Rc<crate::opt::value_records::layout::ValueRecords> {
        self.vr
            .get_or_init(|| {
                use crate::opt::value_records::layout as vl;
                // An OPEN program takes no whole-program rewrite (NATIVE.md § Optimisation
                // tiers): no value records.
                let vr = if self.data.open_world || self.open {
                    vl::ValueRecords::default()
                } else {
                    crate::opt::value_records::value_records(self.data, self.stores, false)
                };
                crate::rewrite_census::fired("R-ValueRecord", vr.fns.len());
                // `(O-ViewField)` — the functions with a view leaf (@PLN211 C′4's measure).
                crate::rewrite_census::fired("R-ValueRecord/view", vr.views.len());
                let views = vr
                    .types
                    .values()
                    .any(|t| t.fields.iter().any(|(_, rt)| vl::is_view_part(rt)));
                let fnref = vr.fnref_sites.keys().any(|(d, v)| {
                    vl::fnref_value(&vr.fnref_sites, &vr.fns, *d, *v).is_some()
                }) || vr.fnref_sites.values().any(|(arms, _)| {
                    arms.iter()
                        .any(|a| vr.fns.contains_key(a) || vr.params.contains_key(a))
                });
                if std::env::var("LOFT_TRACE_VALUEREC").is_ok() {
                    eprintln!(
                        "[valuerec] the C takes {} function(s), {} with tuple parameters (views {views}, fn-ref {fnref})",
                        vr.fns.len(),
                        vr.params.len()
                    );
                }
                if std::env::var("LOFT_TRACE_VALUEREC").is_ok() {
                    for (d, key) in &vr.fns {
                        let view = vr.types.get(key).is_some_and(|t| t.fields.iter().any(|(_, rt)| vl::is_view_part(rt)));
                        eprintln!("[valuerec] the C's plan: {} key {key}{}", self.data.def(*d).name(), if view { " (view)" } else { "" });
                    }
                }
                if fnref {
                    return std::rc::Rc::new(vl::ValueRecords::default());
                }
                std::rc::Rc::new(vr)
            })
            .clone()
    }

    /// The C shape of value-record layout `key`: a `loft_tup` of its fields — `i64`, `f64`,
    /// `f32` and `bool` as integer, float, single and boolean — and, for a nullable layout,
    /// the presence word as a boolean after them.
    /// `d`'s value locals (`opt::value_records::value_locals_in`): each with its layout key.
    pub(crate) fn vr_locals(&self, d: u32) -> std::collections::HashMap<u16, u16> {
        let vr = self.value_records();
        if vr.fns.is_empty() && vr.params.is_empty() {
            return std::collections::HashMap::new();
        }
        crate::opt::value_records::value_locals_in(
            self.data,
            d,
            &vr.fns,
            &vr.params,
            &vr.view_offs,
            &vr.fnref_sites,
            &vr.sp,
        )
    }

    pub(crate) fn vr_ctype(&self, key: u16) -> Option<CType> {
        let vr = self.value_records();
        let layout = vr.types.get(&key)?;
        let mut shapes: Vec<CType> = layout
            .fields
            .iter()
            .map(|(_, rt)| match *rt {
                "f64" => CType::Float,
                "f32" => CType::Single,
                "bool" => CType::Bool,
                rt if crate::opt::value_records::layout::is_view_part(rt) => CType::Ref,
                _ => CType::Int,
            })
            .collect();
        if layout.nullable {
            shapes.push(CType::Bool);
        }
        Some(CType::Tuple(self.tuple_id(shapes)))
    }

    /// The kind of record collection type `tp` and its element type, or `None` for any other
    /// type — a plain vector among them.
    pub(crate) fn keyed(&self, tp: u16) -> Option<(Keyed, u16)> {
        use crate::database::Parts;
        match self.stores.types.get(tp as usize).map(|t| &t.parts)? {
            Parts::Hash(c, _) => Some((Keyed::Hash, *c)),
            Parts::Sorted(c, _) => Some((Keyed::Sorted, *c)),
            Parts::Index(c, _) => Some((Keyed::Index, *c)),
            Parts::Ordered(c, _) => Some((Keyed::Ordered, *c)),
            Parts::Array(c) => Some((Keyed::Array, *c)),
            Parts::Radix(c, _) => Some((Keyed::Spatial, *c)),
            Parts::Trie(c, _) => Some((Keyed::Trie, *c)),
            _ => None,
        }
    }

    /// The part of a C name that stands for type `tp` (`loft_keys_<ident>`, `loft_fields_<ident>`,
    /// `loft_dflt_<ident>`): the type's own name made an identifier ([`c_ident`]), never its
    /// number in the program's type table, which moves whenever a type is added before it
    /// (@PLN229 B0: a unit's text depends on the types it names, not on the others).  Two types
    /// that share a name keep their number beside it, so no two C names collide.
    pub(crate) fn type_ident(&self, tp: u16) -> String {
        let all = self.type_idents.get_or_init(|| {
            // @PLN249 B10b — a per-file build names a type by its key (`headers::type_names`):
            // the store's name of a type is qualified only when another file defines the same
            // name, which a file's unit built apart cannot see.
            let keys = self
                .data
                .per_file
                .then(|| crate::headers::type_names(self.data, self.stores));
            let names: Vec<String> = (0..self.stores.types.len())
                .map(|tp| match &keys {
                    Some(k) => c_ident(&k.ident(tp as u16)),
                    None => c_ident(&self.stores.types[tp].name),
                })
                .collect();
            let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
            for n in &names {
                *seen.entry(n.as_str()).or_default() += 1;
            }
            names
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    if seen[n.as_str()] > 1 {
                        format!("{n}_{i}")
                    } else {
                        n.clone()
                    }
                })
                .collect()
        });
        all.get(tp as usize)
            .cloned()
            .unwrap_or_else(|| tp.to_string())
    }

    /// Type `tp`'s number as a unit's code writes it: the literal, or in a split build the
    /// constant `loft_tp_<ident>` the shared unit defines (@PLN249 A7) — the number moves when a
    /// type is added anywhere before it, and a unit is compiled apart from the program's other
    /// files.  Only for code: a static table's initialiser needs the literal.
    pub(crate) fn type_number(&self, tp: u16) -> String {
        if !self.split_units.get() {
            return tp.to_string();
        }
        self.tp_ids.borrow_mut().insert(tp);
        format!("loft_tp_{}", self.type_ident(tp))
    }

    /// [`Self::type_number`] of a type a body parses into: its constant says too that the link's
    /// parse table needs the type's row (`link::Seed::parses`).
    pub(crate) fn parse_number(&self, tp: u16) -> String {
        if !self.split_units.get() {
            return tp.to_string();
        }
        self.parse_ids.borrow_mut().insert(tp);
        format!("loft_ptp_{}", self.type_ident(tp))
    }

    /// The C name of keyed collection type `tp`'s key parts (`loft_keys_<ident>`) and their count.
    pub(crate) fn keys_of(&self, tp: u16) -> (String, usize) {
        self.key_types.borrow_mut().insert(tp);
        (
            format!("loft_keys_{}", self.type_ident(tp)),
            self.stores.types[tp as usize].keys.len(),
        )
    }

    /// The collection type a keyed local's store is minted as (`gen_keyed_null`: the
    /// `database.hash/sorted/index/spatial/trie` registration of its content and key), asked of
    /// a scratch copy of the stores so the real table is never written; `None` for a type the
    /// parse did not register.
    pub(crate) fn keyed_local_type(&self, tp: &Type) -> Option<u16> {
        let mut scratch = self.scratch.borrow_mut();
        let s = scratch.get_or_insert_with(|| {
            let mut s = self.stores.clone();
            s.max = 0;
            s
        });
        crate::ir_store::keyed_local_type_in(self.data, s, self.stores.types.len(), tp)
    }

    /// The root type a store holding a value of `tp` is minted as — a keyed local's collection,
    /// a record's type, a vector's `main_vector<T>` — or `None`, an untyped `reference`'s
    /// answer: only the store itself knows (`open_sidecars`).
    pub(crate) fn root_type(&self, tp: &Type, source: u16) -> Option<u16> {
        match tp.base() {
            Type::Reference(d, _) | Type::Enum(d, true, _) => {
                let nr = self.data.def(*d).known_type();
                (nr != u16::MAX).then_some(nr)
            }
            Type::Vector(elm, _) => {
                let nr = self.data.owned_vector_type(elm, source);
                (nr != u16::MAX).then_some(nr)
            }
            other => self.keyed_local_type(other),
        }
    }

    /// Can a value of `tp` hold a stored reference (`Parts::DbRef`) — a field an image's
    /// loader must remap to the slot it lands in (`rebase_stored_refs`)?
    pub(crate) fn holds_stored_refs(&self, tp: u16) -> bool {
        crate::schema_sidecar::holds_stored_refs_in(self.stores, tp)
    }

    /// Does `tp` reach a `trie`?  A whole load of an image whose tries an older placement wrote
    /// files them again by a walk of the type (`loft_trie_refile`, C_BACKEND.md), so such a type
    /// is described as one holding references is.
    pub(crate) fn holds_trie(&self, tp: u16) -> bool {
        crate::schema_sidecar::holds_trie_in(self.stores, tp)
    }

    /// Does a load of a store minted as `tp` walk its type: to re-point its references, or to
    /// file an older placement's tries again?
    pub(crate) fn load_walks_type(&self, tp: u16) -> bool {
        self.holds_stored_refs(tp) || self.holds_trie(tp)
    }

    /// Prepare the sidecar of every root a store named by an untyped `reference` can have
    /// (`ir_store::sidecar_roots`), so the store's own type picks among them at run time as the
    /// interpreter reads it.  A root whose layout this backend cannot copy is left out, and
    /// `loft_sidecar_open` refuses a store of it aloud.  The store may be minted in another file,
    /// so in a split build the link unit's chooser answers (`link::SIDECAR_OPEN`).
    pub(crate) fn open_roots(&self) {
        if self.open_sidecars.borrow().is_none() {
            self.open_sidecars_of(crate::ir_store::sidecar_roots(self.data, self.stores));
        }
    }

    /// [`Self::open_roots`] for the root types `roots`.
    pub(crate) fn open_sidecars_of(&self, roots: Vec<u16>) {
        // The load or write reads the type table, whatever types this file knows itself.
        self.name_types();
        let mut open = std::collections::BTreeSet::new();
        for tp in roots {
            self.name_types();
            self.describe_type(tp);
            if self.copy_type(tp).is_err() {
                continue;
            }
            self.name_types();
            self.upgrade_of(tp);
            let _ = self.sidecar_of(tp);
            open.insert(tp);
        }
        self.open_sidecars
            .borrow_mut()
            .get_or_insert_default()
            .extend(open);
    }

    /// The C name of the sidecar a `store_persist_copy` of a store minted as `tp` writes.
    pub(crate) fn sidecar_of(&self, tp: u16) -> String {
        self.sidecars.borrow_mut().insert(tp);
        // A layout with a moved key order (`placement::KEY_ORDER`): an image written before it is
        // converted by a whole load, whose walk reads every type of the tree off the table.
        if self.needs_rekey(tp) {
            let _ = self.copy_type(tp);
        }
        format!("&loft_sidecar{}", self.table_suffix(tp))
    }

    /// The part of a per-type table's or helper's name that stands for type `tp`
    /// (`loft_sidecar<…>`, `loft_show<…>`, `loft_eq<…>`): its number, or in a split build its
    /// ident (`__<ident>`, [`Cx::type_ident`]).  The number moves when a type is added anywhere
    /// before it, and a unit is compiled apart from the program's other files (@PLN249 B10a).
    /// A builtin type keeps its number: the runtime defines its helpers (`loft_ser5`).  The
    /// double underscore keeps a type's name clear of the runtime's (`loft_show_text`).
    pub(crate) fn table_suffix(&self, tp: u16) -> String {
        if self.split_units.get() && tp >= crate::database::BASE_TYPES {
            format!("__{}", self.type_ident(tp))
        } else {
            tp.to_string()
        }
    }

    /// The types of a helper table (`show_types`, `eq_types`, `ser_types`) in the order their
    /// helpers are written: by number, or in a split build by the name [`Cx::table_suffix`]
    /// gives each, since type numbers follow the files the program reached first (@PLN249 B10).
    pub(crate) fn table_order(&self, types: &std::collections::BTreeSet<u16>) -> Vec<u16> {
        let mut out: Vec<u16> = types.iter().copied().collect();
        if self.split_units.get() {
            out.sort_by_cached_key(|&tp| self.table_suffix(tp));
        }
        out
    }

    /// A whole-image load of a store minted as `tp` converts an image of another layout
    /// (`@FR-L-Sound`, @PLN196): the converter builds its records through the parse table and
    /// copies through the type table, so `tp`'s closure is in both — with each `upgrade`
    /// routine's record, `old` struct and `Release`, which a converted record is handed to.
    ///
    /// A closure neither table can describe keeps the load refusing such an image, as it did.
    pub(crate) fn upgrade_of(&self, tp: u16) {
        if self.upgrades.borrow().contains(&tp) {
            return;
        }
        let mut types = vec![tp];
        for (item, r) in crate::parser::Parser::upgrade_routines(self.data) {
            types.extend([item, r.old, r.version]);
        }
        if types
            .iter()
            .all(|&t| self.parse_type(t).is_ok() && self.copy_type(t).is_ok())
        {
            self.upgrades.borrow_mut().insert(tp);
            self.name_types();
        }
    }

    /// The program's description of root `tp` for a converting load (`loft_upgrade`): the
    /// layout the interpreter's converter derives its map against (`Stores::upgrade_map`, the
    /// root and every routine's `old`), its type numbers by name, and the release.
    fn upgrade_table(&self, out: &mut String, tp: u16) {
        let mut roots = vec![tp];
        roots.extend(
            crate::parser::Parser::upgrade_routines(self.data)
                .values()
                .map(|r| r.old),
        );
        let desc = self.stores.layout_descriptor(&roots);
        let sx = self.table_suffix(tp);
        let text = format!("{}--facts--\n{}", desc.render_dump(), desc.render_facts());
        let mut v: Vec<String> = text.bytes().map(|b| b.to_string()).collect();
        v.push("0".into());
        let _ = writeln!(
            out,
            "static const char loft_upd{sx}[] = {{ {} }};",
            v.join(", ")
        );
        let names: Vec<String> = desc.names.values().map(|n| body::c_string(n)).collect();
        let ids: Vec<String> = desc.names.keys().map(u16::to_string).collect();
        let _ = writeln!(
            out,
            "static const char *const loft_upn{sx}[] = {{ {} }};\nstatic const uint16_t loft_upt{sx}[] = {{ {} }};",
            names.join(", "),
            ids.join(", ")
        );
        let _ = writeln!(
            out,
            "static const loft_upgrade loft_up{sx} = {{ loft_upd{sx}, loft_upn{sx}, loft_upt{sx}, {}, {} }};",
            names.len(),
            body::c_string(&self.stores.release().version)
        );
    }

    /// Always written: the heap ceiling's report (`loft_heap_moved`) names a type by it too.
    fn type_name_table(&self) -> String {
        let names: Vec<String> = self
            .stores
            .types
            .iter()
            .map(|t| body::c_string(&t.name))
            .collect();
        // A C99 initializer holds at least one element: a unit with no types (none the
        // stdlib leaves out) writes a null placeholder its count of 0 never reaches.
        format!(
            "static const char *const loft_tnames[] = {{ {} }};\nstatic const uint32_t loft_ntnames = {};\n",
            if names.is_empty() {
                "0".to_string()
            } else {
                names.join(", ")
            },
            names.len()
        )
    }

    /// Does `tp`'s layout hold a collection whose key order moved (C_BACKEND.md)?  An image of it
    /// written before is converted by a whole load (`loft_rekey_walk`).
    fn needs_rekey(&self, tp: u16) -> bool {
        crate::schema_sidecar::needs_rekey_in(self.stores, tp)
    }

    /// The rows of the copy table (`loft_ntypes`): one past the highest type it describes.
    fn table_rows(&self) -> u32 {
        self.copy_types
            .borrow()
            .union(&self.described.borrow())
            .max()
            .map_or(0, |m| u32::from(*m) + 1)
    }

    /// The sidecars: each type's `.dschema` text split where its slot line goes, and the
    /// layout the loader gates on.  Byte arrays rather than literals: a layout dump passes the
    /// 4095 characters a C99 literal is guaranteed.
    fn sidecar_table(&self) -> String {
        let bytes = |t: &str| -> String {
            let mut v: Vec<String> = t.bytes().map(|b| b.to_string()).collect();
            v.push("0".into());
            format!("{{ {} }}", v.join(", "))
        };
        let mut out = String::new();
        for &tp in self.sidecars.borrow().iter() {
            let id = crate::schema_sidecar::LayoutIdentity::of_store(self.stores, u16::MAX, tp);
            let text = id.to_sidecar();
            let sx = self.table_suffix(tp);
            let marker = format!("slot={}\n", u16::MAX);
            let (before, after) = text.split_once(&marker).unwrap_or((&text, ""));
            let _ = writeln!(out, "static const char loft_scb{sx}[] = {};", bytes(before));
            let _ = writeln!(out, "static const char loft_sca{sx}[] = {};", bytes(after));
            let _ = writeln!(
                out,
                "static const char loft_scd{sx}[] = {};",
                bytes(&id.dump)
            );
            let up = if self.upgrades.borrow().contains(&tp) {
                self.upgrade_table(&mut out, tp);
                format!("&loft_up{sx}")
            } else {
                "0".to_string()
            };
            let _ = writeln!(
                out,
                "static const loft_sidecar loft_sidecar{sx} = {{ {tp}, loft_scb{sx}, loft_sca{sx}, UINT64_C({}), loft_scd{sx}, {}, {}, {}, {}, {up} }};",
                id.layout_hash,
                body::c_string(&self.stores.release().oldest),
                body::c_string(&self.stores.release().bridge),
                if self.load_walks_type(tp) {
                    "loft_types"
                } else {
                    "0"
                },
                if id.dump.contains(crate::placement::KEY_ORDER) {
                    format!("loft_types, {}", self.table_rows())
                } else {
                    "0, 0".to_string()
                }
            );
        }
        out
    }

    /// The chooser of a store named by an untyped `reference`: the sidecar of the store's own
    /// type, among every root the program can mint; empty where nothing asks for one.  A split
    /// build's is the link unit's (`link::SIDECAR_OPEN`).
    fn sidecar_chooser(&self) -> String {
        let mut out = String::new();
        if let Some(open) = self.open_sidecars.borrow().as_ref() {
            out.push_str(
                "static const loft_sidecar *loft_sidecar_open(loft_cx *cx, loft_ref r, const char *who) {\n    \
                 if (r.store_nr == 0xFFFF || r.store_nr >= cx->nstores) return 0;\n    \
                 switch (LOFT_KNOWN(cx->stores[r.store_nr])) {\n",
            );
            for tp in open {
                let _ = writeln!(
                    out,
                    "    case {tp}: return &loft_sidecar{};",
                    self.table_suffix(*tp)
                );
            }
            out.push_str(
                "    default: break;\n    }\n    \
                 fprintf(stderr, \"%s: refusing a value whose type this program has no layout for.\\n\", who);\n    \
                 return 0;\n}\n",
            );
        }
        out
    }

    /// The C name of plain enum type `tp`'s value names, indexed by value (1-based).
    pub(crate) fn enum_names(&self, tp: u16) -> String {
        self.enum_names.borrow_mut().insert(tp);
        format!("loft_enum{}", self.table_suffix(tp))
    }

    /// The C name of record type `tp`'s default bytes — what the interpreter's default walk
    /// writes into a new record of it (`Stores::set_default_value`), computed by running that
    /// walk on a copy of the stores, so the two cannot disagree.  The record closures of several
    /// files share starts as zeroes: a file knows of another's capture where it lies, not its
    /// null, and the closure that reads a number has written it.
    pub(crate) fn default_image(&self, tp: u16) -> (String, u32) {
        let size = u32::from(self.stores.size(tp));
        // (A type this file never builds has no row.)
        let shared =
            (self.stores.types.get(tp as usize)).is_some_and(|t| t.name.contains(PROGRAM_RECORD));
        if shared {
            (self.defaults.borrow_mut())
                .entry(tp)
                .or_insert_with(|| vec![0; size as usize]);
        } else if !self.defaults.borrow().contains_key(&tp) {
            let mut scratch = self.scratch.borrow_mut();
            // The clone keeps the schema and no stores; `max` still counts the original's.
            let s = scratch.get_or_insert_with(|| {
                let mut s = self.stores.clone();
                s.max = 0;
                s
            });
            let r = s.database(size.div_ceil(8) + 1);
            s.set_default_value(tp, &r);
            let bytes = s.store(&r).read_span(r.rec, r.pos, size).to_vec();
            self.defaults.borrow_mut().insert(tp, bytes);
        }
        (format!("loft_dflt_{}", self.type_ident(tp)), size)
    }

    /// Is record type `tp`'s default image all zero bytes, so a zero fill already writes it?
    pub(crate) fn default_is_zero(&self, tp: u16) -> bool {
        self.default_image(tp);
        self.defaults
            .borrow()
            .get(&tp)
            .is_some_and(|b| b.iter().all(|x| *x == 0))
    }

    /// @PLN204 — the shape a LOCAL of type `tp` is held in, in a function whose body is
    /// `body32` (written under the 32-bit regime, `Data::body_width32`): `int32_t` for an
    /// integer whose type fits 32 bits, because there every value is narrowed before it is
    /// held (`OpNarrow32`, a narrowed call result, `loft_n32` where a 64-bit value is stored).
    /// Everywhere else [`Self::ctype`]: a 64-bit body's `i32` local keeps the wide value it was
    /// given, as the interpreter's 8-byte slot does (`931b-i32-accepted-forms-run`), and a
    /// parameter, a result, a tuple member and a function type stay 64-bit, so two bodies of
    /// different regimes meet through `loft_w64` / `loft_n32`, which keep null as null.
    pub(crate) fn local_ctype(&self, tp: &Type, body32: bool) -> Option<CType> {
        match tp.base() {
            Type::Integer(spec) if body32 && spec.is_width32() && !no_c_int32() => {
                Some(CType::Int32)
            }
            _ => self.ctype(tp),
        }
    }

    /// The C shape of `tp`, nullable or not — a null is held in the same shape — or `None`.
    pub(crate) fn ctype(&self, tp: &Type) -> Option<CType> {
        match tp.base() {
            // @PLN217 — a 32-bit build (`--width 32`) holds an integer that is 32-bit by
            // declaration in `int32_t` everywhere — a parameter, a result, a tuple member, a
            // function type — as `local_ctype` holds a local: every body is under the regime
            // there, so no boundary is left for two widths to meet at.  `i64` stays 64-bit.
            Type::Integer(spec) if width32_c() && spec.is_width32() => Some(CType::Int32),
            // A narrow integer is held as a plain one: its range is enforced where a value
            // enters it (`OpRangeDefault`) and where a field stores it.
            Type::Integer(_) => Some(CType::Int),
            Type::Boolean => Some(CType::Bool),
            Type::Float => Some(CType::Float),
            Type::Single => Some(CType::Single),
            Type::Character => Some(CType::Char),
            Type::Function(..) => Some(CType::Fn),
            Type::Text(_) => Some(CType::Text),
            Type::Reference(..)
            | Type::Vector(..)
            | Type::Hash(..)
            | Type::Sorted(..)
            | Type::Index(..)
            | Type::Radix(..)
            | Type::Trie(..)
            | Type::Iterator(..)
            | Type::Enum(_, true, _) => Some(CType::Ref),
            Type::Enum(_, false, _) => Some(CType::Enum),
            Type::Tuple(elems) => {
                // A text inside a tuple would be copied with the tuple and freed twice.
                let shapes = elems
                    .iter()
                    .map(|e| self.ctype(e).filter(|c| !matches!(c, CType::Void)))
                    .collect::<Option<Vec<_>>>()?;
                Some(CType::Tuple(self.tuple_id(shapes)))
            }
            Type::Void => Some(CType::Void),
            _ => None,
        }
    }

    /// `@FR-B-RefType-Return` — C return shape of definition `d` under place-twin mask `places`.
    /// A `-> &scalar` / `-> &text` function returns `CType::Ref` (`loft_ref`) when its borrowed
    /// parameter is a heap container or a store-link twin, and `CType::Ptr` (`<held> *`) when it
    /// forwards a stack-backed `&scalar` / `&text` parameter.
    pub(crate) fn return_ctype(&self, d: u32, places: u64) -> Option<CType> {
        let def = self.data.def(d);
        let def_body = self.data.body(d);
        if let Type::RefVar(inner) = def.returned().base()
            && def.returned_ref
        {
            let p = if def.returned_ref_param == u16::MAX {
                0
            } else {
                def.returned_ref_param as usize
            };
            if let Some(attr) = def.attributes().get(p)
                && let Type::RefVar(p_inner) = attr.typedef.base()
                && (crate::data::is_scalar(p_inner.base())
                    || matches!(p_inner.base(), Type::Text(_) | Type::Tuple(_)))
            {
                let store_param = (p < 64 && places & (1 << p) != 0)
                    || def_body
                        .variables()
                        .arguments()
                        .get(p)
                        .is_some_and(|&v| def_body.variables().is_store_text_link(v));
                if store_param {
                    return Some(CType::Ref);
                }
                let inner_c = self.ctype(inner)?;
                return LinkTarget::of(inner_c).map(CType::Ptr);
            }
            return Some(CType::Ref);
        }
        self.ctype(def.returned())
    }

    /// Does tuple struct `id` hold a text at any depth, which it owns and must copy and free?
    pub(crate) fn tuple_has_text(&self, id: u32) -> bool {
        self.tuple_shapes(id).into_iter().any(|c| match c {
            CType::Text => true,
            CType::Tuple(inner) => self.tuple_has_text(inner),
            _ => false,
        })
    }

    /// @PLN229 B0 — tuple struct `id`'s name part: one letter per member's C shape, a nested
    /// tuple or a transient record as a letter, its part's length and the part — so two shapes
    /// never share a name, and the name does not depend on which tuple the writer met first.
    fn tuple_code(&self, id: u32) -> String {
        self.tuple_shapes(id)
            .iter()
            .map(|c| self.shape_code(*c))
            .collect()
    }

    /// One shape as a name spells it: a letter, or a tuple or record with its members' code
    /// behind its length, so a run of shapes reads back one way.
    pub(crate) fn shape_code(&self, c: CType) -> String {
        match c {
            CType::Int => "l".to_string(),
            CType::Int32 => "i".to_string(),
            CType::Bool => "b".to_string(),
            CType::Text => "t".to_string(),
            CType::Ref => "r".to_string(),
            CType::Enum => "e".to_string(),
            CType::Float => "d".to_string(),
            CType::Single => "f".to_string(),
            CType::Char => "c".to_string(),
            CType::Fn => "n".to_string(),
            CType::Ptr(_) => "p".to_string(),
            CType::TrVec => "v".to_string(),
            CType::Void => "z".to_string(),
            CType::Tuple(t) => {
                let inner = self.tuple_code(t);
                format!("T{}{inner}", inner.len())
            }
            CType::Tr(g) => {
                let ident = self.type_ident(g);
                format!("R{}{ident}", ident.len())
            }
        }
    }

    /// @PLN229 B0 — `text` with every tuple struct named from its members' shapes
    /// (`loft_tup_<code>`, [`Cx::tuple_code`]) in place of its number of first use
    /// (`loft_tup<n>`, and a cast's `loft_tup<n>_as<m>`), in one pass: a unit's C then changes only
    /// where a tuple it uses changes.  A unit with no tuple is returned as it is.
    pub(crate) fn name_tuples(&self, text: String) -> String {
        let n = self.tuples.borrow().len();
        if n == 0 {
            return text;
        }
        let codes: Vec<String> = (0..n as u32).map(|i| self.tuple_code(i)).collect();
        // The number at the start of `s` that names a tuple, and how many bytes it takes.
        let number = |s: &str| -> Option<(usize, usize)> {
            let digits = s.bytes().take_while(u8::is_ascii_digit).count();
            let i = s[..digits].parse::<usize>().ok().filter(|&i| i < n)?;
            Some((i, digits))
        };
        let mut out = String::with_capacity(text.len() + text.len() / 64);
        let mut rest = text.as_str();
        while let Some(at) = rest.find("loft_tup") {
            let after = &rest[at + "loft_tup".len()..];
            out.push_str(&rest[..at]);
            out.push_str("loft_tup");
            let Some((i, len)) = number(after) else {
                rest = after;
                continue;
            };
            out.push('_');
            out.push_str(&codes[i]);
            rest = &after[len..];
            if let Some(cast) = rest.strip_prefix("_as")
                && let Some((j, len)) = number(cast)
            {
                out.push_str("_as_");
                out.push_str(&codes[j]);
                rest = &cast[len..];
            }
        }
        out.push_str(rest);
        out
    }

    /// The number of the tuple struct with these element shapes, made on first use.
    pub(crate) fn tuple_id(&self, shapes: Vec<CType>) -> u32 {
        let mut t = self.tuples.borrow_mut();
        if let Some(i) = t.iter().position(|s| *s == shapes) {
            return i as u32;
        }
        t.push(shapes);
        (t.len() - 1) as u32
    }

    /// @PLN217 — the C function that converts a tuple of struct `from` to struct `to`, or
    /// `None` when a member cannot be converted.  Two structs of one loft tuple type meet in a
    /// 32-bit body (a 32-bit build, or a `#width 32` file in a 64-bit one): a literal is shaped
    /// by its members (an operator's result is `int64_t`, a 32-bit local `int32_t`) while the
    /// place it goes to is shaped by its declared type.  A member converts as a scalar store
    /// does: `loft_n32` narrows (null when it does not fit), `loft_w64` widens, keeping null as
    /// null — both read the context, so the function takes `cx` and is called with it.
    pub(crate) fn tuple_cast(&self, from: u32, to: u32) -> Option<String> {
        let (a, b) = (self.tuple_shapes(from), self.tuple_shapes(to));
        if a.len() != b.len() {
            return None;
        }
        for (x, y) in a.iter().zip(&b) {
            let ok = x == y
                || matches!(
                    (x, y),
                    (CType::Int, CType::Int32) | (CType::Int32, CType::Int)
                )
                || matches!((x, y), (CType::Tuple(p), CType::Tuple(q)) if self.tuple_cast(*p, *q).is_some());
            if !ok {
                return None;
            }
        }
        self.tuple_casts.borrow_mut().insert((from, to));
        Some(format!("loft_tup{from}_as{to}"))
    }

    /// The element shapes of tuple struct `id`.
    pub(crate) fn tuple_shapes(&self, id: u32) -> Vec<CType> {
        self.tuples.borrow()[id as usize].clone()
    }

    /// The initial value of a local of shape `c`: its null.
    pub(crate) fn initial(&self, c: CType) -> String {
        match c {
            CType::Int => "LOFT_NULL".into(),
            CType::Int32 => "LOFT_NULL32".into(),
            CType::Bool => "LOFT_BOOL_NULL".into(),
            CType::Text => "{ 0, 0, 0 }".into(),
            CType::Ref => "{ 0xFFFF, 0, 0, 0 }".into(),
            CType::Enum => "255".into(),
            CType::Float => "(double) NAN".into(),
            CType::Single => "(float) NAN".into(),
            CType::Char => "0".into(),
            CType::Fn => "{ LOFT_NULL, { 0xFFFF, 0, 0, 0 } }".into(),
            CType::Tuple(id) => {
                let fields: Vec<String> = self
                    .tuple_shapes(id)
                    .into_iter()
                    .map(|e| self.initial(e))
                    .collect();
                format!("{{ {} }}", fields.join(", "))
            }
            CType::Ptr(_) | CType::Tr(_) | CType::TrVec => "0".into(),
            CType::Void => String::new(),
        }
    }

    /// Register type `tp`, and every type it reaches, in the unit's copy table — or refuse a
    /// record holding a linked group, which a field-by-field copy would split.
    pub(crate) fn copy_type(&self, tp: u16) -> Result<(), String> {
        use crate::database::Parts;
        if self.copy_types.borrow().contains(&tp) {
            return Ok(());
        }
        let t = self
            .stores
            .types
            .get(tp as usize)
            .ok_or("an unknown type")?;
        self.copy_types.borrow_mut().insert(tp);
        let r = match &t.parts {
            // A linked group's members name one record set: its views are indexed again over
            // the copied owner (`loft_relink_group_views`), whatever collection it is.
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => {
                fields.iter().try_for_each(|f| self.copy_type(f.content))
            }
            Parts::Vector(c)
            | Parts::ChildRec(c)
            | Parts::Sorted(c, _)
            | Parts::Hash(c, _)
            | Parts::Index(c, _)
            | Parts::Ordered(c, _)
            | Parts::Array(c)
            | Parts::Radix(c, _)
            | Parts::Trie(c, _) => self.copy_type(*c),
            Parts::Enum(values) => values
                .iter()
                .filter(|(v, _)| *v != u16::MAX)
                .try_for_each(|(v, _)| self.copy_type(*v)),
            Parts::Base
            | Parts::Byte(..)
            | Parts::Short(..)
            | Parts::Int(..)
            | Parts::IntRaw(..)
            | Parts::ShortRaw(..)
            | Parts::DbRef => Ok(()),
        };
        if r.is_err() {
            self.copy_types.borrow_mut().remove(&tp);
        }
        r
    }

    /// The emitted code names the type table whether or not any type is registered.
    pub(crate) fn name_types(&self) {
        self.names_types.set(true);
    }

    /// Put type `tp`, and every type it reaches, in the type table as a description.
    pub(crate) fn describe_type(&self, tp: u16) {
        use crate::database::Parts;
        let Some(t) = self.stores.types.get(tp as usize) else {
            return;
        };
        if !self.described.borrow_mut().insert(tp) {
            return;
        }
        match &t.parts {
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => {
                for f in fields {
                    self.describe_type(f.content);
                    // A stored reference's target, which a walk that follows it reads
                    // (`loft_par_move_rows`).
                    if f.target != u16::MAX {
                        self.describe_type(f.target);
                    }
                }
            }
            Parts::Vector(c)
            | Parts::ChildRec(c)
            | Parts::Sorted(c, _)
            | Parts::Hash(c, _)
            | Parts::Index(c, _)
            | Parts::Ordered(c, _)
            | Parts::Array(c) => self.describe_type(*c),
            Parts::Enum(values) => {
                for (v, _) in values {
                    if *v != u16::MAX {
                        self.describe_type(*v);
                    }
                }
            }
            _ => {}
        }
    }

    /// May a value of type `tp` move to another store whole (@FR-H-SwapIn)?  Not when its tree
    /// holds a stored reference, which could name the store it moves from
    /// (`Stores::tree_holds_no_stored_refs`).
    pub(crate) fn swap_safe(&self, tp: u16) -> bool {
        fn walk(stores: &Stores, tp: u16, seen: &mut Vec<u16>) -> bool {
            use crate::database::Parts;
            if seen.contains(&tp) {
                return true;
            }
            seen.push(tp);
            match stores.types.get(tp as usize).map(|t| &t.parts) {
                Some(Parts::Struct(fields) | Parts::EnumValue(_, fields)) => fields
                    .iter()
                    .all(|f| f.target == u16::MAX && walk(stores, f.content, seen)),
                Some(Parts::Enum(values)) => values
                    .iter()
                    .all(|(v, _)| *v == u16::MAX || walk(stores, *v, seen)),
                Some(
                    Parts::Vector(c)
                    | Parts::Sorted(c, _)
                    | Parts::Array(c)
                    | Parts::Ordered(c, _)
                    | Parts::Hash(c, _)
                    | Parts::Index(c, _)
                    | Parts::Radix(c, _)
                    | Parts::Trie(c, _)
                    | Parts::ChildRec(c),
                ) => walk(stores, *c, seen),
                Some(Parts::DbRef) | None => false,
                Some(_) => true,
            }
        }
        walk(self.stores, tp, &mut Vec::new())
    }

    /// A struct's field rows, `loft_fields_<ident>` ([`Cx::type_ident`]): each field's byte position, its type, whether it
    /// is a view member of a linked group (it borrows its records), whether it is hidden (a
    /// `#`-named field), its group, and a stored reference's target type (`Field::target`).
    fn field_rows(&self, tp: u16, fields: &[crate::database::Field]) -> String {
        let list: Vec<String> = fields
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let hidden = u8::from(f.name.starts_with('#'));
                let (view, group) = match crate::database::Field::group_owner(fields, i) {
                    Some(o) if o != i => {
                        let elem = self.stores.content(f.content);
                        let nullable =
                            elem != u16::MAX && self.stores.nullable_some_variant(elem).is_some();
                        (1 + u8::from(nullable), o + 1)
                    }
                    Some(o) => (0, o + 1),
                    None => (0, 0),
                };
                format!(
                    "{{ {}, {}, {view}, {hidden}, {group}, {} }}",
                    f.position, f.content, f.target
                )
            })
            .collect();
        format!(
            "static const loft_fld loft_fields_{}[] = {{ {} }};",
            self.type_ident(tp),
            if list.is_empty() {
                "{ 0, 0, 0, 0, 0, 0xFFFF }".into()
            } else {
                list.join(", ")
            }
        )
    }

    /// The copy table: one `loft_tdesc` per registered type, at its type number.
    fn copy_table(&self) -> String {
        use crate::database::Parts;
        let types: std::collections::BTreeSet<u16> = self
            .copy_types
            .borrow()
            .union(&self.described.borrow())
            .copied()
            .collect();
        // An empty table is still an array: a unit of a split build declares it as the shared
        // unit defines it, and whether the program needs a row is the whole program's question,
        // which a job that builds one member of a `use` cycle (@PLN249 B18) answers without its
        // partners' bodies.
        if types.is_empty() {
            return if self.names_types.get() {
                "static const loft_tdesc loft_types[1] = {{ 0 }};\nstatic const uint32_t loft_ntypes = 0;\n".to_string()
            } else {
                String::new()
            };
        }
        let mut out = String::new();
        let mut rows = Vec::new();
        for &tp in &types {
            let t = &self.stores.types[tp as usize];
            let size = self.stores.size(tp);
            let row = match &t.parts {
                Parts::Base if tp == 5 || t.name == "text" => {
                    format!("{{ LOFT_T_TEXT, {size}, 0, 0, 0, 0 }}")
                }
                Parts::Struct(fields) | Parts::EnumValue(_, fields) => {
                    let _ = writeln!(out, "{}", self.field_rows(tp, fields));
                    format!(
                        "{{ LOFT_T_STRUCT, {size}, 0, {}, loft_fields_{}, 0 }}",
                        fields.len(),
                        self.type_ident(tp)
                    )
                }
                Parts::Vector(c) | Parts::Sorted(c, _) => {
                    format!("{{ LOFT_T_VECTOR, {size}, {c}, 0, 0, 0 }}")
                }
                Parts::Hash(c, _) => format!("{{ LOFT_T_HASH, {size}, {c}, 0, 0, 0 }}"),
                Parts::Index(c, _) => format!("{{ LOFT_T_INDEX, {size}, {c}, 0, 0, 0 }}"),
                Parts::Radix(c, _) => format!("{{ LOFT_T_RADIX, {size}, {c}, 0, 0, 0 }}"),
                Parts::Trie(c, _) => format!("{{ LOFT_T_TRIE, {size}, {c}, 0, 0, 0 }}"),
                Parts::Ordered(c, _) | Parts::Array(c) => {
                    format!("{{ LOFT_T_ORDERED, {size}, {c}, 0, 0, 0 }}")
                }
                Parts::ChildRec(c) => format!("{{ LOFT_T_CHILD, {size}, {c}, 0, 0, 0 }}"),
                Parts::Enum(values) if values.iter().any(|(v, _)| *v != u16::MAX) => {
                    let list: Vec<String> = values.iter().map(|(v, _)| v.to_string()).collect();
                    let _ = writeln!(
                        out,
                        "static const uint16_t loft_variants{tp}[] = {{ {} }};",
                        list.join(", ")
                    );
                    format!(
                        "{{ LOFT_T_ENUM, {size}, 0, {}, 0, loft_variants{tp} }}",
                        values.len()
                    )
                }
                Parts::DbRef => format!("{{ LOFT_T_DBREF, {size}, 0, 0, 0, 0 }}"),
                _ => format!("{{ LOFT_T_SCALAR, {size}, 0, 0, 0, 0 }}"),
            };
            // `owns_heap`: the Rust store's own answer (`Stores::type_owns_heap`), never re-derived;
            // a hash's or an index's key parts, which its copy re-files by; `linked`, the type's
            // own flag.
            // A `sorted` is a vector row; its key parts are what tell it from a plain vector
            // where the key order moved (`loft_rekey_walk`).
            let keys = if matches!(
                t.parts,
                Parts::Hash(..)
                    | Parts::Sorted(..)
                    | Parts::Index(..)
                    | Parts::Radix(..)
                    | Parts::Trie(..)
                    | Parts::Ordered(..)
            ) {
                let (name, n) = self.keys_of(tp);
                format!("{name}, {n}")
            } else {
                "0, 0".into()
            };
            // `@FR-H-Handle`: 2 for the `File` record, 1 for a type that can hold one.
            let file = if t.name == "File" {
                2
            } else {
                u8::from(self.stores.type_holds_file(tp))
            };
            let enum_top = plain_enum_top(&t.parts);
            let functions = function_column(&mut out, tp, t);
            let row = format!(
                "{}, {}, {keys}, {}, {file}, {enum_top}{functions} }}",
                row.strip_suffix(" }").unwrap_or(&row),
                u8::from(self.stores.type_owns_heap(tp)),
                u8::from(self.stores.is_linked(tp))
            );
            rows.push(format!("    [{tp}] = {row},"));
        }
        let max = types.iter().max().copied().unwrap_or(0);
        let _ = writeln!(
            out,
            "static const loft_tdesc loft_types[{}] = {{\n{}\n}};",
            u32::from(max) + 1,
            rows.join("\n")
        );
        let _ = writeln!(
            out,
            "static const uint32_t loft_ntypes = {};",
            u32::from(max) + 1
        );
        out
    }

    /// The tuple structs, each after the ones it holds, and the default images.
    #[expect(
        clippy::too_many_lines,
        reason = "one writer per typedef form, in the order C needs them declared"
    )]
    fn typedefs(&self) -> String {
        let mut out = String::new();
        // The table names the key parts of the hashes in it, so it is written first.
        let table = self.copy_table();
        for tp in self.key_types.borrow().iter() {
            let parts: Vec<String> = self.stores.types[*tp as usize]
                .keys
                .iter()
                .map(|k| format!("{{ {}, {}, {} }}", k.type_nr, k.position, k.start))
                .collect();
            let _ = writeln!(
                out,
                "static const loft_key loft_keys_{}[] = {{ {} }};",
                self.type_ident(*tp),
                if parts.is_empty() {
                    "{ 0, 0, 0 }".into()
                } else {
                    parts.join(", ")
                }
            );
        }
        out.push_str(&table);
        out.push_str(&self.sidecar_table());
        out.push_str(&self.type_name_table());
        for tp in self.enum_names.borrow().iter() {
            let count = match &self.stores.types[*tp as usize].parts {
                crate::database::Parts::Enum(values) => values.len(),
                _ => 0,
            };
            let names: Vec<String> = (1..=count)
                .map(|v| body::c_string(self.stores.enum_val(*tp, v as u8)))
                .collect();
            let _ = writeln!(
                out,
                "static const char *const loft_enum{}[] = {{ \"\", {} }};",
                self.table_suffix(*tp),
                names.join(", ")
            );
        }
        // In the order of the lines, not of the type numbers: a type's number follows the
        // order the build met it in, and a file built alone meets its types in another order
        // than the whole program (@PLN249's gate, REPRODUCIBLE_OUTPUT.md).
        let mut defaults: Vec<String> = self
            .defaults
            .borrow()
            .iter()
            .map(|(tp, bytes)| {
                let list: Vec<String> = bytes.iter().map(u8::to_string).collect();
                format!(
                    "static const uint8_t loft_dflt_{}[{}] = {{ {} }};",
                    self.type_ident(*tp),
                    bytes.len().max(1),
                    if list.is_empty() {
                        "0".to_string()
                    } else {
                        list.join(", ")
                    }
                )
            })
            .collect();
        defaults.sort();
        for line in defaults {
            let _ = writeln!(out, "{line}");
        }
        // `@FR-R-Apart` instance 2: each record of fixed-length float vectors as its value.
        if let Some(ap2) = self.ap2.get() {
            let mut types: Vec<&crate::lower::apart_value::ApLayout> = ap2.types.values().collect();
            types.sort_by(|a, b| a.rust.cmp(&b.rust));
            for t in types {
                let fields: Vec<String> = t
                    .fields
                    .iter()
                    .enumerate()
                    .map(|(k, f)| format!("double f{k}[{}];", f.len.max(1)))
                    .collect();
                let _ = writeln!(
                    out,
                    "typedef struct {{ {} }} loft_ap_{};",
                    fields.join(" "),
                    t.rust
                );
            }
        }
        for (id, shapes) in self.tuples.borrow().iter().enumerate() {
            let fields: Vec<String> = shapes
                .iter()
                .enumerate()
                .map(|(i, c)| format!("{} f{i};", held(self, *c)))
                .collect();
            let _ = writeln!(
                out,
                "typedef struct {{ {} }} loft_tup{id};",
                fields.join(" ")
            );
        }
        let casts = self.tuple_casts.borrow();
        for &(from, to) in casts.iter() {
            let _ = writeln!(
                out,
                "static loft_tup{to} loft_tup{from}_as{to}(loft_cx *cx, loft_tup{from} t);"
            );
        }
        for &(from, to) in casts.iter() {
            let members: Vec<String> = self
                .tuple_shapes(from)
                .iter()
                .zip(self.tuple_shapes(to))
                .enumerate()
                .map(|(i, (x, y))| match (x, y) {
                    (CType::Int, CType::Int32) => format!("loft_n32(cx, t.f{i})"),
                    (CType::Int32, CType::Int) => format!("loft_w64(cx, t.f{i})"),
                    (CType::Tuple(p), CType::Tuple(q)) if *p != q => {
                        format!("loft_tup{p}_as{q}(cx, t.f{i})")
                    }
                    _ => format!("t.f{i}"),
                })
                .collect();
            let _ = writeln!(
                out,
                "static loft_tup{to} loft_tup{from}_as{to}(loft_cx *cx, loft_tup{from} t) {{ loft_tup{to} r = {{ {} }}; return r; }}",
                members.join(", ")
            );
        }
        drop(casts);
        out.push_str(&self.show_code());
        for &tp in self.swap_worlds.borrow().iter() {
            let call = self.show_top_call(tp, "s", "r", "2");
            let _ = writeln!(
                out,
                "static void loft_swap_show{}(loft_cx *cx, loft_text *s, loft_ref r) {{ {call}; }}",
                self.table_suffix(tp)
            );
        }
        out.push_str(&self.deliver_code());
        out.push_str(&self.eq_code());
        out.push_str(&self.ser_code());
        out.push_str(&self.unicode_code());
        out.push_str(&self.const_code());
        out
    }

    /// The C name of compile-time constant `d`'s vector, or a refusal when it was not built.
    pub(crate) fn const_ref(&self, d: u32) -> Result<String, String> {
        if self.data.def(d).const_ref.is_none() {
            return Err("a constant that was not built".into());
        }
        self.consts.borrow_mut().insert(d);
        Ok(format!("loft_const_{}", self.const_ident(d)))
    }

    /// The part of a C name that stands for constant `d` (`loft_const_<ident>`,
    /// `loft_cwords_<ident>`): the constant's own name made an identifier ([`c_ident`]), never its
    /// definition number, which moves whenever a definition is added before it (@PLN229: a
    /// unit's text depends on the constants it reads, not on the others).  Two constants that
    /// share a name keep their number beside it, so no two C names collide.
    /// @PLN249 B10b — a per-file build names a constant by its file's key and its name, as it
    /// names a type (`type_ident`): whether another file defines a constant of the same name is
    /// no fact a file's unit built apart can see, so a number beside a shared name would differ
    /// between the whole build and the file built alone.
    fn const_ident(&self, d: u32) -> String {
        let all = self.const_idents.get_or_init(|| {
            let keys = self
                .data
                .per_file
                .then(|| crate::headers::FileKeys::new(self.data));
            let built: Vec<(u32, String)> = (0..self.data.definitions())
                .filter(|&c| self.data.def(c).const_ref.is_some())
                .map(|c| {
                    let def = self.data.def(c);
                    let name = match &keys {
                        Some(k) => format!("{}::{}", k.of(self.data, def.source), def.name),
                        None => def.name.clone(),
                    };
                    (c, c_ident(&name))
                })
                .collect();
            let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
            for (_, n) in &built {
                *seen.entry(n.as_str()).or_default() += 1;
            }
            built
                .iter()
                .map(|(c, n)| {
                    (
                        *c,
                        if seen[n.as_str()] > 1 {
                            format!("{n}_{c}")
                        } else {
                            n.clone()
                        },
                    )
                })
                .collect()
        });
        all.get(&d).cloned().unwrap_or_else(|| d.to_string())
    }

    /// Each constant's store, as words, and `loft_init`, which loads them before `main` runs.
    /// Beside the constants this program's code reads, every built constant of a file placed
    /// from its header (@PLN249): that file's unit, compiled apart, reads it by name and
    /// defines neither its store nor its load.
    fn const_code(&self) -> String {
        let mut out = String::new();
        let mut init = String::from("static void loft_init(loft_cx *cx) {\n");
        let mut consts = self.consts.borrow().clone();
        if !self.data.placed_sources.is_empty() {
            consts.extend((0..self.data.definitions()).filter(|&d| {
                let def = self.data.def(d);
                def.const_ref.is_some() && self.data.placed_sources.contains(&def.source)
            }));
        }
        for &d in &consts {
            let Some(r) = self.data.def(d).const_ref else {
                continue;
            };
            let (n, words) = const_words(self.stores, &r);
            let c = self.const_ident(d);
            let _ = writeln!(
                out,
                "static const uint32_t loft_cwords_{c}[] = {{ {words} }};\nLOFT_STATE loft_ref loft_const_{c};"
            );
            let _ = writeln!(
                init,
                "    loft_const_{c} = loft_const_store(cx, loft_cwords_{c}, {n});"
            );
        }
        init.push_str("}\n");
        out.push_str(&init);
        out
    }
}

/// `tp` in a word, for a refusal: its variant's name.
pub(crate) fn type_word(tp: &Type) -> String {
    let full = format!("{:?}", tp.base());
    full.split(['(', ' ', '{'])
        .next()
        .unwrap_or("type")
        .to_string()
}

/// `@FR-Fact-Twin` — the C identifier of `key`, spelling every assumption in the C writer's
/// fixed suffix order (`__dv`, `_pl<mask>`, `__inv`, `__nk`, `__apr`, `__apv`, `__kh`,
/// `__nn<hex>`, `__ap`, `__d`, `__vf`, `__rg`).  A plain key spells the function itself.
#[must_use]
pub(crate) fn spell_twin(data: &Data, key: &crate::twins::TwinKey) -> String {
    use crate::twins::Assumption;
    let places = key.assume.place_mask();
    let inv = if key.has(Assumption::Inputs) {
        "__inv"
    } else {
        ""
    };
    let kh = if key.has(Assumption::Kept) {
        "__kh"
    } else {
        ""
    };
    let nn_params = key.assume.non_sentinel_params();
    let mut nn_bits = 0u64;
    let mut nn_high = String::new();
    for p in nn_params {
        if p < 64 {
            nn_bits |= 1u64 << p;
        } else {
            let _ = write!(nn_high, "_{p}");
        }
    }
    let kh = if nn_bits == 0 && nn_high.is_empty() {
        kh.to_string()
    } else {
        format!("{kh}__nn{nn_bits:x}{nn_high}")
    };
    let nk = if key.has(Assumption::NoKeep) {
        "__nk"
    } else {
        ""
    };
    let apr = if key.has(Assumption::Apart) {
        "__apr"
    } else {
        ""
    };
    let apv = if key.has(Assumption::ApartValue) {
        "__apv"
    } else {
        ""
    };
    let ap = if key.has(Assumption::AppendBuf) {
        "__ap"
    } else {
        ""
    };
    let ds = if key.has(Assumption::Destination(0)) {
        "__d"
    } else {
        ""
    };
    let vf = if key.has(Assumption::Fast) {
        "__vf"
    } else {
        ""
    };
    let rg = if key.has(Assumption::Interval) {
        "__rg"
    } else {
        ""
    };
    let dv = if key.has(Assumption::DecodeView) {
        "__dv"
    } else {
        ""
    };
    if places == 0 {
        format!(
            "{}{dv}{inv}{nk}{apr}{apv}{kh}{ap}{ds}{vf}{rg}",
            c_name(data, key.of)
        )
    } else {
        format!(
            "{}{dv}_pl{places}{inv}{nk}{apr}{apv}{kh}{ap}{ds}{vf}{rg}",
            c_name(data, key.of)
        )
    }
}

impl Cx<'_> {
    /// `v`'s rank among the variables of `d` the C writer writes: its number with every work
    /// text C never writes ([`body::fnref_only_texts`]) below it taken out, or `None` for one
    /// of those.  The one numbering every C name of a variable takes ([`body::var_name`]).
    pub(crate) fn c_rank(&self, d: u32, v: u16) -> Option<u16> {
        if let Some(r) = self.c_ranks.borrow().get(&d) {
            return r.get(v as usize).copied().unwrap_or(Some(v));
        }
        let def_body = self.data.body(d);
        let mut skip = body::fnref_only_texts(def_body, self.data);
        let count = def_body.variables().count();
        skip.extend((0..count).filter(|&u| def_body.variables().is_moved_from(u)));
        let mut next = 0u16;
        let ranks: Vec<Option<u16>> = if crate::keys::renumber_vars_enabled() {
            // @PLN253 B7 — ranked by the code: the arguments, then each local where the body
            // first names it, then the ones it never names.  A variable keeps the number pass 1
            // gave it, and pass 1's numbering follows which callees the build had declared, so
            // the same body is numbered one way built whole and another built alone.
            let vars = def_body.variables();
            let mut order: Vec<u16> = (0..count).filter(|&u| vars.is_argument(u)).collect();
            let mut seen = vec![false; count as usize];
            for &u in &order {
                seen[u as usize] = true;
            }
            // Ranked by real uses first; a release list stands in an order of its own (the
            // claim order), so a variable only a release names comes after.
            def_body.code.frame_vars_by_use(
                &mut seen,
                &mut order,
                &crate::scopes::free_ops(self.data),
            );
            def_body.code.frame_vars_by_use(&mut seen, &mut order, &[]);
            order.retain(|&u| u < count);
            let by_use = order.len();
            def_body.code.frame_vars_in_order(&mut seen, &mut order);
            order.retain(|&u| u < count);
            order.extend((0..count).filter(|&u| !seen[u as usize]));
            // The ones the body never reads, by what C writes of them: their number, which
            // pass 1 gave, decides only between two that print alike.  The type by its name:
            // its debug form holds definition and variable numbers, which follow the build.
            let base = |u: u16| {
                vars.name(u)
                    .trim_end_matches(|c: char| c.is_ascii_digit() || c == '_')
            };
            order[by_use..]
                .sort_by_cached_key(|&u| (base(u).to_string(), vars.tp(u).name(self.data), u));
            let mut ranks = vec![None; count as usize];
            for u in order {
                if !skip.contains(&u) {
                    ranks[u as usize] = Some(next);
                    next += 1;
                }
            }
            ranks
        } else {
            (0..count)
                .map(|u| {
                    if skip.contains(&u) {
                        None
                    } else {
                        next += 1;
                        Some(next - 1)
                    }
                })
                .collect()
        };
        let r = ranks.get(v as usize).copied().unwrap_or(Some(v));
        self.c_ranks.borrow_mut().insert(d, ranks);
        r
    }

    /// `d`'s variables in the order C declares them: by [`Self::c_rank`], the unranked last.
    /// Ranked by the code; `LOFT_NO_RENUMBER_VARS` goes by number (@PLN253 B7).
    pub(crate) fn c_order(&self, d: u32, count: usize) -> Vec<usize> {
        let mut order: Vec<usize> = (0..count).collect();
        if crate::keys::renumber_vars_enabled() {
            order.sort_by_key(|&v| (self.c_rank(d, v as u16).unwrap_or(u16::MAX), v));
        }
        order
    }

    /// The work texts of `d` C never writes: those [`Self::c_rank`] gives no rank.
    pub(crate) fn c_unwritten(&self, d: u32) -> Vec<u16> {
        let _ = self.c_rank(d, 0);
        self.c_ranks
            .borrow()
            .get(&d)
            .map(|r| {
                (0..r.len())
                    .filter(|&u| r[u].is_none())
                    .map(|u| u as u16)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `d`'s invariant inputs (`@FR-R-Inputs`, `hoist::callee_inputs`): the vectors it indexes
    /// that a caller holding their headers may hand it.  `None` when it has none, under
    /// `LOFT_NO_CALLEE_INPUTS=1` / `LOFT_NO_VECTOR_HOIST=1`, or when it is not a loft body.
    pub(crate) fn callee_inputs(
        &self,
        d: u32,
    ) -> Option<std::rc::Rc<crate::opt::hoist::CalleeInputs>> {
        if self.switches.callee_inputs_disabled
            || std::env::var("LOFT_NO_VECTOR_HOIST").is_ok_and(|v| v != "0")
        {
            return None;
        }
        self.facts.borrow_mut().unit_hoist(true, self.stores, |fx| {
            crate::opt::hoist::callee_inputs(d, self.data, self.stores, fx)
        })
    }

    /// Does a call to `d` run no store write?  Then a text argument may view the store it was
    /// read from (`@FR-F-ParamText`, `FnWriter::text_reads`): nothing the call runs can move
    /// or rewrite its bytes.  The verdict the hoist holds a vector's base across a call on.
    /// `@FR-R-ValueRecord`'s pointer clause: the parameter positions of `d` at which a value
    /// record arrives as `const loft_tupN *` instead of by value — a struct of three or more
    /// members the body only READS (`vr_param_read_only`), so the callee reads the caller's
    /// struct where it is and nothing is copied onto the stack at the call.  Every variant of
    /// `d` and every call to it ask this one place, so they agree.  `LOFT_NO_VR_PTR=1` passes
    /// every value record by value again.
    pub(crate) fn vr_ptr_params(&self, d: u32) -> std::rc::Rc<Vec<usize>> {
        if let Some(known) = self.vr_ptr.borrow().get(&d) {
            return known.clone();
        }
        let mut out = Vec::new();
        let off = crate::env_once!(std::env::var("LOFT_NO_VR_PTR").is_ok_and(|v| v != "0"));
        let vr = self.value_records();
        // An `__apv` twin's call site writes its own arguments (`av_twin_call`): such a
        // function keeps every value record by value, in every variant.
        let apv = self.ap2_plan().twins.contains_key(&d);
        if !off
            && !apv
            && let Some(params) = vr.params.get(&d)
        {
            let def_body = self.data.body(d);
            let vars = def_body.variables();
            let args = vars.arguments();
            // In argument order: `vr_ctype` numbers a tuple type the first time it is asked, so a
            // map's order here numbered `loft_tupN` differently from run to run.
            let mut params: Vec<(usize, u16)> = params.iter().map(|(&i, &k)| (i, k)).collect();
            params.sort_unstable();
            for (i, key) in params {
                let Some(CType::Tuple(id)) = self.vr_ctype(key) else {
                    continue;
                };
                let Some(&a) = args.get(i) else {
                    continue;
                };
                if self.tuple_shapes(id).len() >= 3
                    && !matches!(vars.tp(a).base(), Type::RefVar(_))
                    && crate::value_record::vr_param_read_only(self.data, def_body.code(), a)
                {
                    out.push(i);
                }
            }
        }
        // The IR's tuples (`src/value_record.rs`, a tuple the source writes): a parameter of
        // three or more SCALAR members the body only reads goes by pointer the same way — a
        // member the callee owns (a text) is freed by it, which the caller's struct still holds.
        // A function placed from its header (@PLN249) has no body here to ask: its header
        // carries the answer its own unit was written by (`scopes::FACT_TUPLE_READS`).
        if !off {
            let read =
                match crate::scopes::placed_params(self.data, d, crate::scopes::FACT_TUPLE_READS) {
                    Some(placed) => placed.into_iter().map(usize::from).collect(),
                    None if apv => Vec::new(),
                    None => crate::value_record::tuple_read_params(self.data, d),
                };
            for i in read {
                if !out.contains(&i) {
                    out.push(i);
                }
            }
        }
        out.sort_unstable();
        let out = std::rc::Rc::new(out);
        self.vr_ptr.borrow_mut().insert(d, out.clone());
        out
    }

    pub(crate) fn call_keeps_stores(&self, d: u32) -> bool {
        !self
            .facts
            .borrow_mut()
            .unit_stores(|fx| crate::opt::writes::call_writes_store(d, self.data, fx, None))
    }

    /// `@FR-R-Destination`: `d`'s destination twin shape, its moved field at offset 0.
    pub(crate) fn dest_shape(&self, d: u32) -> Option<crate::lower::destination::Shape> {
        crate::lower::destination::shape(
            self.data,
            self.stores,
            d,
            0,
            &mut self.dest_memo.borrow_mut(),
        )
    }

    /// `@FR-R-AppendTwin`'s window clause: the element size of `d`'s append twin's window, or
    /// `None` where that twin keeps finding its buffer through the store.  The twin's signature
    /// and every call of it ask this one answer.
    pub(crate) fn ap_window(&self, d: u32) -> Option<u32> {
        if let Some(w) = self.ap_windows.borrow().get(&d) {
            return *w;
        }
        let w = crate::opt::append_twin::window_size(self.data, self.stores, d);
        self.ap_windows.borrow_mut().insert(d, w);
        w
    }

    /// `@FR-R-Inline`'s twin clause, the helper half: the marked functions (`hot_candidates`)
    /// that run inside a loop calling an `__inv` twin — called in that loop's body
    /// (`loop_callees`) or by the twin — and the ones those reach through calls of hinted
    /// functions.  The loop is what is hot, not the function around it: a caller's code
    /// outside the loop, the bench driver around a `main` that prints in a loop, is not.
    pub(crate) fn hot_helpers(&self) -> std::collections::BTreeSet<u32> {
        let cands = self.hot_candidates.borrow();
        let mut hot = std::collections::BTreeSet::new();
        let mut work: Vec<u32> = self
            .twins
            .borrow()
            .iter()
            .filter(|(k, _)| k.has(crate::twins::Assumption::Inputs))
            .map(|(k, _)| k.of)
            .collect();
        for &c in self.loop_callees.borrow().iter() {
            if cands.contains(&c) {
                hot.insert(c);
                work.push(c);
            }
        }
        // @PLN249 B10 — in a per-file build a function another file can call may be called
        // from that file's loops, which a unit built apart cannot see: it is taken as reached
        // from one, so a function's storage class is a fact of its own file.  So is a copy
        // (`split_file`): every unit that calls it holds one, and which other file's loop calls
        // it is no fact of the unit that holds the copy.
        if self.data.per_file {
            for d in 0..self.data.definitions() {
                let def = self.data.def(d);
                if self.data.callable_elsewhere(d) || def.is_stdlib() || def.is_made_for_calls() {
                    if cands.contains(&d) {
                        hot.insert(d);
                    }
                    work.push(d);
                }
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        while let Some(f) = work.pop() {
            if !seen.insert(f) || (f as usize) >= self.data.definitions.len() {
                continue;
            }
            self.data.body(f).code().walk(&mut |n| {
                if let Value::Call(c, _) = n
                    && cands.contains(c)
                {
                    hot.insert(*c);
                    work.push(*c);
                }
            });
        }
        hot
    }

    /// Does the unit that writes `caller` see `callee`'s body?  Always, but in a split build,
    /// whose units are compiled apart: there only a callee of the caller's own file.  A twin or
    /// a rewrite that reads what the callee's body does is taken only where this holds, so a
    /// unit's text never depends on another file's bodies (@PLN249 B8).  A function each unit
    /// holds a copy of (`split_file`), such as a generic's instance, stands in units that have no
    /// body of its own file's functions: it sees only the bodies copied along with it.
    pub(crate) fn body_seen(&self, site: u32, target: u32) -> bool {
        if !self.split_units.get() {
            return true;
        }
        let copied = |d: u32| split_file(self.data, d) == Some(SPLIT_COPY);
        self.data.def(site).position.file == self.data.def(target).position.file
            && (!copied(site) || copied(target))
    }

    /// `@FR-Fact-Twin` — register writer twin `key` for emission with this unit.
    pub(crate) fn request_twin(&self, key: crate::twins::TwinKey) {
        self.twins.borrow_mut().request_writer(key);
    }
}

/// The TLS client's sources when `link` (a unit's `link:` input) names its archive, for a build
/// that compiles the client for another machine (`--native-android`) and so cannot link the
/// host's archive; `None` for any other input.
///
/// # Errors
/// The sources cannot be written.
pub fn tls_sources_for(link: &str) -> Option<Result<Vec<std::path::PathBuf>, String>> {
    let archive = tls::archive().ok()?;
    (std::path::Path::new(link) == archive).then(tls::sources)
}

/// `name` as a C identifier, injectively: a letter or digit stays, `_` is `__`, and any other
/// character is `_` and its code in hex (two digits, or `u` and six), so two names never meet in
/// one identifier (`vector<P>` is `vector_3cP_3e`, `two::P` is `two_3a_3aP`).
pub(crate) fn c_ident(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' => out.push(ch),
            '_' => out.push_str("__"),
            c if (c as u32) < 0x100 => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("_{:02x}", c as u32));
            }
            c => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("_u{:06x}", c as u32));
            }
        }
    }
    out
}

pub fn c_name(data: &Data, d: u32) -> String {
    let ident = |dups: &std::collections::HashSet<String>| {
        crate::opt::names::disambiguated_fn_ident(dups, data, data.def(d), data.body(d))
    };
    let held = data.fn_dups_memo.with(|m: &mut FnDups| {
        m.as_mut().map(|names| {
            let dups = &names.shared;
            names.made.entry(d).or_insert_with(|| ident(dups)).clone()
        })
    });
    held.unwrap_or_else(|| ident(&crate::opt::names::duplicate_fn_names(data)))
}

/// The function names of one unit's emission, kept on the definitions for its length
/// ([`FnDupsScope`]).  Emission holds those definitions borrowed, so no name can change while
/// it runs; outside a scope [`c_name`] makes its name afresh.  Without it every name written
/// read the whole table (@PLN229) and named its file against the program's directories.  A
/// field of `Data`, not a thread-local (`@PLN226`, THREADING.md § Each thread's own state).
type FnDups = Option<FnNames>;

struct FnNames {
    /// The names two definitions share ([`crate::opt::names::duplicate_fn_names`]).
    shared: std::collections::HashSet<String>,
    /// The identifier of each definition named so far.
    made: crate::fxhash::FxHashMap<u32, String>,
}

/// Holds the duplicate names for `data` while it lives, and puts back what was held before.
struct FnDupsScope<'a>(&'a Data, FnDups);

impl<'a> FnDupsScope<'a> {
    fn enter(data: &'a Data) -> Self {
        let now = FnNames {
            shared: crate::opt::names::duplicate_fn_names(data),
            made: crate::fxhash::FxHashMap::default(),
        };
        Self(
            data,
            data.fn_dups_memo.with(|m: &mut FnDups| m.replace(now)),
        )
    }
}

impl Drop for FnDupsScope<'_> {
    fn drop(&mut self) {
        let before = self.1.take();
        self.0.fn_dups_memo.with(|m: &mut FnDups| *m = before);
    }
}

/// The name a runtime routine answers definition `d` by: its own for a standard-library
/// definition, the empty name (which no routine answers) for any other.  A library may define a
/// function under a standard-library name — only a program's own file is refused one — and its
/// body is its own: routed by name, `shl::ticks()` called `loft_ticks` and answered the clock.
pub(crate) fn runtime_name(data: &Data, d: u32) -> &str {
    let def = data.def(d);
    if def.is_stdlib() { def.name() } else { "" }
}

/// `@PLN226`: an argument list with the store context first.
pub(crate) fn cx_args(args: &[String]) -> String {
    std::iter::once("cx")
        .chain(args.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `@PLN226`: a call of the C function `name` — a loft function takes the store context
/// first; anything else (the C library's `fabs`, an operator) is called as it is.
pub(crate) fn call_c(name: &str, args: &[String]) -> String {
    if name.starts_with("loft_") {
        format!("{name}({})", cx_args(args))
    } else {
        format!("{name}({})", args.join(", "))
    }
}

/// `@PLN226`: a parameter list with the store context first.
pub(crate) fn cx_params(params: &[String]) -> String {
    std::iter::once("loft_cx *cx")
        .chain(params.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The C runtime function that implements native `name` (a stored `n_…` name), if any.  Asked of
/// a definition, the name is its [`runtime_name`].
#[expect(
    clippy::too_many_lines,
    reason = "a routing table, one row per native the C runtime carries"
)]
pub(crate) fn native_c(name: &str) -> Option<&'static str> {
    match name {
        "n_assert" | "n___loop_check" => Some("loft_assert"),
        "n_panic" => Some("loft_panic"),
        "n_exit" => Some("loft_exit"),
        // The test ledger's instrumented operators (`loft_ledger.h`).
        "n___ledger" => Some("loft_ledger"),
        "n___log_on" => Some("loft_log_on"),
        "n___ledger_div" => Some("loft_ledger_div"),
        "t_4text_to_lowercase" | "t_4text_to_uppercase" => Some("loft_unicode"),
        "t_9character_is_lowercase"
        | "t_9character_is_uppercase"
        | "t_9character_is_numeric"
        | "t_9character_is_alphanumeric"
        | "t_9character_is_alphabetic"
        | "t_9character_is_whitespace"
        | "t_9character_is_control" => Some("loft_unicode"),
        "n_ticks" => Some("loft_ticks"),
        "n_host_input" => Some("loft_host_input"),
        "n_host_output" => Some("loft_host_output"),
        "n_arguments" => Some("loft_arguments"),
        "n_vector_sum_int" => Some("loft_vector_sum_int"),
        "n_text_from_bytes" => Some("loft_text_from_bytes"),
        "n_text_from_byte_range" => Some("loft_text_from_byte_range"),
        "t_4text_starts_with" => Some("loft_starts_with"),
        "t_4text_ends_with" => Some("loft_ends_with"),
        "t_4text_find" => Some("loft_find"),
        "t_4text_rfind" => Some("loft_rfind"),
        "t_4text_contains" => Some("loft_contains"),
        "t_4text_trim" => Some("loft_trim"),
        "t_4text_trim_start" => Some("loft_trim_start"),
        "t_4text_trim_end" => Some("loft_trim_end"),
        "t_4text_replace" => Some("loft_replace"),
        "t_4text_byte_at" => Some("loft_byte_at"),
        "n_hash_sorted" => Some("loft_hash_sorted"),
        "n_hash_unsorted" => Some("loft_hash_unsorted"),
        "n_keyed_entry_ints" => Some("loft_keyed_entry_ints"),
        "n_keyed_entry_text" => Some("loft_keyed_entry_text"),
        "n_radix_sorted" => Some("loft_radix_sorted"),
        "n_spatial_range" => Some("loft_spatial_range"),
        "n_trie_prefix" => Some("loft_trie_prefix"),
        "n_file_map" => Some("loft_file_map"),
        "n_store_persist_copy" => Some("loft_image_write"),
        "n_store_load" => Some("loft_image_load"),
        "n_store_load_url" => Some("loft_store_load_url"),
        "n_store_load_url_trusted" => Some("loft_store_load_url_trusted"),
        "n_store_memory" => Some("loft_store_memory"),
        "n_store_verify" => Some("loft_store_verify"),
        "n_store_bind_lazy" => Some("loft_lazy_bind_coll"),
        "n_store_lazy_error" => Some("loft_lazy_error"),
        "n_store_lazy_faults" => Some("loft_lazy_faults"),
        "n_store_lazy_clear" => Some("loft_lazy_clear"),
        "n_store_lazy_fail" => Some("loft_lazy_fail"),
        "n_store_lazy_query" => Some("loft_lazy_query"),
        "n_store_lazy_range" => Some("loft_lazy_range"),
        "n_store_load_key"
        | "n_store_load_key_text"
        | "n_store_load_keys"
        | "n_store_load_keys_text"
        | "n_store_load_prefix"
        | "n_store_load_box"
        | "n_store_load_range" => Some("loft_pg_load_keys"),
        "n_store_upgrade_owed_next" => Some("loft_store_upgrade_owed_next"),
        "n_store_upgrade_owed_record" => Some("loft_store_upgrade_owed_record"),
        "n_store_upgrade_owed_old" => Some("loft_store_upgrade_owed_old"),
        "n_store_upgrade_owed_from" => Some("loft_store_upgrade_owed_from"),
        "n_store_upgrade_owed_finish" => Some("loft_store_upgrade_owed_finish"),
        "n_store_upgrade_routine" => Some("loft_store_upgrade_routine"),
        "t_4hash_len" => Some("loft_hash_len"),
        "n_read_bytes" => Some("loft_read_bytes"),
        "n_write_bytes" => Some("loft_write_bytes"),
        "n_write_text_raw" => Some("loft_write_text_raw"),
        "n_list_dir" => Some("loft_list_dir"),
        "n_mtime" => Some("loft_mtime"),
        "n_is_dir" => Some("loft_is_dir_at"),
        "n_is_file" => Some("loft_is_file_at"),
        "n_is_symlink" => Some("loft_is_symlink_at"),
        "n_c_library_available" => Some("loft_c_library_available"),
        "n_eprint" => Some("loft_eprint"),
        "n_os_temp_dir" => Some("loft_os_temp_dir"),
        "n_source_dir" => Some("loft_source_dir"),
        "n_path_sep" => Some("loft_path_sep"),
        "n_env_variable" => Some("loft_env_variable"),
        "n_now" => Some("loft_now"),
        "n_parallel_queue"
        | "n_parallel_queue_text"
        | "n_parallel_queue_ref"
        | "n_parallel_queue_narrow"
        | "n_parallel_queue_fn"
        | "n_parallel_discard"
        | "n_parallel_fold"
        | "n_parallel_buf_get"
        | "n_parallel_buf_get_float"
        | "n_parallel_buf_get_single"
        | "n_parallel_buf_get_ref"
        | "n_parallel_buf_get_fn"
        | "n_parallel_buf_get_text"
        | "n_parallel_buf_get_narrow"
        | "n_parallel_buf_drop"
        | "n_parallel_buf_drop_text"
        | "n_parallel_buf_drop_narrow"
        | "n_parallel_buf_drop_fn"
        | "n_parallel_buf_drop_ref" => Some("loft_par"),
        _ => host_native_c(name).or_else(|| json_native_c(name)),
    }
}

/// A native a function value may name: its C function takes the visible arguments and answers
/// the result, as `FnWriter::call` calls it.  The natives with an emission of their own (an
/// intercept in `body/`) and the shared names that are no function are not.
pub(crate) fn plain_native(name: &str) -> Option<&'static str> {
    const OWN: &[&str] = &[
        "n_hash_sorted",
        "n_hash_unsorted",
        "n_keyed_entry_ints",
        "n_keyed_entry_text",
        "n_radix_sorted",
        "n_spatial_range",
        "n_trie_prefix",
        "t_4hash_len",
        "n_store_load",
        "n_store_load_url",
        "n_store_load_url_trusted",
        "n_store_persist_copy",
        "n_store_memory",
        "n_store_verify",
        "n_store_bind_lazy",
        "n_store_lazy_query",
        "n_store_lazy_range",
        "n_struct_from_jsonvalue",
        "n_store_parse_ahead",
        "n_store_parse_ahead_json",
        "n_struct_to_json",
        "n_struct_to_json_pretty",
        "n_env_variables",
    ];
    if OWN.contains(&name) || name.starts_with("n_parallel_") || name.starts_with("n_store_load_") {
        return None;
    }
    native_c(name).filter(|c| !matches!(*c, "loft_unicode" | "loft_show" | "loft_pg_load_keys"))
}

/// The C of the host natives the runtime answers itself: directories, the date, the
/// environment, logging without a configuration, store locks, reflection, stack traces.
fn host_native_c(name: &str) -> Option<&'static str> {
    match name {
        "n_os_cache_dir" => Some("loft_os_cache_dir"),
        "n_directory" => Some("loft_directory"),
        "n_user_directory" => Some("loft_user_directory"),
        "n_program_directory" => Some("loft_program_directory"),
        "n_store_reclaim" => Some("loft_store_reclaim"),
        "n_yield_frame" => Some("loft_yield_frame"),
        "n_reflect_type" => Some("loft_reflect_type"),
        "n_stack_trace" => Some("loft_stack_trace"),
        "n_type_named" => Some("loft_type_named"),
        "n_reflect_field" => Some("loft_reflect_field"),
        "n_reflect_field_path" => Some("loft_reflect_field_path"),
        "n_get_store_lock" => Some("loft_get_store_lock"),
        "n_log_info" => Some("loft_log_info"),
        "n_log_warn" => Some("loft_log_warn"),
        "n_log_error" => Some("loft_log_error"),
        "n_log_fatal" => Some("loft_log_fatal"),
        "n_ymd_days_ago" => Some("loft_ymd_days_ago"),
        "n_env_variables" => Some("loft_env_variables"),
        _ => None,
    }
}

/// The last column of the copy table's row of `tp`: the functions a text can name there, written to
/// `out` ([`function_rows`]).  Empty for any other type.
fn function_column(out: &mut String, tp: u16, t: &crate::database::Type) -> String {
    if !t.is_function() {
        return String::new();
    }
    let _ = writeln!(out, "{}", function_rows(tp, &t.functions));
    format!(", loft_fns{tp}")
}

/// The functions a text can name in a slot of type `tp` (`@FR-D-Function`), as its row of the
/// type table points at them.
fn function_rows(tp: u16, functions: &[crate::database::NamedFunction]) -> String {
    let mut rows: Vec<String> = functions
        .iter()
        .map(|f| format!("{{ {}, {} }}", f.nr, body::c_string(&f.name)))
        .collect();
    rows.push("{ 0, 0 }".to_string());
    format!(
        "static const loft_fnname loft_fns{tp}[] = {{ {} }};",
        rows.join(", ")
    )
}

/// Is `d` a native that reads a value from a text, a `JsonValue` or a store file, where a
/// function is given by its name (`@FR-D-Function`)?
fn reads_data(data: &Data, d: u32) -> bool {
    let name = runtime_name(data, d);
    matches!(
        name,
        "OpCastVectorFromText"
            | "n_struct_from_jsonvalue"
            | "n_store_parse_ahead"
            | "n_store_parse_ahead_json"
    ) || data.def(d).native() == "n_swap_world"
        || name.starts_with("n_store_load")
        || is_lazy_native(name)
}

/// Does the unit reach a runtime routine ([`runtime_name`]) whose name `pred` accepts?
fn reachable_has(data: &Data, roots: &[u32], pred: impl Fn(&str) -> bool) -> bool {
    crate::opt::names::reachable_functions(data, roots)
        .iter()
        .any(|&d| pred(runtime_name(data, d)))
}

/// The C of the JSON natives (`loft_json.h`): the reader, the readers of a JsonValue tree and
/// its builders.
fn json_native_c(name: &str) -> Option<&'static str> {
    match name {
        "n_json_parse" => Some("loft_json_parse_value"),
        "n_json_errors" => Some("loft_json_errors"),
        "n_parse_errors_of" => Some("loft_parse_errors_of"),
        // Written by the type's render function (`struct_json_native`).
        "n_struct_to_json" | "n_struct_to_json_pretty" => Some("loft_show"),
        "n_struct_from_jsonvalue" => Some("loft_struct_from_jsonvalue"),
        "n_store_parse_ahead" => Some("loft_store_parse_ahead"),
        "n_store_parse_ahead_json" => Some("loft_store_parse_ahead_json"),
        "n_json_null" => Some("loft_json_null"),
        "n_json_bool" => Some("loft_json_bool"),
        "n_json_number" => Some("loft_json_number"),
        "n_json_string" => Some("loft_json_string"),
        "n_json_array" => Some("loft_json_array"),
        "n_json_object" => Some("loft_json_object"),
        "t_9JsonValue_fields" => Some("loft_jv_fields"),
        "t_9JsonValue_field" => Some("loft_jv_field"),
        "t_9JsonValue_has_field" => Some("loft_jv_has_field"),
        "t_9JsonValue_item" => Some("loft_jv_item"),
        "t_9JsonValue_len" => Some("loft_jv_len"),
        "t_9JsonValue_as_text" => Some("loft_jv_as_text"),
        "t_9JsonValue_as_number" => Some("loft_jv_as_number"),
        "t_9JsonValue_as_long" => Some("loft_jv_as_long"),
        "t_9JsonValue_as_bool" => Some("loft_jv_as_bool"),
        "t_9JsonValue_kind" => Some("loft_jv_kind"),
        "t_9JsonValue_keys" => Some("loft_jv_keys"),
        "t_9JsonValue_to_json" => Some("loft_jv_to_json"),
        "t_9JsonValue_to_json_pretty" => Some("loft_jv_to_json_pretty"),
        _ => None,
    }
}

/// Is `d` an operator, which a call site writes rather than a function it calls?
pub(crate) fn is_operator(data: &Data, d: u32) -> bool {
    data.def(d).name().starts_with("Op")
}

/// Write the place twins asked for since `written` — a twin's body can ask for more, which this
/// writes too — as a prototype into `protos` and a definition into `bodies`.
fn write_twins(
    cx: &Cx<'_>,
    written: &mut usize,
    protos: &mut String,
    bodies: &mut String,
) -> Result<(), Refusal> {
    while *written < cx.twins.borrow().len() {
        let key = cx
            .twins
            .borrow()
            .get(*written)
            .expect("in-bounds twin")
            .0
            .clone();
        *written += 1;
        let d = key.of;
        let places = key.assume.place_mask();
        let apart = places != 0
            && places == cx.place_form(d)
            && key == crate::twins::TwinKey::from_places(d, places);
        let file = cx.data.def(d).position.file.as_str();
        if apart && cx.data.bodied_elsewhere.contains(&d) {
            let sig = placed_prototype(cx, d, places).map_err(|why| Refusal {
                function: cx.data.def(d).original_name().clone(),
                why,
            })?;
            let proto = proto_of(&sig);
            let _ = writeln!(protos, "{proto};");
            let _ = write!(
                bodies,
                "\n{SPLIT_FN}{file}*/\n{SPLIT_PLACED}{proto};\n{SPLIT_FN_END}\n"
            );
            continue;
        }
        let (sig, body) = function(cx, &key).map_err(|why| Refusal {
            function: cx.data.def(d).original_name().clone(),
            why,
        })?;
        let _ = writeln!(protos, "{};", proto_of(&sig));
        // @PLN249 B10c — a twin is a copy in a per-file build: its callers' units each hold one.
        // The form other files call is its file's, as the function itself is.
        if cx.split_units.get() && cx.data.per_file {
            let file = if apart { file } else { SPLIT_COPY };
            let _ = write!(
                bodies,
                "\n{SPLIT_FN}{file}*/\n{sig} {{\n{body}}}\n{SPLIT_FN_END}\n"
            );
        } else {
            let _ = write!(bodies, "\n{sig} {{\n{body}}}\n");
        }
    }
    Ok(())
}

/// @PLN203 C3 — the stdlib's natives the C runtime has no arm for: a function with no loft
/// body, no `#c` signature and no library `#native`, which [`native_c`] does not map.  A
/// program that reaches one is refused by its name (`function`); this is the same question
/// asked of the whole stdlib at once, so a new native cannot arrive without a C arm unseen.
#[must_use]
pub fn unported_natives(data: &Data) -> Vec<String> {
    // An interface's method declarations and a bound's stubs are resolved to the type's own
    // method before any code is written, so no unit calls one.
    let mut out: Vec<String> = (0..data.definitions())
        .filter(|&d| {
            let def = data.def(d);
            let def_body = data.body(d);
            matches!(def.def_type(), DefType::Function)
                && !is_operator(data, d)
                && !data.is_interface_or_bound_stub(d)
                && def_body.code() == &Value::Null
                && def.c_sig.is_empty()
                && def.native().is_empty()
                && native_c(runtime_name(data, d)).is_none()
        })
        .map(|d| data.def(d).name().to_string())
        .collect();
    out.sort();
    out
}

/// C99 for `roots` and every loft function they reach: the runtime, a prototype per function
/// and each body.  A function or construct the backend does not carry refuses the whole unit.
///
/// # Errors
/// The first [`Refusal`], the roots' own first.
pub fn emit_unit(data: &Data, stores: &Stores, roots: &[u32]) -> Result<String, Refusal> {
    emit_unit_for(data, stores, roots, false)
}

/// What one unit is written for — the options of ONE emission, handed down to its [`Cx`] rather
/// than kept beside it (@PLN226): a browser page's module, a wasm32 module, a debug build's
/// `#line`s, a shipped artefact that keeps its functions whole (an ESP app), a hosted unit's
/// source root, a fragment another unit includes.
#[derive(Default, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent options of one emission"
)]
pub(crate) struct UnitShape {
    pub(crate) browser: bool,
    pub(crate) wasm: bool,
    pub(crate) source_lines: bool,
    pub(crate) whole: bool,
    /// Code another C unit includes (the loft runner's compiled bodies, `bodies.rs`): one unit
    /// whatever `LOFT_C_UNITS` says, configured by the unit that includes it.
    pub(crate) fragment: bool,
    pub(crate) source_root: Option<String>,
}

/// [`emit_unit`] written for `shape`.
pub(crate) fn emit_unit_shaped(
    data: &Data,
    stores: &Stores,
    roots: &[u32],
    shape: &UnitShape,
) -> Result<String, Refusal> {
    emit_unit_with(data, stores, roots, shape, None)
}

/// [`emit_unit`] for a browser page's module when `browser` (`Cx::browser`).
///
/// # Errors
/// The first function the C backend does not carry yet.
pub fn emit_unit_for(
    data: &Data,
    stores: &Stores,
    roots: &[u32],
    browser: bool,
) -> Result<String, Refusal> {
    let shape = UnitShape {
        browser,
        ..UnitShape::default()
    };
    emit_unit_with(data, stores, roots, &shape, None)
}

/// `@PLN206 P4` — a hosted unit (`hosted.rs`) for the library functions `roots`, whose bridge
/// symbols are named over the library's whole `export` set, written for the type layout
/// `layout_fp`.
///
/// # Errors
/// The first function the C backend does not carry.
pub fn emit_hosted_unit(
    data: &Data,
    stores: &Stores,
    roots: &[u32],
    export: &std::collections::HashSet<u32>,
    layout_fp: u64,
    source_root: &str,
) -> Result<String, Refusal> {
    let shape = UnitShape {
        source_root: Some(source_root.to_string()),
        ..UnitShape::default()
    };
    emit_unit_with(data, stores, roots, &shape, Some((export, layout_fp)))
}

#[expect(
    clippy::too_many_lines,
    reason = "the unit's assembly in one place: runtime, prototypes, bodies, the log binding"
)]
fn emit_unit_with(
    data: &Data,
    stores: &Stores,
    roots: &[u32],
    shape: &UnitShape,
    hosted: Option<(&std::collections::HashSet<u32>, u64)>,
) -> Result<String, Refusal> {
    // `#c_twin`: the C backend calls a twin's C routine and never compiles its loft body, so it
    // works from the definitions with those bodies taken out.
    crate::timeout::checkpoint_phase("codegen-c/reach");
    let bound = data.with_c_twins_bound();
    let (data, twins) = match &bound {
        Some((d, t)) => (d, t.clone()),
        None => (data, Vec::new()),
    };
    // The analysis memos of the definitions this writer works from (`Data::nn_memo`).
    crate::opt::non_sentinel::begin_c_generation(data);
    let _fn_dups = FnDupsScope::enter(data);
    // The callee facts the writer asks per function and per assignment (each callee's return
    // class and its round's definitions walk, each callee's parameter writes), once for the
    // unit, as the bytecode generator does (loft#2620): writing a body changes no body, and
    // `data` is borrowed shared for the whole emission.  Opened per function, a call chain
    // re-derived every callee below each function: a 4 000-deep chain took 35 s (@PLN229 A3).
    let _param_writes = crate::parser::param_writes_summary(data);
    let _own_memo = crate::use_analysis::ownership_memo_scope(data);
    // A closure's drop cascade (`OpDropFnRef`) is called through the value, never by name: each
    // lambda the program reaches brings its record's cascade along.
    let mut all: Vec<u32> = roots.to_vec();
    // Every lazy driver is a root (@PLN133 S9): a miss calls it through the table the unit
    // writes, and a driver left out would be a pointer to a body never written.
    let drivers = data.lazy_fetch_drivers();
    if let Ok(found) = &drivers {
        for &(_, d) in found {
            if !all.contains(&d) {
                all.push(d);
            }
        }
    }
    let from_roots = crate::opt::names::reachable_functions(data, roots);
    // A text or a store file names a function the program itself may not (`@FR-D-Function`).
    let reads = from_roots.iter().any(|&d| reads_data(data, d));
    let readable = if hosted.is_none() && reads {
        stores.functions_read()
    } else {
        Vec::new()
    };
    for &d in &readable {
        if !all.contains(&d) {
            all.push(d);
        }
    }
    for d in from_roots {
        let cascade = data.drop_cascade_nr(data.def(d).closure_record());
        if cascade != u32::MAX && !all.contains(&cascade) {
            all.push(cascade);
        }
    }
    let mut fns: Vec<u32> = crate::opt::names::reachable_functions(data, &all)
        .into_iter()
        .filter(|&d| {
            matches!(data.def(d).def_type(), DefType::Function)
                && !is_operator(data, d)
                && native_c(runtime_name(data, d)).is_none()
        })
        .collect();
    // The roots first, so a refusal names the function asked for before one it reaches; then
    // by where each stands in its file.  A definition made while a body is read (a lambda, an
    // instance) is numbered in the order the bodies were read, which a read ahead from another
    // file changes: by its place in the source, a file's functions are in the same order in
    // every build the file is in (@PLN249's gate).  The name, then the number, part the
    // definitions made at one place.  A file by its name from its root, the name the C gives
    // it, never where it lies: the same program writes the same C wherever loft and the
    // program are (REPRODUCIBLE_OUTPUT.md).
    // A process of a per-file build names it from the program's roots it was handed, so a file
    // built alone orders its functions as the whole program does.
    let names = shape
        .source_root
        .is_none()
        .then(crate::source_name::program_roots)
        .flatten()
        .unwrap_or_else(|| data.source_roots(shape.source_root.clone()));
    fns.sort_by_cached_key(|d| {
        let def = data.def(*d);
        let at = def.position();
        (
            !roots.contains(d),
            crate::source_name::name(&at.file, &names),
            at.line,
            at.pos,
            def.name().to_string(),
            *d,
        )
    });
    trace_reach(data, roots, &all, &fns);
    let browser = shape.browser;
    let mut cx = Cx::new(data, stores, browser);
    cx.wasm |= shape.wasm;
    cx.source_lines = shape.source_lines;
    cx.whole |= shape.whole;
    if shape.source_root.is_some() {
        cx.source_roots = data.source_roots(shape.source_root.clone());
    }
    cx.c_twins = twins;
    cx.open = hosted.is_some();
    cx.frames
        .set(reachable_has(data, &all, |n| n == "n_stack_trace"));
    cx.lazy.set(reachable_has(data, &all, is_lazy_native));
    // `@FR-R-DecodeView`: both clauses' plans before the first body, so every body reads the
    // same decisions (and their traces print once, in order), and the structure clause's
    // positional twins.  A twin this writer cannot write takes the clause away from the unit,
    // and everything it wrote with it.
    let mut protos = String::new();
    let mut bodies = String::new();
    if !cx.ps_plan().roots.is_empty() {
        let marks = (cx.gen_decls.borrow().len(), cx.gen_bodies.borrow().len());
        match body::decode_structure::ps_functions(&cx) {
            Ok((p, b)) => {
                protos.push_str(&p);
                bodies.push_str(&b);
            }
            Err(why) => {
                body::decode_structure::declined(&cx, u32::MAX, &why);
                cx.gen_decls.borrow_mut().truncate(marks.0);
                cx.gen_bodies.borrow_mut().truncate(marks.1);
                cx.ps.take();
                let _ = cx.ps.set(std::rc::Rc::default());
            }
        }
    }
    let split =
        split_units_asked(hosted.is_some() || shape.browser || shape.wasm || shape.fragment);
    cx.split_units.set(split);
    if split {
        link::seed_link(&cx);
    }
    // Each is called through the value its slot holds: an arm of its signature's dispatcher.
    for &d in &readable {
        cx.fn_value(d);
    }
    // @PLN249: a file placed from its header calls its package's prebuilt library from its own
    // unit, out of this one's reach; the program still opens it and builds the runtime that
    // resolves its symbols (`LOFT_FFI`), as a whole build of the file's calls does.
    for d in 0..data.definitions() {
        let def = data.def(d);
        if data.placed_sources.contains(&def.source)
            && !def.native().is_empty()
            && let Some(lib) = prebuilt_library(data, def.native())
        {
            cx.ffi_libs.borrow_mut().insert(lib);
        }
    }
    for &d in &fns {
        crate::data::checkpoint_def("codegen-c", data, d);
        // @PLN249: a function placed from its file's header has its body in that file's unit;
        // this unit declares it, and the cut reads the mark as that unit's definition.
        if data.bodied_elsewhere.contains(&d) && !(split && from_declaration(data, d)) {
            // A placed function whose reach the C refuses is not in its file's unit: the build
            // that reaches it is refused as the one-unit build is (`emit_per_file`).
            if let Some(Some(answer)) =
                crate::scopes::placed_fact(data, d, crate::scopes::FACT_C_REFUSES)
                && let Some((function, why)) = answer.split_once(": ")
            {
                return Err(Refusal {
                    function: function.to_string(),
                    why: why.to_string(),
                });
            }
            let sig = placed_prototype(&cx, d, 0).map_err(|why| Refusal {
                function: data.def(d).original_name().clone(),
                why,
            })?;
            let _ = writeln!(protos, "{};", proto_of(&sig));
            if split {
                let _ = write!(
                    bodies,
                    "\n{SPLIT_FN}{}*/\n{SPLIT_PLACED}{};\n{SPLIT_FN_END}\n",
                    data.def(d).position.file.as_str(),
                    proto_of(&sig)
                );
            }
            continue;
        }
        let helpers_from = cx.gen_bodies.borrow().len();
        let (sig, body) =
            function(&cx, &crate::twins::TwinKey::plain(d)).map_err(|why| Refusal {
                function: data.def(d).original_name().clone(),
                why,
            })?;
        let _ = writeln!(protos, "{};", proto_of(&sig));
        if split && let Some(file) = split_file(data, d) {
            mark_helpers(&mut cx.gen_bodies.borrow_mut(), helpers_from, file);
            // @PLN229 B1: each function's body goes to the unit of the file it is declared in.
            let _ = write!(
                bodies,
                "\n{SPLIT_FN}{file}*/\n{sig} {{\n{body}}}\n{SPLIT_FN_END}\n"
            );
        } else {
            let _ = write!(bodies, "\n{sig} {{\n{body}}}\n");
        }
    }
    // The rest is the unit's, no one file's.
    crate::timeout::checkpoint_phase("codegen-c/twins");
    // The form other files hand a store place to, which no call in this unit may ask for.
    for &d in &fns {
        let places = cx.place_form(d);
        if places != 0 && !data.bodied_elsewhere.contains(&d) && data.body(d).code() != &Value::Null
        {
            cx.request_twin(crate::twins::TwinKey::from_places(d, places));
        }
    }
    // The place twins the functions call, and the ones those call in turn.
    let mut written = 0;
    write_twins(&cx, &mut written, &mut protos, &mut bodies)?;
    // The dispatchers call place twins too: those are written, and the dispatchers again,
    // until nothing new is asked.
    let dispatch = loop {
        let dispatch = cx.dispatch_code(&fns).map_err(|why| Refusal {
            function: data.def(roots[0]).original_name().clone(),
            why,
        })?;
        if written == cx.twins.borrow().len() {
            break dispatch;
        }
        write_twins(&cx, &mut written, &mut protos, &mut bodies)?;
    };
    crate::timeout::checkpoint_phase("codegen-c/assemble");
    // `@FR-R-Inline`'s twin clause, the helper half.
    let (protos, bodies) = resolve_hot_helpers(&cx, &protos, &bodies);
    // `file_map` is the one producer of a foreign store (@PLN174): a unit that does not reach
    // it compiles `loft_at` without the foreign record's test.
    let mut out = String::new();
    if hosted.is_some() {
        out.push_str(&hosted::defines());
    }
    let reached = crate::opt::names::reachable_functions(data, &all);
    let (defines, parses, reflects) = unit_defines(data, stores, &cx, &reached);
    out.push_str(&defines);
    // The runtime is a library every unit carries whole: a helper this program does not call
    // is no defect of it, and neither is a helper that takes the store context first without
    // reading it (every runtime function does, `@PLN226`), so gcc and clang are told not to
    // report those there — and only there, the program's own functions after it are reported.
    // `LOFT_C_LINT=all` lifts it.  A piece of the runtime's state (`LOFT_STATE`, @PLN229 B1a)
    // whose only reader is a function the unit does not call is unused the same way, and so is
    // a constant table only such a function reads (a unit of a program built per file carries
    // the process helpers whether or not it starts a child).
    out.push_str(
        "#if defined(__GNUC__) && !defined(LOFT_LINT_RUNTIME_UNUSED)\n#pragma GCC diagnostic push\n#pragma GCC diagnostic ignored \"-Wunused-function\"\n#pragma GCC diagnostic ignored \"-Wunused-parameter\"\n#pragma GCC diagnostic ignored \"-Wunused-variable\"\n#pragma GCC diagnostic ignored \"-Wunused-const-variable\"\n#endif\n",
    );
    if let Some(define) = split::above_define() {
        out.push_str(&define);
    }
    out.push_str(RUNTIME);
    out.push_str(RUNTIME_END);
    out.push_str(&c_libraries(data, &cx.ffi_libs.borrow(), cx.open));
    out.push_str(&cx.tr_typedefs()); // runtime types alone; a tuple may point at one
    out.push_str(&cx.typedefs());
    if !split {
        out.push_str(&cx.sidecar_chooser());
    }
    out.push_str(&cx.tr_protos());
    if parses {
        if split && !cx.parse_types.borrow().is_empty() {
            // Its rows and their numbers are the link's (`SPLIT_SHARED`, below).
            out.push_str("extern const loft_ptype loft_ptypes[];\nstatic const loft_tdesc *loft_parse_types(loft_cx *cx) { (void) cx; return loft_types; }\n");
        } else {
            out.push_str(&cx.parse_table());
        }
        out.push_str(&cx.main_vector_test());
    }
    if !cx.upgrades.borrow().is_empty() || (split && !cx.parse_types.borrow().is_empty()) {
        out.push_str(
            "static const loft_ptype *loft_up_ptypes(loft_cx *cx) { (void) cx; return loft_ptypes; }\n",
        );
    } else if split {
        // The converter is in every split unit; it reaches the table only through an image
        // sidecar's upgrade, which a program without one never writes.
        out.push_str(
            "static const loft_ptype *loft_up_ptypes(loft_cx *cx) { (void) cx; return 0; }\n",
        );
    }
    if reflects {
        out.push_str(&cx.reflect_table());
        out.push_str(REFLECT_ENTRY);
        if !split {
            out.push_str(REFLECT_NAMED);
        }
    }
    out.push_str(&cx.gen_decls.borrow());
    out.push_str(&protos);
    if split {
        // The declarations in name order: a unit takes those it names in the head's order, and
        // a number's order changes with the program's other files.
        let ids = cx.fn_ids.borrow();
        let mut decls: Vec<String> = ids
            .iter()
            .map(|&d| format!("extern const int64_t loft_fnid_{};\n", c_name(data, d)))
            .collect();
        let tps = cx.tp_ids.borrow();
        // A per-file build's unit says how to make each type it names that a body alone
        // made: the program placing the file never parses those bodies (`link::adopt_seed_types`).
        let names = data
            .per_file
            .then(|| crate::headers::type_names(data, cx.stores));
        decls.extend(tps.iter().map(|&tp| {
            let how = names
                .as_ref()
                .map(|n| link::recipe_comment(&cx, n, tp))
                .unwrap_or_default();
            format!(
                "{how}extern const uint32_t loft_tp_{};\n",
                cx.type_ident(tp)
            )
        }));
        let ptps = cx.parse_ids.borrow();
        decls.extend(ptps.iter().map(|&tp| {
            let how = names
                .as_ref()
                .map(|n| link::recipe_comment(&cx, n, tp))
                .unwrap_or_default();
            format!(
                "{how}extern const uint32_t loft_ptp_{};\n",
                cx.type_ident(tp)
            )
        }));
        // By the declaration, whatever comment leads it.
        decls.sort_by(|a, b| a.lines().last().cmp(&b.lines().last()));
        out.push_str(&decls.concat());
        out.push_str(SPLIT_SHARED);
        for &d in ids.iter() {
            let _ = writeln!(
                out,
                "const int64_t loft_fnid_{} = INT64_C({d});",
                c_name(data, d)
            );
        }
        for &tp in tps.iter() {
            let _ = writeln!(out, "const uint32_t loft_tp_{} = {tp};", cx.type_ident(tp));
        }
        for &tp in ptps.iter() {
            let _ = writeln!(out, "const uint32_t loft_ptp_{} = {tp};", cx.type_ident(tp));
        }
        if !cx.parse_types.borrow().is_empty() {
            out.push_str(&cx.parse_table());
        }
        if reflects {
            out.push_str(REFLECT_NAMED);
        }
        out.push_str(&cx.sidecar_chooser());
    }
    out.push_str(&dispatch);
    // The closure release only where something calls it: a unit with no function value
    // holding a closure writes none.  A call is looked for by its name alone: a part of
    // `(R-CSplit)` spells the context `loft_fr->cx`, and a check on `(cx, ` missed every call
    // there, which left the release undeclared.
    let calls_drop = [
        &bodies,
        &*cx.gen_bodies.borrow(),
        &dispatch,
        &cx.tr_bodies(),
    ]
    .iter()
    .any(|t| t.contains("loft_drop_closure"))
        // The link unit defines it for a placed file's unit that calls it.
        || link::seed_drops()
        // A test that answers a closure has it released by its wrapper (`emit_tests_shaped`).
        || roots
            .iter()
            .any(|&d| matches!(data.def(d).returned().base(), Type::Function(..)));
    if calls_drop {
        out.push_str(&cx.drop_code(&fns));
    }
    // @PLN249: a per-file build stores each file's unit for builds that do not write its
    // bodies again, so the parts those bodies wrote are copies in every unit that names them.
    let parts = |text: &str| {
        if split && data.per_file {
            units::parts_as_copies(text)
        } else {
            text.to_string()
        }
    };
    out.push_str(&parts(&cx.gen_bodies.borrow()));
    out.push_str(&bodies);
    out.push_str(&parts(&cx.tr_bodies()));
    // The unit's tables, for the runtime (`loft_tn`, `loft_cl`, the lazy drivers): a generated
    // `main` binds them before it starts.  Written last, so it can name every function.
    let mut bind = String::from(
        "\nstatic void loft_bind_tables(void) {\n    loft_tn = loft_tnames;\n    loft_ntn = loft_ntnames;\n    \
         loft_cl = loft_clibs;\n    loft_ncl = loft_nclibs;\n    loft_cls = loft_clibsyms;\n    \
         loft_col = loft_coptlibs;\n    loft_ncol = loft_ncoptlibs;\n    \
         loft_cbl = loft_cboundlibs;\n    loft_ncbl = loft_ncboundlibs;\n    \
         loft_fault_logger = loft_log_production_fault;\n    \
         loft_locked_logger = loft_log_locked_write;\n    \
         loft_warn_logger = loft_log_warn;\n",
    );
    // The type table, for what a store's free walks (`@FR-H-Handle`): a unit that describes no
    // type declares none, and the runtime's pointer stays null.
    if out.contains("static const uint32_t loft_ntypes =") {
        bind.push_str("    loft_T = loft_types;\n    loft_T_n = loft_ntypes;\n");
    }
    if cx.lazy.get() {
        out.push_str(&lazy_driver_table(&cx, drivers)?);
        bind.push_str(
            "    loft_lazy_drivers = loft_lazy_driver_table;\n    \
             loft_nlazy_drivers = loft_nlazy_driver_table;\n    \
             loft_lazy_driver_refusal = loft_lazy_driver_refusal_text;\n",
        );
    }
    bind.push_str("}\n");
    out.push_str(&bind);
    // What the written functions left unnamed — a label, a local, a parameter, a key table — is
    // not written (`tidy.rs`).  The runtime before it is the library's, written as it stands.
    crate::timeout::checkpoint_phase("codegen-c/tidy");
    if let Some(at) = out.find(RUNTIME_END).map(|a| a + RUNTIME_END.len()) {
        let written = tidy::tidy_unit(&out[at..]);
        out.truncate(at);
        out.push_str(&written);
    }
    // @PLN217 — where this unit holds or computes 64 bits (`LOFT_WIDE_LEDGER`).
    if let Some(at) = out.find(RUNTIME_END) {
        wide_ledger::write(data, &fns, &out[at..]);
    }
    trace_tables(&cx);
    if let Some((export, layout_fp)) = hosted {
        let written = hosted::exports(&cx, export, roots, layout_fp).map_err(|why| Refusal {
            function: data.def(roots[0]).original_name().clone(),
            why,
        })?;
        out.push_str(&written);
    }
    crate::timeout::checkpoint_phase("codegen-c/tuple-names");
    Ok(cx.name_tuples(out))
}

/// @PLN229 B1 — the opt-in split build (`LOFT_C_UNITS=1`): one C unit per source file, compiled
/// apart and linked.  For a development pass of a large program: no inlining between files and no
/// whole-program optimisation, so it is never the shipped tier (`--ship` keeps one unit unless
/// [`shipped_parts`] asks), nor a hosted unit, a page, a wasm module or a fragment another unit
/// includes.
fn split_units_asked(other_kind: bool) -> bool {
    !other_kind
        && (!crate::ship_tier::shipped_units() || shipped_parts().is_some())
        && (crate::per_file::active()
            || crate::env_once!(std::env::var("LOFT_C_UNITS").is_ok_and(|v| v != "0")))
}

/// `LOFT_C_UNITS=<n>` with `n` of 2 or more, for a `--ship` build whose C compile outgrows the
/// machine as one unit: its files are divided over `n` units ([`units::in_parts`]), each compiled
/// as `--ship` compiles, with no inlining between them.  `1` leaves a shipped program whole.
fn shipped_parts() -> Option<usize> {
    let asked = crate::env_once!(std::env::var("LOFT_C_UNITS").is_ok_and(|v| v != "0"));
    (asked && crate::ship_tier::shipped_units())
        .then(|| std::env::var("LOFT_C_UNITS").ok()?.parse().ok())
        .flatten()
        .filter(|&n| n > 1)
}

/// Where the split build's shared part starts (`units::into_units`).
pub(crate) const SPLIT_SHARED: &str = "\n/*@LOFT_SPLIT_SHARED*/\n";
/// The head and the end of one function's body in a unit to be split: the head names its file.
pub(crate) const SPLIT_FN: &str = "/*@LOFT_SPLIT_FN ";
/// Opens a function's prototype in its file's section where the build placed the file from its
/// header (@PLN249): the function is that file's unit's, which this build does not write.
pub const SPLIT_PLACED: &str = "/*@LOFT_PLACED*/";
pub(crate) const SPLIT_FN_END: &str = "/*@LOFT_SPLIT_FN_END*/";
/// The file a function's body is marked with when no one file owns it (@PLN249 B10c): the cut
/// gives every unit that calls it a copy of its own (`units::into_units`).
pub(crate) const SPLIT_COPY: &str = "@copy";

/// The file whose unit a split build writes `d`'s body in.  In a per-file build a function no
/// one file owns — a standard-library function, a generic's instance, a function's store
/// instance (`@st`), the cascade of a type spelled from other types
/// (`Data::is_cascade_of_spelled_type`) — is copied into each unit that calls it ([`SPLIT_COPY`]): a unit is built apart from the program's other files, so the
/// function cannot be one other unit's.
///
/// A function the program makes from every file — the upgrade drain, which calls each file's
/// fills, and the register of its upgrade routines — is a fact of the whole program: its body
/// goes to the link unit (`None`, B9), and each unit that calls it declares it.  So does the
/// release of a record that closures of several files share (`@FR-L-CapOwn`).
/// @PLN249 — the helpers written while one function's body was (`bodies` past `from`): its
/// `parallel` arms and closures, its `par` workers, its cold exits, its lazy fetchers, each
/// named for its site and called from that body only.  Each run without a file mark goes to
/// `file`, the function's unit; a run already marked (the function's frame wrapper, a twin)
/// stays as it is.  Left unmarked, the cut put them in the shared unit, which a per-file
/// build's link step writes again without the bodies a cached unit's helpers came from.
fn mark_helpers(bodies: &mut String, from: usize, file: &str) {
    let tail = bodies.split_off(from);
    let mut rest = tail.as_str();
    let own = |text: &str, out: &mut String| {
        if !text.trim().is_empty() {
            let _ = write!(out, "\n{SPLIT_FN}{file}*/\n{text}{SPLIT_FN_END}\n");
        }
    };
    while let Some(open) = rest.find(SPLIT_FN) {
        own(&rest[..open], bodies);
        let Some(close) = rest[open..].find(SPLIT_FN_END) else {
            bodies.push_str(&rest[open..]);
            return;
        };
        let end = open + close + SPLIT_FN_END.len();
        bodies.push_str(&rest[open..end]);
        rest = &rest[end..];
    }
    own(rest, bodies);
}

/// `text`, a body written for function `d` — its own or a twin of it (the work twin's `__wr`,
/// the transient twin's `__tr…`) — marked for `d`'s unit in a split build, as `framed` marks
/// the function's own body.  A split build takes a twin only for a callee of the caller's own
/// file (`Cx::body_seen`), so the twin is that file's: in the shared unit, which the link step
/// writes again without the bodies a cached unit's twins need, an incremental build lost it.
pub(crate) fn in_its_unit(cx: &Cx, d: u32, text: &str) -> String {
    match split_file(cx.data, d) {
        Some(file) if cx.split_units.get() => {
            format!("\n{SPLIT_FN}{file}*/\n{text}{SPLIT_FN_END}\n")
        }
        _ => text.to_string(),
    }
}

/// Is `d` written from its declaration alone — a `#c` binding, or a `#native` with no loft
/// body (an in-binary forwarder, a prebuilt library's, a component's stub)?  Each is one call,
/// written `static inline` into its caller (`@FR-R-Inline`): in a per-file build each unit that
/// reaches it holds its own copy, a placed file's too, as no file's unit exports it.
fn from_declaration(data: &Data, d: u32) -> bool {
    let def = data.def(d);
    let def_body = data.body(d);
    def.is_c_binding(def_body) || is_bodyless_native(data, d)
}

/// Is `d` a `#native` function: one with no loft body, that a symbol implements?
///
/// The interpreter marks a loft function with a symbol too, where a compiled unit of its library
/// (`loft_shared_`) or the library's worker (`loft_placed_`) answers it.  That one has a body,
/// which a build file by file does not hold when it took the function from its file's header: it
/// is called as any placed function is.
fn is_bodyless_native(data: &Data, d: u32) -> bool {
    let native = data.def(d).native();
    data.body(d).code() == &Value::Null
        && !native.is_empty()
        && !native.starts_with("loft_shared_")
        && !native.starts_with("loft_placed_")
}

fn split_file(data: &Data, d: u32) -> Option<&str> {
    let def = data.def(d);
    if data.per_file
        && (matches!(def.name(), "n___upgrade_drain" | "n___upgrade_register")
            || data.is_cascade_of_program_record(d))
    {
        None
    } else if data.per_file
        && (def.is_stdlib()
            || def.is_made_for_calls()
            || data.is_cascade_of_spelled_type(d)
            || from_declaration(data, d))
    {
        Some(SPLIT_COPY)
    } else {
        Some(def.position.file.as_str())
    }
}
/// The line each unit of a split build starts with, as the C driver reads it (`c_driver`).
pub const SPLIT_UNIT: &str = "/*@LOFT_UNIT ";

/// `LOFT_TRACE_TABLES=1` — the unit's type tables as the bodies registered them: the copy
/// table's types, the described ones, whether the code names the table at all, the default
/// images, the enum names, the key tables, the rendered types and the Unicode tables.  A layer of the loft-written generator's
/// comparison (`cgen_survey.py --layer tables`), one line per unit.
fn trace_tables(cx: &Cx) {
    if !crate::env_once!(std::env::var("LOFT_TRACE_TABLES").is_ok_and(|v| v != "0")) {
        return;
    }
    let list = |s: &std::collections::BTreeSet<u16>| {
        s.iter().map(u16::to_string).collect::<Vec<_>>().join(",")
    };
    let defaults: std::collections::BTreeSet<u16> = cx.defaults.borrow().keys().copied().collect();
    eprintln!(
        "[tables]\tunit\tcopy={}\tdescribed={}\tnames={}\tdefaults={}\tenums={}\tkeys={}\tshows={}\tunicode={}\tconsts={}",
        list(&cx.copy_types.borrow()),
        list(&cx.described.borrow()),
        u8::from(cx.names_types.get()),
        list(&defaults),
        list(&cx.enum_names.borrow()),
        list(&cx.key_types.borrow()),
        list(&cx.show_types.borrow()),
        cx.unicode
            .borrow()
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join(","),
        cx.consts
            .borrow()
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(","),
    );
}

/// The program's lazy drivers as the runtime calls them (`loft_lazy_miss`): an adapter per
/// driver with the fixed shape `(coll, source, key_int, key_text) -> integer`, the table of
/// them by the element type each serves (`Data::lazy_fetch_drivers`, the one answer both
/// backends read), or — when the drivers were refused — the reason, which every miss reports.
fn lazy_driver_table(
    cx: &Cx,
    drivers: Result<Vec<(String, u32)>, String>,
) -> Result<String, Refusal> {
    let mut out = String::new();
    let (found, refusal) = match drivers {
        Ok(found) => (found, None),
        Err(why) => (Vec::new(), Some(why)),
    };
    let mut rows = Vec::new();
    for (i, (element, d)) in found.iter().enumerate() {
        let def = cx.data.def(*d);
        if def.attributes().iter().any(|a| a.hidden) {
            return Err(Refusal {
                function: def.original_name().clone(),
                why: "a lazy driver with a hidden parameter".into(),
            });
        }
        let _ = writeln!(
            out,
            "static int64_t loft_lazydrv{i}(loft_cx *cx, loft_ref c, loft_str s, int64_t ki, loft_str kt) {{ \
             return {}(cx, c, s, ki, kt); }}",
            c_name(cx.data, *d)
        );
        rows.push(format!(
            "{{ {}, loft_lazydrv{i} }}",
            body::c_string(element)
        ));
    }
    let _ = writeln!(
        out,
        "static const loft_lazy_driver loft_lazy_driver_table[] = {{ {} }};\n\
         static const uint32_t loft_nlazy_driver_table = {};\n\
         static const char *const loft_lazy_driver_refusal_text = {};",
        if rows.is_empty() {
            "{ 0, 0 }".to_string()
        } else {
            rows.join(", ")
        },
        rows.len(),
        refusal.map_or_else(|| "0".to_string(), |w| body::c_string(&w))
    );
    Ok(out)
}

/// The `[c]` libraries the program's packages declare, as the unit carries them: a `[c] shim` is
/// built into its static archive for the compiler that links the unit (`c_shim::cc_archive`;
/// off Windows the same artefact a `--static` program links) and named in a `/* link: <path> */` line for whoever
/// compiles the unit, its sources in `/* shim-source: <path> */` lines for a wasm32 build.  A
/// shim is never a part of the unit's own translation unit: its sources may carry `static`
/// names of their own (the vendored BearSSL does), and a binding declares its callee by the
/// signature the package wrote, which need only match the shim's ABI (`void *` against the
/// shim's `void **`), not its spelling.  A declared library (`libs`, `optional-libs`)
/// is named the same way, for the linker.  `scripts/c_sweep.py` and `tests/c_emit.rs` read
/// the `link:` lines.
#[expect(
    clippy::too_many_lines,
    reason = "one pass over the declared libraries: the header, the shim's three forms, the link lines"
)]
fn c_libraries(
    data: &Data,
    ffi_libs: &std::collections::BTreeSet<(String, String)>,
    hosted: bool,
) -> String {
    let mut out = String::new();
    // A required library is linked: the file the package ships, else its soname in the system
    // linker's spelling.  An optional one (`[c] optional-libs`) never is — it is
    // opened when its package's symbol is first called, or when `c_library_available` asks.
    let os = crate::platform::host_lib_os();
    let mut links: Vec<String> = Vec::new();
    let mut carried: Vec<String> = Vec::new();
    // A library is available only when it exports every symbol its package declares
    // (`c_libs::library_available`): the symbols each one is asked for at run time.
    let pkg_syms = |pkg: &str| -> Vec<String> {
        let mut own: Vec<String> = (0..data.definitions())
            .filter(|&d| {
                let def = data.def(d);
                let def_body = data.body(d);
                (def.is_c_binding(def_body) || def.is_c_twin(def_body))
                    && data.c_owner_pkg(def.position().file.as_str()) == Some(pkg)
            })
            .filter_map(|d| {
                crate::c_signature::of(data, d, crate::c_signature::CTarget::host())
                    .and_then(Result::ok)
                    .map(|s| body::c_string(&s.symbol))
            })
            .collect();
        own.sort();
        own.dedup();
        own
    };
    let mut syms: Vec<Vec<String>> = Vec::new();
    let mut optional: Vec<String> = Vec::new();
    // The link inputs that are a library the package ships: a shipped program opens these at
    // start instead (`/* bound: */`, read by `c_driver::build`).
    let mut bound: Vec<String> = Vec::new();
    for lib in data.c_libraries.iter().filter(|l| l.shim.is_empty()) {
        let dir = std::path::Path::new(&lib.pkg_dir);
        let shipped = crate::platform::existing_lib_beside(dir, &lib.name, os);
        if lib.optional {
            // Where `dlopen` looks: the file beside the package, else the name's spellings.
            let mut cands: Vec<String> = Vec::new();
            if let Some(file) = &shipped {
                cands.push(body::c_string(&crate::file_access::portable(
                    &dir.join(file),
                )));
            }
            for v in crate::platform::lib_variants(&lib.name, os) {
                let c = body::c_string(&v);
                if !cands.contains(&c) {
                    cands.push(c);
                }
            }
            cands.push("0".to_string());
            let mut own = pkg_syms(&lib.pkg_dir);
            own.push("0".to_string());
            let i = optional.len();
            let _ = writeln!(
                out,
                "static const char *const loft_coptc{i}[] = {{ {} }};\n\
                 static const char *const loft_copts{i}[] = {{ {} }};",
                cands.join(", "),
                own.join(", ")
            );
            optional.push(format!(
                "{{ {}, {}, loft_coptc{i}, loft_copts{i} }}",
                body::c_string(&lib.name),
                told_package(&lib.pkg_dir)
            ));
            continue;
        }
        if let Some(file) = &shipped {
            let args = crate::platform::c_link_args_for_file(&dir.join(file));
            bound.extend(args.iter().cloned());
            links.extend(args);
        } else {
            links.push(crate::platform::c_link_arg_for_soname(&lib.name));
        }
        carried.push(body::c_string(&lib.name));
        syms.push(pkg_syms(&lib.pkg_dir));
    }
    let _ = writeln!(
        out,
        "static const loft_c_optlib loft_coptlibs[] = {{ {} }};\n\
         static const uint32_t loft_ncoptlibs = {};",
        if optional.is_empty() {
            "{ 0, 0, 0, 0 }".to_string()
        } else {
            optional.join(", ")
        },
        optional.len()
    );
    // The libraries a shipped program opens at start (`loft_c_bind_libraries`): each
    // one's package, version and file, never its directory — a package's `#c` libraries, and
    // the prebuilt native parts the unit calls (`loft_ffi_sym` finds its symbols there).
    let row = |pkg_dir: &str, file: String, shim: bool| {
        let (package, version) = package_identity(pkg_dir);
        format!(
            "{{ {}, {}, {}, {} }}",
            body::c_string(&package),
            body::c_string(&version),
            body::c_string(&file),
            u8::from(shim)
        )
    };
    let mut rows: Vec<String> = data
        .shipped_c_libraries()
        .into_iter()
        .map(|(lib, path)| {
            row(
                &lib.pkg_dir,
                crate::file_access::file_name(path.as_path()).unwrap_or_default(),
                !lib.shim.is_empty(),
            )
        })
        .collect();
    for (pkg_dir, lib) in ffi_libs {
        rows.push(row(
            pkg_dir,
            crate::file_access::file_name(lib.as_str()).unwrap_or_default(),
            false,
        ));
    }
    let _ = writeln!(
        out,
        "static const loft_c_boundlib loft_cboundlibs[] = {{ {} }};\n\
         static const uint32_t loft_ncboundlibs = {};",
        if rows.is_empty() {
            "{ 0, 0, 0, 0 }".to_string()
        } else {
            rows.join(", ")
        },
        rows.len()
    );
    // A shim of a package with optional libraries is reached through the program's own
    // symbols (`loft_c_lazy_sym`), which the linker exports only when asked.
    if data.c_libraries.iter().any(|l| {
        !l.shim.is_empty()
            && data
                .c_libraries
                .iter()
                .any(|o| o.optional && o.pkg_dir == l.pkg_dir)
    }) && let Some(arg) = crate::platform::c_export_dynamic_arg()
    {
        links.push(arg.to_string());
    }
    // A shim is linked into the binary: its symbols are there, and asked for nothing.  A hosted
    // unit opens it by its path (`loft_host_bind_libraries`); a program only compares a name with
    // it (`c_library_available`), so its entry is the file's name, which is the same in every
    // checkout (REPRODUCIBLE_OUTPUT.md).
    for lib in data.c_libraries.iter().filter(|l| !l.shim.is_empty()) {
        carried.push(body::c_string(&if hosted {
            lib.name.clone()
        } else {
            crate::file_access::file_name(lib.name.as_str()).unwrap_or_else(|| lib.name.clone())
        }));
        syms.push(Vec::new());
    }
    for (i, own) in syms.iter().enumerate() {
        let mut list = own.clone();
        list.push("0".to_string());
        let _ = writeln!(
            out,
            "static const char *const loft_clibsym{i}[] = {{ {} }};",
            list.join(", ")
        );
    }
    let tables: Vec<String> = (0..syms.len())
        .map(|i| format!("loft_clibsym{i}"))
        .collect();
    let _ = writeln!(
        out,
        "static const char *const *const loft_clibsyms[] = {{ {} }};",
        if tables.is_empty() {
            "0".to_string()
        } else {
            tables.join(", ")
        }
    );
    let _ = writeln!(
        out,
        "static const char *const loft_clibs[] = {{ {} }};\nstatic const uint32_t loft_nclibs = {};",
        if carried.is_empty() {
            "0".to_string()
        } else {
            carried.join(", ")
        },
        carried.len()
    );
    for lib in &data.c_libraries {
        if lib.shim.is_empty() {
            let _ = writeln!(
                out,
                "/* `#c` library {} (package {}) */",
                lib.name, lib.pkg_dir
            );
        } else if let Some(so) = hosted
            .then(|| std::path::Path::new(&lib.pkg_dir).join(&lib.name))
            // Linked by name where a run path finds it (`platform::c_rpath_arg`).  Windows has
            // none and needs none: a gcc-style linker takes the DLL by its path and records its
            // name, and the loader answers that name with the image already in the process.
            // MSVC's `cl` links only an import library, so it takes the archive below.
            .filter(|so| {
                (crate::platform::c_rpath_arg(so.parent()).is_some()
                    || !crate::platform::c_compiler_is_msvc(&crate::platform::c_unit_compiler()))
                    && crate::file_access::exists(so)
            })
        {
            // `@PLN206 P5` — a hosted unit runs in the interpreter's process, which has the
            // shim's shared library loaded already (`name`, the library `c_shim::build` made
            // for the parse): linked by its own name, the unit reaches
            // that one image, so a shim's state (a generator, a table, a handle counter) is
            // one in the process.  A copy linked in from the archive would be a second.
            let _ = writeln!(
                out,
                "/* `[c] shim` of package {}, the interpreter's shared image */",
                lib.pkg_dir
            );
            for a in crate::platform::c_link_shared_args(&so)
                .into_iter()
                .chain(crate::platform::c_rpath_arg(so.parent()))
            {
                let _ = writeln!(out, "/* link: {a} */");
            }
        } else if let Ok(archive) = crate::c_shim::cc_archive(&lib.pkg_dir, &lib.shim) {
            // Archived for the compiler that links this unit (`c_shim::cc_archive`), whatever
            // the host's static-link archiver for rustc is.  The sources are named
            // too, for a wasm32 build, which compiles them instead of linking the host archive.
            // A package with optional libraries reaches its shim through `dlsym`, so the
            // archive is linked whole — nothing references its symbols directly.
            let _ = writeln!(
                out,
                "/* `[c] shim` of package {}, {} sources */",
                lib.pkg_dir,
                lib.shim.len()
            );
            let path = crate::file_access::portable(&archive);
            let lazy = data
                .c_libraries
                .iter()
                .any(|o| o.optional && o.pkg_dir == lib.pkg_dir);
            let args = if lazy {
                crate::platform::c_whole_archive_args(&path)
            } else {
                // A shipped program links it whole, or not at all when its library goes beside
                // the program (`c_driver::build`).
                let _ = writeln!(out, "/* shim-archive: {path} */");
                vec![path]
            };
            for a in args {
                let _ = writeln!(out, "/* link: {a} */");
            }
            for src in &lib.shim {
                let _ = writeln!(
                    out,
                    "/* shim-source: {} */",
                    crate::file_access::portable_str(src)
                );
            }
        } else {
            let _ = writeln!(
                out,
                "/* `[c] shim` of package {}: compile and link these sources with this unit */",
                lib.pkg_dir
            );
            for src in &lib.shim {
                let _ = writeln!(out, "/* link: {} */", crate::file_access::portable_str(src));
            }
        }
    }
    for l in bound {
        let _ = writeln!(out, "/* bound: {l} */");
    }
    for l in links {
        let _ = writeln!(out, "/* link: {l} */");
    }
    out
}

/// A constant's store as the unit writes it (`Cx::const_code`): its word count, trailing zero
/// words left off, and the words as `Nu, Nu, …`.
#[must_use]
pub fn const_words(stores: &Stores, r: &crate::keys::DbRef) -> (u32, String) {
    let store = stores.store(r);
    let mut n = store.capacity_words();
    while n > 1 && store.get_u32_raw(n - 1, 0) == 0 && store.get_u32_raw(n - 1, 4) == 0 {
        n -= 1;
    }
    let words: Vec<String> = (0..n)
        .flat_map(|w| [store.get_u32_raw(w, 0), store.get_u32_raw(w, 4)])
        .map(|x| format!("{x}u"))
        .collect();
    (n, words.join(", "))
}

/// Every built constant's store (`const_words`), by definition: what the loft-written C writer
/// prints for it, carried in the program image (`ImageConst`).
#[must_use]
pub fn const_facts(data: &Data, stores: &Stores) -> Vec<(u32, u32, String)> {
    (0..data.definitions())
        .filter_map(|d| {
            let r = data.def(d).const_ref?;
            let (n, words) = const_words(stores, &r);
            Some((d, n, words))
        })
        .collect()
}

#[must_use]
pub fn host_facts(data: &Data, stores: &Stores) -> crate::ir_store::HostFacts {
    use crate::database::sql_query::{Mapping, QueryShape, derive_select};
    let (mut reflects, mut fetches, mut lazy) = (false, false, false);
    let mut seen = std::collections::HashSet::new();
    for d in 0..data.definitions() {
        data.body(d).code.walk(&mut |v| {
            let Value::Call(c, _) = v else {
                return;
            };
            if !seen.insert(*c) {
                return;
            }
            let name = runtime_name(data, *c);
            reflects |= matches!(
                name,
                "n_reflect_type" | "n_type_named" | "n_reflect_field" | "n_reflect_field_path"
            );
            lazy |= is_lazy_native(name);
            fetches |= matches!(name, "n_store_load_url" | "n_store_load_url_trusted")
                || native_c(name) == Some("loft_pg_load_keys")
                || in_binary_native(data.def(*c).native()) == Some("loft_kernel_http_fetch");
        });
    }
    let mut facts = crate::ir_store::HostFacts {
        consts: const_facts(data, stores),
        ..crate::ir_store::HostFacts::default()
    };
    if reflects {
        facts.reflect = reflect::table_of(stores);
    }
    if fetches || lazy {
        facts.tls_lines = tls::unit_lines();
    }
    if lazy {
        for tp in 0..stores.types.len() {
            let tp = tp as u16;
            let desc = stores.layout_descriptor(&[tp]);
            let Some(sql) = derive_select(&desc, tp, &QueryShape::Equality, &Mapping::default())
            else {
                continue;
            };
            let filter = derive_select(
                &desc,
                tp,
                &QueryShape::Filter(String::new()),
                &Mapping::default(),
            );
            let range = derive_select(&desc, tp, &QueryShape::Range, &Mapping::default());
            facts.sql_plans.push(crate::ir_store::SqlPlanShape {
                tp,
                text: sql.text.clone(),
                params: sql.params.len(),
                columns: sql
                    .columns
                    .iter()
                    .map(|c| (c.column.clone(), c.field))
                    .collect(),
                filter: filter.map(|f| f.text),
                range: range.as_ref().map(|r| (r.text.clone(), r.params.len())),
            });
        }
        match data.lazy_fetch_drivers() {
            Ok(found) => facts.lazy_drivers = found,
            Err(why) => facts.lazy_refusal = why,
        }
    }
    facts
}

#[must_use]
#[cfg(feature = "mmap")]
pub fn c_library_facts(data: &Data) -> Vec<crate::ir_store::CLibFacts> {
    let os = crate::platform::host_lib_os();
    let export = crate::platform::c_export_dynamic_arg()
        .unwrap_or("")
        .to_string();
    data.c_libraries
        .iter()
        .map(|lib| {
            let dir = std::path::Path::new(&lib.pkg_dir);
            let found = crate::platform::existing_lib_beside(dir, &lib.name, os);
            let (package, version) = package_identity(&lib.pkg_dir);
            let mut f = crate::ir_store::CLibFacts {
                shipped: found
                    .as_ref()
                    .map(|file| crate::file_access::portable(&dir.join(file)))
                    .unwrap_or_default(),
                package,
                version,
                export_dynamic: export.clone(),
                ..Default::default()
            };
            if lib.optional {
                f.variants = crate::platform::lib_variants(&lib.name, os).join("\n");
            } else if lib.shim.is_empty() {
                let links = match &found {
                    Some(file) => {
                        let args = crate::platform::c_link_args_for_file(&dir.join(file));
                        f.bound = args.join("\n");
                        args
                    }
                    None => vec![crate::platform::c_link_arg_for_soname(&lib.name)],
                };
                f.links = links.join("\n");
            }
            if !lib.shim.is_empty()
                && let Ok(archive) = crate::c_shim::cc_archive(&lib.pkg_dir, &lib.shim)
            {
                let path = crate::file_access::portable(&archive);
                let lazy = data
                    .c_libraries
                    .iter()
                    .any(|o| o.optional && o.pkg_dir == lib.pkg_dir);
                f.links = if lazy {
                    crate::platform::c_whole_archive_args(&path).join("\n")
                } else {
                    path.clone()
                };
                f.archive = path;
            }
            f
        })
        .collect()
}

/// What the C calls the package in `pkg_dir`: its name and version.  A unit is kept for a later
/// build and says this name, so it may not say where the package lies (loft#3528).
fn told_package(pkg_dir: &str) -> String {
    let (package, version) = package_identity(pkg_dir);
    body::c_string(&format!("{package} {version}"))
}

fn package_identity(pkg_dir: &str) -> (String, String) {
    let manifest = crate::manifest::read_manifest(&format!("{pkg_dir}/loft.toml"));
    let package = manifest
        .as_ref()
        .and_then(|m| m.name.clone())
        .or_else(|| crate::file_access::file_name(pkg_dir))
        .unwrap_or_default();
    let version = manifest
        .and_then(|m| m.version)
        .unwrap_or_else(|| "0".to_string());
    (package, version)
}

/// The macros a unit's runtime is compiled under, from what it reaches: a foreign store, the
/// JSON reader and tree, the typed parse, reflection, frames — and whether it parses and
/// reflects, which add tables after the runtime.
#[expect(
    clippy::too_many_lines,
    reason = "one define per runtime feature a unit can reach, in the runtime's order"
)]
fn unit_defines(
    data: &Data,
    stores: &Stores,
    cx: &Cx,
    reached: &std::collections::HashSet<u32>,
) -> (String, bool, bool) {
    let mut out = String::new();
    // @PLN217 — a 32-bit build (`--width 32`): the runtime that follows is compiled at that
    // width (`loft_width.h`, its first header), as every library's shim is.
    if crate::keys::width32_all() {
        out.push_str("#ifndef LOFT_WIDTH32\n#define LOFT_WIDTH32\n#endif\n");
    }
    // The standard library's routine, not a library's function of the same name (the self-hosted
    // front end's `crt::file_map` maps through its own shim) nor a program's of a name the library
    // keeps private (`@FR-F-Std`).
    let reaches_std = |name: &str| reached.iter().any(|&d| runtime_name(data, d) == name);
    // A split build (@PLN249 B8) links units written at different times, so the runtime every
    // unit carries cannot depend on what the program's other files reach: each feature that
    // only adds runtime code (and links nothing beyond the C library) is in, and threads are
    // never left out.  The one-unit and the shipped build keep the smallest set.
    let split = cx.split_units.get();
    if split || reaches_std("n_file_map") {
        out.push_str("#define LOFT_FOREIGN 1\n");
    }
    // `@FR-Path-Case` — a unit that reaches the file library compares a name with the entries
    // of its directory the way the interpreter does, through the full lowercase mapping
    // (`str::to_lowercase`): `É.txt` beside `é.txt` is a case clash, not a second file.  The
    // table is the one `t.to_lowercase()` already registers, so only such a unit carries it.
    // The library is the file's FUNCTIONS.  An operator declared there is no file access: an
    // `Op…` (the walks', the cursors') is in every unit with a loop, and a type's own
    // `operator to_text` (`Release`'s) in every unit that formats a record (`@C177` reaches
    // every override), so counting either gave such units the table.
    if split
        || reached.iter().any(|&d| {
            let def = data.def(d);
            def.position.file.ends_with("02_files.loft")
                && !is_operator(data, d)
                && !def.name().contains('#')
        })
    {
        cx.unicode_case(false);
        out.push_str("#define LOFT_PATH_FOLD 1\n");
    }
    // `@FR-R-NoThreads`: a unit with no `par` loop on threads and no engine kernel (whose HTTP
    // workers are threads) runs loft code on one thread: it starts no thread and links none.
    let engine = reached
        .iter()
        .filter_map(|&d| in_binary_native(data.def(d).native()))
        .any(|r| {
            r.starts_with("loft_kernel_")
                || r.starts_with("loft_swap_")
                || r.starts_with("loft_rebuild_")
                || r == "loft_live_flip"
        });
    // `@FR-F-Render-Child` — a render or a typed read of a type that nests continues on a
    // fresh thread stack every `LOFT_DEEP_SEGMENT` levels (`loft_deep_call`): the third way
    // loft code runs on a second thread.
    let deep = cx
        .show_types
        .borrow()
        .iter()
        .chain(cx.parse_types.borrow().iter())
        .any(|&tp| type_nests(stores, tp));
    if !split
        && !cx.threads.get()
        && !engine
        && !deep
        && !crate::env_once!(std::env::var("LOFT_NO_THREAD_FACT").is_ok_and(|v| v != "0"))
    {
        out.push_str("#define LOFT_NO_THREADS 1\n");
        let _census_unit = crate::rewrite_census::InBody::enter("c", "");
        // @no-decline: match only: the pattern is a unit that runs no `par` loop on threads and
        //   reaches no engine kernel; a unit that does is not the pattern, and no test follows
        //   the match
        crate::rewrite_census::fired("R-NoThreads", 1);
    }
    // The JSON reader (`loft_json.h`) is compiled in for a unit that reads JSON: the JsonValue
    // tree with its layout read from this program's type table for one that reaches a JSON
    // native, the typed walk (`loft_parse.h`) for one that parses a type.
    let json_tree = split
        || reached.iter().any(|&d| {
            let n = runtime_name(data, d);
            n.starts_with("n_json_")
                || data.def(d).name().starts_with("t_9JsonValue_")
                || n == "n_struct_from_jsonvalue"
                || n == "n_store_parse_ahead_json"
        })
        || (cx.show_types.borrow().iter())
            .chain(cx.parse_types.borrow().iter())
            .any(|&t| {
                stores
                    .types
                    .get(t as usize)
                    .is_some_and(|t| t.name == "JsonValue")
            });
    let parses = split || !cx.parse_types.borrow().is_empty() || reaches_std("n_parse_errors_of");
    if json_tree || parses {
        out.push_str("#define LOFT_JSON 1\n");
    }
    if json_tree {
        out.push_str(&json_layout(stores));
    }
    if parses {
        out.push_str("#define LOFT_PARSE 1\n");
    }
    // A unit that converts a store of another layout on load (@PLN196) carries the converter;
    // it builds records through the parse writer, which `upgrade_of` made this unit hold.
    if parses && (split || !cx.upgrades.borrow().is_empty()) {
        out.push_str("#define LOFT_UPGRADE 1\n");
    }
    let reflects = split
        || reached.iter().any(|&d| {
            matches!(
                runtime_name(data, d),
                "n_reflect_type" | "n_type_named" | "n_reflect_field" | "n_reflect_field_path"
            )
        });
    if reflects {
        out.push_str("#define LOFT_REFLECT 1\n");
    }
    if cx.lazy.get() {
        // A driver's fault is contained and the program goes on, so its frames' texts are
        // released at the jump (`LOFT_HOLD`, loft#2198) — or every failed fetch leaks them.
        out.push_str(
            "#define LOFT_LAZY 1\n#ifndef LOFT_HALT_RELEASE\n#define LOFT_HALT_RELEASE 1\n#endif\n",
        );
    }
    // A split build's unit may be linked into a program that runs tests, whose failed assert
    // jumps past the unit's frames and releases what they hold (`LOFT_HOLD`): every unit keeps
    // them, so `loft_cx` has one layout in every unit and a halt frees every frame's texts.
    if split {
        out.push_str("#ifndef LOFT_HALT_RELEASE\n#define LOFT_HALT_RELEASE 1\n#endif\n");
    }
    let runtimes: Vec<&str> = reached
        .iter()
        .filter_map(|&d| in_binary_native(data.def(d).native()))
        .collect();
    if split
        || runtimes
            .iter()
            .any(|r| matches!(*r, "loft_process_run" | "loft_git_query"))
    {
        out.push_str("#define LOFT_PROCESS 1\n");
    }
    if runtimes.iter().any(|r| {
        r.starts_with("loft_kernel_")
            || r.starts_with("loft_swap_")
            || r.starts_with("loft_rebuild_")
            || *r == "loft_live_flip"
    }) {
        out.push_str("#define LOFT_ENGINE 1\n");
    }
    out.push_str(&fetch_defines(data, reached, &runtimes, cx.lazy.get()));
    // A page's module jumps nowhere unless a lazy driver's fault must be contained, so it is
    // built without wasm's exception handling, which asyncify cannot carry (`c_driver`).
    if cx.browser && !cx.lazy.get() {
        out.push_str("#define LOFT_NO_JUMPS 1\n");
    }
    // A split build's runtime serves units it does not write: a placed file's unit may call
    // into a library's native part this build never sees (`loft_ffi_sym`), as it may run a
    // process.
    if split || !cx.ffi_libs.borrow().is_empty() {
        out.push_str("#define LOFT_FFI 1\n");
    }
    if cx.frames.get() {
        let sf = stores.name("StackFrame");
        let at = |f: &str| stores.position(sf, f);
        let _ = writeln!(
            out,
            "#define LOFT_FRAMES 1\n#define LOFT_SF_SIZE {}\n#define LOFT_SF_FUNCTION {}\n\
             #define LOFT_SF_FILE {}\n#define LOFT_SF_LINE {}\n#define LOFT_SF_ARGS {}\n\
             #define LOFT_SF_VARS {}",
            stores.size(sf),
            at("function"),
            at("file"),
            at("line"),
            at("arguments"),
            at("variables")
        );
    }
    // @PLN217 — under the 32-bit regime a width-neutral field of the standard library's
    // stack-frame and reflection records is 4 bytes, and the runtime writes it at that width.
    // Nothing is written in a 64-bit build.
    if stores.field_bytes(stores.name("StackFrame"), "line") == 4 {
        out.push_str("#define LOFT_STD_INT4 1\n");
    }
    if stores.field_bytes(stores.name("ValueInfo"), "f") == 4 {
        out.push_str("#define LOFT_STD_SINGLE 1\n");
    }
    // The call-depth cap the interpreter enforces (`limits::MAX_CALL_DEPTH`), and the line that
    // says what to write instead, stated here so the runtime holds no copy of either that
    // drifts.  A development build stops a runaway recursion before it takes the machine
    // with it; a shipped one (`--ship`) has no cap: it runs as deep as the hardware allows.
    if !crate::ship_tier::shipped_units() {
        let _ = writeln!(
            out,
            "#define LOFT_MAX_CALL_DEPTH {}\n#define LOFT_STACK_OVERFLOW_HELP \"{}\"",
            crate::limits::MAX_CALL_DEPTH,
            crate::runtime_error::STACK_OVERFLOW_HELP
        );
    }
    (out, parses, reflects)
}

/// A unit that fetches over a URL: `LOFT_NET` for the whole-image loads and for the paged loaders
/// and lazy bindings, whose image may be an `http(s)://` one read by range (`loft_net.h`), and for
/// any of them or `http_fetch` the TLS client its `https://` requests run over
/// (`tls::unit_lines`).
/// A native of a lazily bound collection (`loft_lazy.h`).  A unit that reaches ANY of them carries
/// that header: a program may ask `store_lazy_error` of a collection it never bound, and the
/// answer (no failure, `""`) is the header's as well as the interpreter's.
fn is_lazy_native(name: &str) -> bool {
    matches!(
        name,
        "n_store_bind_lazy"
            | "n_store_lazy_query"
            | "n_store_lazy_range"
            | "n_store_lazy_error"
            | "n_store_lazy_faults"
            | "n_store_lazy_clear"
            | "n_store_lazy_fail"
    )
}

fn fetch_defines(
    data: &Data,
    reached: &std::collections::HashSet<u32>,
    runtimes: &[&str],
    lazy: bool,
) -> String {
    // A per-file build's link unit defines the runtime functions the other units call, and a
    // placed file's calls are not in what this build reaches: the seed says a unit loads.
    let loads = lazy
        || link::seed_net()
        || reached.iter().any(|&d| {
            let name = runtime_name(data, d);
            matches!(name, "n_store_load_url" | "n_store_load_url_trusted")
                || native_c(name) == Some("loft_pg_load_keys")
        });
    let mut out = String::new();
    if loads {
        out.push_str(NET_DEFINE);
        out.push('\n');
    }
    if loads || runtimes.contains(&"loft_kernel_http_fetch") {
        out.push_str(&tls::unit_lines());
    }
    out
}

/// `type_named`: a search of every type the program has, so the link unit's in a split build
/// (`link::TYPE_NAMED`), where the other entries read rows their own unit holds.
const REFLECT_NAMED: &str = r"
static loft_ref loft_type_named(loft_cx *cx, loft_str name) {
    for (uint32_t k = 0; k < loft_nrtypes; k++)
        if (strlen(loft_rtypes[k].lookup) == name.len && memcmp(loft_rtypes[k].lookup, name.p, name.len) == 0)
            return loft_reflect_build(cx, &loft_rlay, &loft_rtypes[k], loft_rtypes[k].name);
    return loft_ref_null(cx);
}
";

/// `reflect_type` and `type_named` over the emitted table (`reflect.rs`, `loft_reflect.h`).
const REFLECT_ENTRY: &str = r##"
static loft_ref loft_reflect_type(loft_cx *cx, int64_t kt) {
    uint16_t k = (uint16_t) kt;
    if (k < loft_nrtypes) return loft_reflect_build(cx, &loft_rlay, &loft_rtypes[k], loft_rtypes[k].name);
    char b[16];
    snprintf(b, sizeof b, "#%u", (unsigned) k);
    return loft_reflect_build(cx, &loft_rlay, &loft_rnone, b);
}

static loft_ref loft_reflect_field(loft_cx *cx, loft_ref value, int64_t position, int64_t kt) {
    return loft_reflect_field_at(cx, &loft_rlay, loft_rtypes, loft_nrtypes, value, value.pos, (uint16_t) kt, position);
}

static loft_ref loft_reflect_field_path(loft_cx *cx, loft_ref value, loft_ref path, int64_t kt) {
    return loft_reflect_field_path_at(cx, &loft_rlay, loft_rtypes, loft_nrtypes, value, path, (uint16_t) kt, (uint32_t) (((uint64_t) kt >> 16) & 0xFF));
}
"##;

/// The offsets of the JsonValue tree, as `native.rs` reads them through
/// `Stores::position`: each variant's payload, a JsonField's name and value, and the sizes of
/// a JsonValue, a JsonField and a text.
fn json_layout(stores: &Stores) -> String {
    let at = |tp: &str, field: &str| stores.position(stores.name(tp), field);
    format!(
        "#define LOFT_JV_SIZE {}\n#define LOFT_JF_SIZE {}\n#define LOFT_TEXT_SIZE {}\n\
         #define LOFT_JF_NAME {}\n#define LOFT_JF_VALUE {}\n#define LOFT_JV_BOOL_VALUE {}\n\
         #define LOFT_JV_NUMBER_VALUE {}\n#define LOFT_JV_INT_VALUE {}\n#define LOFT_JV_STRING_VALUE {}\n\
         #define LOFT_JV_ITEMS {}\n#define LOFT_JV_FIELDS {}\n#define LOFT_JV_DIGITS {}\n",
        stores.size(stores.name("JsonValue")),
        stores.size(stores.name("JsonField")),
        stores.size(stores.name("text")),
        at("JsonField", "name"),
        at("JsonField", "value"),
        at("JBool", "value"),
        at("JNumber", "value"),
        at("JInteger", "value"),
        at("JString", "value"),
        at("JArray", "items"),
        at("JObject", "fields"),
        at("JNumber", "digits"),
    )
}

/// C99 for the whole program: [`emit_unit`] from `main`, and the C `main` that calls it.
///
/// # Errors
/// A program without a `main` that takes nothing, or the first [`Refusal`].
///
/// `expected` names the messages a test is expected to fail with (one must appear in its
/// failure), or none for a test that must pass.
pub fn emit_program(
    data: &Data,
    stores: &Stores,
    expected: &dyn Fn(&str) -> Vec<String>,
) -> Result<String, Refusal> {
    // The rewrites this unit admitted, written where `LOFT_REWRITE_CENSUS` asks, as the native
    // writer writes its own after emitting: the census can then set the two writers side by side.
    // What the writer admits outside any function body (a signature, the unit's analyses) is
    // the C phase's too, under no function.
    emit_program_shaped(data, stores, expected, &UnitShape::default())
}

/// [`emit_program`] written for `shape`.
fn emit_program_shaped(
    data: &Data,
    stores: &Stores,
    expected: &dyn Fn(&str) -> Vec<String>,
    shape: &UnitShape,
) -> Result<String, Refusal> {
    let census_unit = crate::rewrite_census::InBody::enter("c", "");
    let out = emit_program_counted(data, stores, expected, shape);
    drop(census_unit);
    crate::rewrite_census::write();
    out
}

/// The test ledger's site table (`@F38`, [`crate::opt::ledger_sites`]) after the program's
/// functions, with the define that compiles `loft_ledger.h` in at the unit's top, and the
/// line `main` arms it with before anything runs; empty for a program built without
/// `LOFT_LEDGER`.
fn ledger_table(data: &Data, out: &mut String) -> String {
    if data.ledger_sites.is_empty() {
        return String::new();
    }
    out.insert_str(0, "#define LOFT_LEDGER 1\n");
    out.push_str("\nstatic const loft_lg_site loft_lg_table[] = {\n");
    for s in &data.ledger_sites {
        let _ = writeln!(
            out,
            "    {{ {}, UINT64_C(0x{:016x}), {}u, {} }},",
            body::c_string(&s.function),
            s.body,
            s.ordinal,
            s.kind
        );
    }
    out.push_str("};\n");
    format!(
        "    loft_ledger_arm(cx, loft_lg_table, {});\n",
        data.ledger_sites.len()
    )
}

/// `LOFT_C_IR=<name>` — the IR the C writer is handed for each function named `<name>`
/// (`n_<name>` and its `@cp` variants), on stderr in the form `LOFT_LOG`'s IR dump prints:
/// what the native path sees after the scope pass and the IR rewrites, which an
/// interpreted run's dump does not show (a per-file build places files from headers only
/// on this path).
fn dump_ir(data: &Data) {
    let Ok(want) = std::env::var("LOFT_C_IR") else {
        return;
    };
    let exact = format!("n_{want}");
    let variant = format!("{exact}@");
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if def.def_type != DefType::Function
            || !(def.name() == exact || def.name().starts_with(&variant))
        {
            continue;
        }
        let mut vars = crate::variables::Function::copy(def_body.variables());
        let mut s: Vec<u8> = Vec::new();
        if data
            .show_code(&mut s, &mut vars, def_body.code(), 0, false)
            .is_ok()
        {
            eprintln!("{} {}\n", def.header(data, d), String::from_utf8_lossy(&s));
        }
    }
}

fn emit_program_counted(
    data: &Data,
    stores: &Stores,
    expected: &dyn Fn(&str) -> Vec<String>,
    shape: &UnitShape,
) -> Result<String, Refusal> {
    let main = data.def_nr("n_main");
    if main >= data.definitions() {
        return emit_tests(data, stores, expected, shape);
    }
    let (main, call) = program_main(data, stores, main)?;
    dump_ir(data);
    let mut keep = std::collections::HashSet::new();
    let mut out = if data.per_file
        && split_units_asked(shape.browser || shape.wasm || shape.fragment)
    {
        let callable = per_file_roots(data, main, data.def(main).source);
        // @PLN249 B9 — the function values the other units of the link name, and the
        // sidecars: nothing this build writes names one a placed file's load reads.
        let seeded = link::seeded_functions(data, stores);
        let (out, unwritten) = emit_per_file(data, stores, &[main], &callable, &seeded, shape)?;
        // One duplicate-name table for every name kept, not one per name.
        let _fn_dups = FnDupsScope::enter(data);
        keep.extend(
            callable
                .iter()
                .filter(|d| !unwritten.contains(d))
                .flat_map(|&d| std::iter::once(c_name(data, d)).chain(place_form::name(data, d))),
        );
        keep.extend(link::seeded_kept());
        out
    } else {
        emit_unit_shaped(data, stores, &[main], shape)?
    };
    let ledger = ledger_table(data, &mut out);
    let limit = if runs_programs(data) {
        "    loft_heap_limit = 0;\n"
    } else {
        ""
    };
    let _ = write!(
        out,
        "\nint main(int argc, char **argv) {{\n    loft_cx *cx = &loft_main_cx;\n    loft_bind_tables();\n    loft_start(cx, argc, argv);\n{limit}    {}\n{ledger}    {call}\n    loft_leak_report(cx);\n    return loft_fatal_status(cx);\n}}\n",
        anchor(stores),
    );
    // The finished program names what it uses: what nothing names is not written.
    crate::timeout::checkpoint_phase("codegen-c/drop-unnamed");
    let out = tidy::drop_unnamed_keeping(&out, RUNTIME_END, &keep);
    // @PLN229 B1: the split build's units are cut last, from the finished unit — after `main` is
    // added and what nothing names is dropped, both of which read the program as one unit.
    Ok(units::into_units_exporting(
        &out,
        RUNTIME_END,
        &keep,
        shipped_parts(),
    ))
}

/// Does this program run other programs, in the runtime library beside it?  `LOFT_MEMORY_LIMIT`
/// is for the program that is run, whose stores that library counts: not for the one running it.
fn runs_programs(data: &Data) -> bool {
    (0..data.definitions()).any(|d| data.def(d).c_symbol == "loft_crt_enter_source_dir")
}

/// @PLN249 — a per-file unit: `own` are the roots the program itself runs (its `main`, the
/// tests), `callable` and `seeded` the ones written because another file's unit may call or
/// name them.  A function the C backend refuses is no refusal of the build while nothing in
/// `own` reaches it — the one-unit build never writes what the program does not reach, so it
/// never refuses it there — and the roots that reach it are left unwritten, as the one-unit
/// build leaves them.  A refused function `own` reaches stays the build's refusal.  What the
/// unit leaves out of a file whose header this build wrote, that header says
/// (`headers::add_c_refusals`): another file's unit calls a function its header carries a
/// body for, so a build that reaches one left out must be refused there.  Answers the unit and
/// the roots left unwritten.
fn emit_per_file(
    data: &Data,
    stores: &Stores,
    own: &[u32],
    callable: &[u32],
    seeded: &[u32],
    shape: &UnitShape,
) -> Result<(String, std::collections::HashSet<u32>), Refusal> {
    if let Some(function) = &data.whole_only {
        return Err(Refusal {
            function: function.clone(),
            why: "a written place whose list a function of another file moves".to_string(),
        });
    }
    let mut unwritten = std::collections::HashSet::new();
    // Each function left out, by the least refusal its reach holds (`FACT_C_REFUSES`).
    let mut refusals: std::collections::HashMap<u32, String> = std::collections::HashMap::new();
    loop {
        let roots: Vec<u32> = own
            .iter()
            .chain(callable)
            .chain(seeded)
            .copied()
            .filter(|d| !unwritten.contains(d))
            .collect();
        let refusal = match emit_unit_shaped(data, stores, &roots, shape) {
            Ok(out) => {
                #[cfg(feature = "mmap")]
                for line in crate::headers::add_c_refusals(data, &refusals) {
                    // `LOFT_TRACE_PER_FILE` (NATIVE.md § The per-file build).
                    if std::env::var_os("LOFT_TRACE_PER_FILE").is_some() {
                        eprintln!("per-file: {line}");
                    }
                }
                return Ok((out, unwritten));
            }
            Err(r) => r,
        };
        // The function refused, or a placed one whose reach holds that refusal.
        let placed_holds = |d: u32| {
            crate::scopes::placed_fact(data, d, crate::scopes::FACT_C_REFUSES)
                .flatten()
                .and_then(|a| a.split_once(": "))
                .is_some_and(|(f, _)| f == refusal.function)
        };
        let refused: Vec<u32> = (0..data.definitions())
            .filter(|&d| *data.def(d).original_name() == refusal.function || placed_holds(d))
            .collect();
        let reached = crate::opt::names::reachable_functions(data, own);
        if refused.is_empty() || refused.iter().any(|d| reached.contains(d)) {
            return Err(refusal);
        }
        let before = unwritten.len();
        let answer = format!("{}: {}", refusal.function, refusal.why);
        for &f in &refused {
            let above = crate::call_graph::reaching(data, f);
            unwritten.extend(roots.iter().copied().filter(|d| above.contains(d)));
            for d in above {
                let least = refusals.entry(d).or_insert_with(|| answer.clone());
                if answer < *least {
                    least.clone_from(&answer);
                }
            }
        }
        if unwritten.len() == before {
            return Err(refusal);
        }
    }
}

/// @PLN249 B10 — the functions a per-file build writes beside what `main` reaches: every
/// loft function of a file parsed here that another file can call (`Data::callable_elsewhere`),
/// a declared binding to a native among them (its wrapper, which callers in other files name).
/// A file's unit is then a function of its own source and the headers it reads, never of what
/// the program it was built for happens to call: the program that links it may call more.
/// A generic's template is no function until it is instantiated, and an instance or a
/// standard-library function belongs to no one file, so neither roots a unit.  An upgrade fill
/// or routine wrapper roots its declaring file: the program's drain calls it, whichever files
/// load a store.  The drain and the register of the upgrade routines root the build that made
/// them: the link build places the files that load, so no body there calls the drain its unit
/// holds (`split_file`).  The program's own file (`own`, the file of `main` or of the tests)
/// roots only its upgrade fills: no other file of this link calls its functions, and a
/// program that uses it builds it as a library of its own.  A binding there no one calls then asks the link for no symbol,
/// as in the whole build.
fn per_file_roots(data: &Data, main: u32, own: u16) -> Vec<u32> {
    let fills: std::collections::HashSet<u32> = crate::parser::Parser::upgrade_fill_defs(data)
        .into_iter()
        .collect();
    let program_wide = ["n___upgrade_drain", "n___upgrade_register"]
        .map(|n| data.made_nr(n))
        .into_iter()
        .filter(|&d| d < data.definitions() && data.body(d).code != Value::Null);
    (0..data.definitions())
        .filter(|&d| {
            let def = data.def(d);
            let def_body = data.body(d);
            d != main
                && def.def_type == DefType::Function
                && def.rust.is_empty()
                // A function with a body: one written from its declaration alone is every
                // unit's own copy (`from_declaration`, `split_file`).
                && def_body.code != Value::Null
                && def.type_params.is_empty()
                && !def.is_made_for_calls()
                && !def.is_stdlib()
                // A declared type's cascade ends a value of it wherever one ends, as its
                // `drop` hook does (`Data::callable_elsewhere`): another file's unit calls it.
                && (((data.callable_elsewhere(d)
                    || (data.is_synthesized_cascade(d) && !data.is_cascade_of_spelled_type(d)))
                    && def.source != own)
                    || fills.contains(&d))
        })
        .chain(program_wide)
        .collect()
}

/// The program's `main` and the C statement that calls it, as the interpreter's
/// `State::execute_argv` and the other backends' entries call it: a declared `vector<text>`
/// parameter receives the program's arguments (`loft_arguments`, the ones after its name); the
/// HIDDEN return buffer `ref_return` adds to a heap-returning `main` is supplied as an ordinary
/// caller supplies it — a vector's as a real record of `main_vector<T>`, since a vector body
/// writes straight into its caller's record; a struct's or a data enum's as null, which its body
/// mints and answers; a text's as a work buffer the caller owns.  Each is freed when `main`
/// returns.  Any other parameter is refused.
fn program_main(data: &Data, stores: &Stores, main: u32) -> Result<(u32, String), Refusal> {
    let name = c_name(data, main);
    let refuse = || Refusal {
        function: "main".into(),
        why: "a main that takes arguments other than `vector<text>`".into(),
    };
    let (mut pre, mut args, mut post) = (String::new(), Vec::new(), String::new());
    let mut answer = "";
    for (i, a) in data.def(main).attributes().iter().enumerate() {
        if !a.hidden {
            if !matches!(a.typedef.base(), Type::Vector(e, _) if matches!(e.base(), Type::Text(_)))
            {
                return Err(refuse());
            }
            let _ = write!(pre, "loft_ref loft_main_args = loft_arguments(cx); ");
            args.push("loft_main_args".to_string());
            post.push_str("loft_free_ref(cx, loft_main_args); ");
            continue;
        }
        match a.typedef.base() {
            Type::Vector(elm, _) => {
                let tp = data.name_type(&data.vector_wrapper_name(elm), 0);
                if tp == u16::MAX {
                    args.push("loft_ref_null(cx)".to_string());
                    continue;
                }
                let size = stores.enum_parent_size(tp);
                let b = format!("loft_main_ret{i}");
                let _ = write!(
                    pre,
                    "loft_ref {b} = loft_ref_null(cx); loft_database_typed(cx, &{b}, {size}, {tp}); "
                );
                args.push(b.clone());
                let _ = write!(post, "loft_free_ref(cx, {b}); ");
            }
            Type::Reference(..) | Type::Enum(_, true, _) => {
                args.push("loft_ref_null(cx)".to_string());
                answer = "loft_ref loft_main_answer = ";
                post.push_str("loft_free_ref(cx, loft_main_answer); ");
            }
            Type::RefVar(t) if matches!(t.base(), Type::Text(_)) => {
                let b = format!("loft_main_text{i}");
                let _ = write!(pre, "loft_text {b} = {{ 0, 0, 0 }}; ");
                args.push(format!("&{b}"));
                let _ = write!(post, "loft_text_free(cx, &{b}); ");
            }
            _ => return Err(refuse()),
        }
    }
    Ok((
        main,
        format!("{{ {pre}{answer}{name}({}); {post}}}", cx_args(&args)),
    ))
}

/// C99 for a browser page's module (`--native-c --html`, @PLN203 C6): the unit as
/// [`emit_unit_for`] writes it for the browser, and the exported `loft_start` the page's script
/// runs it by — under asyncify, which suspends it at each frame the program yields and resumes
/// it from the same export.  The libc's constructors run first, once: a page never calls the
/// WASI `_start` that would.  On a threaded page (`LOFT_PAGE_POOL`, @C3) they run in the exported
/// `loft_pool_start`, which the page calls before `loft_start` to start the pool's workers.  And
/// since the program ends by returning rather than by `exit`, the export flushes what it printed
/// itself.
///
/// # Errors
/// A program without a `main` that takes nothing, or the first [`Refusal`].
pub fn emit_browser_program(data: &Data, stores: &Stores) -> Result<String, Refusal> {
    let main = data.def_nr("n_main");
    if main >= data.definitions() {
        return Err(Refusal {
            function: "main".into(),
            why: "a page without a main".into(),
        });
    }
    let (main, call) = program_main(data, stores, main)?;
    let mut out = emit_unit_for(data, stores, &[main], true)?;
    out.push_str(ASYNCIFY_REGION);
    let _ = write!(
        out,
        "\nextern void __wasm_call_ctors(void);\n\
         static int loft_page_ctors_run = 0;\n\
         static void loft_page_ctors(void) {{\n    \
         if (!loft_page_ctors_run) {{ loft_page_ctors_run = 1; __wasm_call_ctors(); }}\n}}\n\
         #if defined(LOFT_PAGE_POOL)\n\
         __attribute__((export_name(\"loft_pool_start\"))) int loft_pool_start(int n) {{\n    \
         loft_page_ctors();\n    return loft_pool_start_threads(n);\n}}\n\
         #endif\n\
         __attribute__((export_name(\"loft_start\"))) void loft_page_start(void) {{\n    \
         loft_cx *cx = &loft_main_cx;\n    \
         loft_page_ctors();\n    \
         loft_bind_tables();\n    loft_start(cx, 0, 0);\n    {}\n    {call}\n    loft_leak_report(cx);\n    \
         fflush(stdout);\n    fflush(stderr);\n}}\n\
         int main(void) {{ return 0; }}\n",
        anchor(stores),
    );
    Ok(out)
}

/// C99 for an ESP-IDF app (`--native-esp`, @PLN204): the unit, then `loft_esp.h` (the packed
/// assets as a read-only filesystem, the board's start-up), then the `app_main` ESP-IDF starts
/// in.  It runs the program as `main` would and goes back to the launcher when it ends.
///
/// # Errors
/// A program without a `main` that takes nothing, or the first [`Refusal`].
pub fn emit_esp_program(data: &Data, stores: &Stores) -> Result<String, Refusal> {
    let main = data.def_nr("n_main");
    if main >= data.definitions() {
        return Err(Refusal {
            function: "main".into(),
            why: "an app without a main".into(),
        });
    }
    let (main, call) = program_main(data, stores, main)?;
    // An app is a shipped artefact: its functions are kept whole.
    let shape = UnitShape {
        whole: true,
        ..UnitShape::default()
    };
    let mut out = emit_unit_shaped(data, stores, &[main], &shape)?;
    let _ = write!(
        out,
        "{ESP_ENTRY}\n    loft_cx *cx = &loft_main_cx;\n    loft_esp_note(cx, \"app\", -1);\n    loft_esp_nvs(cx);\n    \
         loft_esp_board(cx);\n    loft_esp_assets(cx);\n    loft_bind_tables();\n    \
         loft_start(cx, 0, 0);\n    {}\n    loft_esp_note(cx, \"main\", -1);\n    loft_esp_release(cx);\n    {call}\n    \
         loft_leak_report(cx);\n    loft_esp_end(cx, loft_fatal_status(cx));\n}}\n",
        anchor(stores),
    );
    crate::rewrite_census::write();
    // The tidy pass reads the written program only; the ESP half is the runtime's, so it goes in
    // after, just before the entry that calls it.
    let mut out = tidy::drop_unnamed(&out, RUNTIME_END);
    let at = out.rfind(ESP_ENTRY).unwrap_or(out.len());
    out.insert_str(at, include_str!("loft_esp.h"));
    Ok(out)
}

/// The first line of an ESP app's entry, where [`emit_esp_program`] puts `loft_esp.h`.
const ESP_ENTRY: &str = "\nvoid app_main(void) {";

/// loft#950 — the asyncify save region a page's module owns, as the Rust writer's
/// (`emit_asyncify_region`): the 8-byte control struct asyncify takes, the save area after it,
/// and a canary after that, so an overflow is reported (`loft_asyncify_ok`) instead of
/// overwriting the next static.  The page's controller (`doc/loft-asyncify.js`) reads where it
/// is and how large; it never picks an address itself.
const ASYNCIFY_REGION: &str = r#"
#define LOFT_ASYNCIFY_SAVE 16384
static struct __attribute__((aligned(16))) {
    uint8_t ctrl[8];
    uint8_t save[LOFT_ASYNCIFY_SAVE];
    uint8_t canary[8];
} loft_asyncify_region = { { 0 }, { 0 }, { 0x4c, 0x4f, 0x46, 0x54, 0x39, 0x35, 0x30, 0x21 } };
__attribute__((export_name("loft_asyncify_data"))) uint32_t loft_asyncify_data(void) {
    return (uint32_t) (uintptr_t) &loft_asyncify_region;
}
__attribute__((export_name("loft_asyncify_size"))) uint32_t loft_asyncify_size(void) {
    return LOFT_ASYNCIFY_SAVE;
}
__attribute__((export_name("loft_asyncify_ok"))) int32_t loft_asyncify_ok(void) {
    static const uint8_t canary[8] = { 0x4c, 0x4f, 0x46, 0x54, 0x39, 0x35, 0x30, 0x21 };
    return memcmp(loft_asyncify_region.canary, canary, 8) == 0;
}
"#;

/// The statement a generated `main` starts with: the directory a relative path resolves against
/// (the program's own, as the interpreter's `Stores::resolve_path` anchors it) and whether
/// the program anchors there at all (`#cwd` says no).
fn anchor(stores: &Stores) -> String {
    format!(
        "loft_set_anchor(cx, {});",
        i32::from(stores.program_relative)
    )
}

/// The C shape of each of a function's variables, in number order: a `&` parameter its target's,
/// a local nothing binds or one only ever bound to `null` the integer null's.
pub(crate) fn variable_shapes(
    cx: &Cx,
    vars: &crate::variables::Function,
    code: &Value,
    args: &[u16],
    body32: bool,
) -> Result<Vec<CType>, String> {
    let mut shapes = Vec::with_capacity(vars.count() as usize);
    // The locals a statement binds.  A `parallel` arm's locals are never scoped (the arm runs
    // on a frame of its own), so an unscoped local is no proof that nothing binds it.
    let mut bound = std::collections::HashSet::new();
    code.any_node(&mut |n| {
        if let Value::Set(v, _) = n {
            bound.insert(*v);
        }
        false
    });
    for v in 0..vars.count() {
        // A `&` parameter has its target's shape, passed as a pointer to it.
        let tp = match vars.tp(v).base() {
            Type::RefVar(inner) => inner,
            tp => tp,
        };
        // A name the first pass met before its declaration became a local of no type; the
        // second pass resolved it, so nothing binds it and the scope pass never scoped it.
        // It is declared as a placeholder nothing reads.
        if tp.is_unknown() && !args.contains(&v) && vars.scope(v) == u16::MAX && !bound.contains(&v)
        {
            shapes.push(CType::Int);
            continue;
        }
        // A local only ever bound to `null` (`x = null;`, never given a type) holds the
        // integer null; nothing reads it as another kind.
        if matches!(tp, Type::Null) && !args.contains(&v) {
            shapes.push(CType::Int);
            continue;
        }
        // `@FR-C-Never` — a local bound to a value that never arrives: the parser keeps the
        // diverging value as the statement and nothing after it, so no operator names the local
        // (loft#2388).  It takes the integer shape the null-only local takes, and `tidy` drops
        // the unused declaration.
        if matches!(tp, Type::Never) && !args.contains(&v) {
            shapes.push(CType::Int);
            continue;
        }
        let shape = if args.contains(&v) {
            cx.ctype(tp)
        } else {
            cx.local_ctype(tp, body32)
        };
        let c = shape.filter(|c| *c != CType::Void).ok_or_else(|| {
            let what = if args.contains(&v) {
                "parameter"
            } else {
                "local"
            };
            format!("{what} of type {}", type_word(tp))
        })?;
        shapes.push(c);
    }
    Ok(shapes)
}

/// `LOFT_TRACE_REACH=1` — what a unit reaches and what it writes, two lines on standard error:
/// `[reach]<TAB>root<TAB>names…`, every definition `opt::names::reachable_functions` finds from
/// the unit's roots, sorted by name; and `[functions]<TAB>root<TAB>names…`, the functions the
/// unit writes, in the order it writes them.  Layers of the loft-written generator's
/// comparison (12-c-generator.md § The layers beside the unit).
fn trace_reach(data: &Data, roots: &[u32], all: &[u32], fns: &[u32]) {
    if !crate::env_once!(std::env::var("LOFT_TRACE_REACH").is_ok_and(|v| v != "0")) {
        return;
    }
    let root = roots.first().map_or("", |d| data.def(*d).name());
    let mut reach: Vec<&str> = crate::opt::names::reachable_functions(data, all)
        .into_iter()
        .map(|d| data.def(d).name())
        .collect();
    reach.sort_unstable();
    eprintln!("[reach]\t{root}\t{}", reach.join(" "));
    let written: Vec<&str> = fns.iter().map(|d| data.def(*d).name()).collect();
    eprintln!("[functions]\t{root}\t{}", written.join(" "));
}

/// `LOFT_TRACE_COUNTERS=1` — every counted loop of function `d` as `loop_shape::range_counters`
/// reads it, in the order a walk of the body meets them: one line on standard error,
/// `[counters]<TAB>function<TAB>loop_var,index,next,inclusive …` (`next` is `-` in the
/// single-counter form, `inclusive` 0 or 1).  A function without one prints an empty row.  A
/// layer of the loft-written generator's comparison (12-c-generator.md § The layers beside the
/// unit).
fn trace_counters(cx: &Cx, d: u32) {
    if !crate::env_once!(std::env::var("LOFT_TRACE_COUNTERS").is_ok_and(|v| v != "0")) {
        return;
    }
    let def = cx.data.def(d);
    let def_body = cx.data.body(d);
    let mut row: Vec<String> = Vec::new();
    def_body.code().walk(&mut |v| {
        if let Value::Loop(lp) = v
            && let Ok(rc) = crate::loop_shape::range_counters(lp, cx.data)
        {
            row.push(format!(
                "{},{},{},{}",
                rc.loop_var,
                rc.index,
                rc.next.map_or("-".to_string(), |n| n.to_string()),
                u8::from(rc.inclusive)
            ));
        }
    });
    eprintln!("[counters]\t{}\t{}", def.name(), row.join(" "));
    // The `#index` of every `for e in v` loop its own bound keeps from overflowing
    // (`opt::iteration::bounded_iteration_index`), in the same order: `[iterations]`.
    let mut row: Vec<String> = Vec::new();
    def_body.code().walk(&mut |v| {
        if let Value::Loop(lp) = v
            && let Some(ix) = crate::opt::iteration::bounded_iteration_index(lp, cx.data)
        {
            row.push(ix.to_string());
        }
    });
    eprintln!("[iterations]\t{}\t{}", def.name(), row.join(" "));
}

/// `c` in a word, for a trace: a tuple by its members, since its number is the order tuples
/// were first met in.
fn shape_word(cx: &Cx, c: CType) -> String {
    match c {
        CType::Int => "int".into(),
        CType::Int32 => "int32".into(),
        CType::Bool => "bool".into(),
        CType::Text => "text".into(),
        CType::Ref => "ref".into(),
        CType::Enum => "enum".into(),
        CType::Float => "float".into(),
        CType::Single => "single".into(),
        CType::Char => "char".into(),
        CType::Fn => "fn".into(),
        CType::Tuple(id) => format!(
            "tuple({})",
            cx.tuple_shapes(id)
                .into_iter()
                .map(|m| shape_word(cx, m))
                .collect::<Vec<_>>()
                .join(",")
        ),
        CType::Ptr(lt) => format!("ptr({})", shape_word(cx, lt.ctype())),
        CType::Tr(g) => format!("tr{g}"),
        CType::TrVec => "trvec".into(),
        CType::Void => "void".into(),
    }
}

/// `LOFT_TRACE_SHAPES=1` — the C shape of every variable of function `d` as
/// [`variable_shapes`] derived it, before a rewrite reshapes any: one line per function on
/// standard error, `[shapes]<TAB>function<TAB>number:name=shape …`.  The layer the loft-written
/// generator's own derivation is compared with (`selfhost/bench/cgen_survey.py --layer shapes`,
/// 12-c-generator.md § The layers beside the unit); its format is that comparison's contract.
fn trace_shapes(cx: &Cx, d: u32, shapes: &[CType]) {
    if !crate::env_once!(std::env::var("LOFT_TRACE_SHAPES").is_ok_and(|v| v != "0")) {
        return;
    }
    let def = cx.data.def(d);
    let def_body = cx.data.body(d);
    let vars = def_body.variables();
    let row: Vec<String> = shapes
        .iter()
        .enumerate()
        .map(|(v, c)| format!("{v}:{}={}", vars.name(v as u16), shape_word(cx, *c)))
        .collect();
    eprintln!("[shapes]\t{}\t{}", def.name(), row.join(" "));
}

/// `@FR-R-Inline`: a function of at most twelve statements is declared `inline`.  The hint
/// raises the compiler's inlining budget for it, so a small helper called from a hot loop —
/// a push through `put`, an accessor — is taken into its caller, and the caller's locals stay
/// in registers across what was a call.  GCC left such a helper out of line and reloaded the
/// caller's spilled state after every call (bench 20: -69 % cycles); Clang decides alone.
/// Measured over every bench: nothing else moved beyond noise.  `LOFT_NO_INLINE_HINT=1` drops
/// the hint.
/// The C shape a destination twin answers scalar field `s` in.
pub(crate) fn dest_scalar_ctype(s: &crate::lower::destination::Scalar) -> CType {
    match s.rust {
        "f64" => CType::Float,
        "f32" => CType::Single,
        "u8" => CType::Bool,
        _ => CType::Int,
    }
}

/// `@FR-R-Inline`'s twin clause, the helper half: every function written with a `/*loft_hot:D*/`
/// storage marker becomes `static inline` when a twin's loop reaches it (`Cx::hot_helpers`) and
/// plain `static` otherwise — in the unit's own text and in the frame wrappers'.
fn resolve_hot_helpers(cx: &Cx, protos: &str, bodies: &str) -> (String, String) {
    let hot = cx.hot_helpers();
    {
        let _census_unit = crate::rewrite_census::InBody::enter("c", "");
        let inlined = cx
            .hot_candidates
            .borrow()
            .iter()
            .filter(|d| hot.contains(d))
            .count();
        // @no-decline: match only: the pattern is a function within the size bound (twelve
        //   statements, or a twin's or a hinted helper's own bound); a longer function is not
        //   the pattern, and no test follows the match
        crate::rewrite_census::fired("R-Inline/helper", inlined);
    }
    let cands = cx.hot_candidates.borrow().clone();
    let resolve = |text: &str| resolve_hot_markers(text, &cands, &hot);
    let decls = resolve(&cx.gen_decls.borrow());
    let wrapped = resolve(&cx.gen_bodies.borrow());
    *cx.gen_decls.borrow_mut() = decls;
    *cx.gen_bodies.borrow_mut() = wrapped;
    (resolve(protos), resolve(bodies))
}

/// Every `static /*loft_hot:D*/` and `static /*loft_hot_body:D*/` storage marker of a candidate
/// `D` in `text`, resolved: `static inline` / `LOFT_HOT_INLINE` when `D` is hot, `static`
/// otherwise; any other text, a marker of a non-candidate included, is copied unchanged.  ONE
/// pass over the text: the unit of a large program is a hundred megabytes, and a pass per
/// candidate made this the C writer's largest cost (@PLN229).
fn resolve_hot_markers(
    text: &str,
    cands: &std::collections::BTreeSet<u32>,
    hot: &std::collections::BTreeSet<u32>,
) -> String {
    const LEAD: &str = "static /*loft_hot";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(LEAD) {
        out.push_str(&rest[..at]);
        let after = &rest[at + LEAD.len()..];
        let (tail, body) = if let Some(t) = after.strip_prefix(':') {
            (t, false)
        } else if let Some(t) = after.strip_prefix("_body:") {
            (t, true)
        } else {
            ("", false)
        };
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        let resolved = tail[digits..]
            .starts_with("*/")
            .then(|| tail[..digits].parse::<u32>().ok())
            .flatten()
            .filter(|d| {
                // the exact spelling the writer gives `D` (`format!("{d}")`): no leading zero
                digits > 0 && (digits == 1 || !tail.starts_with('0')) && cands.contains(d)
            })
            .map(|d| match (hot.contains(&d), body) {
                (true, false) => "static inline",
                (true, true) => "LOFT_HOT_INLINE",
                (false, _) => "static",
            });
        if let Some(to) = resolved {
            out.push_str(to);
            let used = rest.len() - tail.len() + digits + 2;
            rest = &rest[used..];
        } else {
            out.push_str(LEAD);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn small_function(statements: usize) -> bool {
    statements <= 12
        && !crate::env_once!(std::env::var("LOFT_NO_INLINE_HINT").is_ok_and(|v| v != "0"))
}

/// `@FR-R-Inline`'s twin clause, the helper half: a plain function of this size or less that a
/// hinted twin or a twin's caller calls is hinted with it; decided once the twins are written.
fn hot_helper_size(key: &crate::twins::TwinKey, statements: usize) -> bool {
    key.is_plain()
        && statements <= 80
        && !crate::env_once!(std::env::var("LOFT_NO_INLINE_TWIN").is_ok_and(|v| v != "0"))
        && !crate::env_once!(std::env::var("LOFT_NO_INLINE_HINT").is_ok_and(|v| v != "0"))
}

/// `@FR-R-Inline`'s twin clause: an `__inv` twin exists only because a loop holds its inputs
/// for the call, so every call of it is hot; up to this size it is hinted inline whatever the
/// twelve-statement bound says.
fn hot_twin(key: &crate::twins::TwinKey, statements: usize) -> bool {
    key.has(crate::twins::Assumption::Inputs)
        && statements <= 64
        && !crate::env_once!(std::env::var("LOFT_NO_INLINE_TWIN").is_ok_and(|v| v != "0"))
        && !crate::env_once!(std::env::var("LOFT_NO_INLINE_HINT").is_ok_and(|v| v != "0"))
}

/// The prototype a unit declares for a function whose head is `sig`: its parameters named by
/// their place (`a<i>`), the context `cx` as it is.  A body names its parameters after its own
/// variables, whose numbers depend on the body; a prototype names nothing of the body, so a
/// unit that calls a function of another file declares it the same way whatever that file's
/// bodies hold, as a function placed from its header is declared (@PLN249 B8).
fn proto_of(sig: &str) -> String {
    let (Some(open), Some(close)) = (sig.find('('), sig.rfind(')')) else {
        return sig.to_string();
    };
    let params: Vec<String> = sig[open + 1..close]
        .split(", ")
        .enumerate()
        .map(|(i, p)| {
            if p == "loft_cx *cx" || p == "void" || p.is_empty() {
                return p.to_string();
            }
            match p.rfind([' ', '*']) {
                Some(at) => format!("{}a{i}", &p[..=at]),
                None => p.to_string(),
            }
        })
        .collect();
    format!("{}{}{}", &sig[..=open], params.join(", "), &sig[close..])
}

/// The prototype of `d`, a function placed from its file's header (@PLN249): what [`function`]
/// declares for its plain form, read off the declaration alone.  Its parameters are named by
/// their place in the declaration, as the header names them, never by the body's variables.
/// Only an OPEN program places a file (`Data::open_world`): a closed one rewrites signatures
/// from the bodies (`@FR-R-ValueRecord`), which a header does not carry.
fn placed_prototype(cx: &Cx, d: u32, places: u64) -> Result<String, String> {
    let data = cx.data;
    let def = data.def(d);
    if !(data.open_world || cx.open) {
        return Err("a function placed from its header, in a program closed for rewrites".into());
    }
    let ret = cx
        .return_ctype(d, places)
        .ok_or_else(|| format!("returns {}", type_word(def.returned())))?;
    let mut params = vec!["loft_cx *cx".to_string()];
    // A tuple the function only reads arrives by pointer, as its own unit declares it
    // (`Cx::vr_ptr_params`, from the header's fact).
    let vr_ptr = cx.vr_ptr_params(d);
    for (i, attr) in def.attributes().iter().enumerate() {
        let name = body::param_name(
            &attr.name,
            u16::try_from(i).map_err(|_| "a parameter out of range")?,
        );
        let (tp, by_ref) = match attr.typedef.base() {
            Type::RefVar(inner) => (&**inner, true),
            tp => (tp, false),
        };
        let c = cx
            .ctype(tp)
            .filter(|c| *c != CType::Void)
            .ok_or_else(|| format!("parameter of type {}", type_word(tp)))?;
        params.push(if places & (1 << i.min(63)) != 0 {
            format!("loft_ref {name}")
        } else if by_ref {
            format!("{} *{name}", held(cx, c))
        } else if vr_ptr.contains(&i) {
            format!("const {} *{name}", passed(cx, c))
        } else {
            format!("{} {name}", passed(cx, c))
        });
    }
    let name = spell_twin(data, &crate::twins::TwinKey::from_places(d, places));
    Ok(format!(
        "static {} {name}({})",
        held(cx, ret),
        params.join(", ")
    ))
}

/// The signature and the body of `key`.
#[expect(clippy::too_many_lines)]
fn function(cx: &Cx, key: &crate::twins::TwinKey) -> Result<(String, String), String> {
    use crate::twins::Assumption;
    let d = key.of;
    let data = cx.data;
    // Writing the body changes no body, so the ownership oracle's whole-function walk is done
    // once for it, not once per question the writer asks — as the bytecode and Rust writers do.
    let _defs_memo = crate::use_analysis::defs_memo_scope(data, d);
    let places = key.assume.place_mask();
    let def = data.def(d);
    let def_body = data.body(d);
    // `LOFT_C_REFUSE=<fn>`: the writer refuses the function of that name, so the native→
    // interpreter fallback's guards hold a refusal that a growing backend cannot take away
    // (NATIVE.md § Native→interpreter fallback).
    if crate::env_once!(@value Option<String>, std::env::var("LOFT_C_REFUSE").ok())
        .as_deref()
        .is_some_and(|f| f == def.original_name())
    {
        return Err("refused on request (LOFT_C_REFUSE)".into());
    }
    // A `#c` binding (@PLN24): the C function itself, called by its declared signature — a
    // `#c_twin` too, whose body the C backend's definitions do not hold.
    if def.is_c_binding(def_body) {
        return c_binding(cx, d);
    }
    // A `#native` function of a library the program does not load: the interpreter's stub
    // (`compile.rs`) answers every call with this panic.
    let unloaded = is_bodyless_native(cx.data, d);
    if def_body.code() == &Value::Null && !unloaded {
        return Err(format!("native {}", def.original_name()));
    }
    // `@FR-R-ValueRecord` — an admitted function returns its record's fields as a struct.
    let vr = cx.value_records();
    let vr_key = vr.fns.get(&d).copied();
    let ret = match vr_key {
        Some(key) => cx
            .vr_ctype(key)
            .ok_or("a value record without its layout")?,
        None => cx
            .return_ctype(d, places)
            .ok_or_else(|| format!("returns {}", type_word(def.returned())))?,
    };
    if unloaded {
        // A page supplies a library's natives as host imports (@PLN203 C6).
        // (The kernel's natives are not among them: the runtime has them in a page too.)
        if cx.browser
            && !in_binary_native(def.native()).is_some_and(|r| r.starts_with("loft_kernel_"))
            && let Some(imp) =
                crate::host_imports::host_import(cx.data, d, &std::iter::once(d).collect())
        {
            return browser_import_native(cx, d, ret, &imp);
        }
        // The web library's natives are loft's own in a page too (`loft_web_page.h`, the C
        // twin of `web_browser.rs`), over the `loft_web` imports the page script provides.
        if cx.browser
            && let Some(runtime) = page_web_native(def.native())
        {
            return forwarded_native(cx, d, ret, runtime);
        }
        // …and a library native it has no import for cannot be called from a page: refused at
        // build, as the Rust writer refuses it (`compile_error!` naming the function).
        if cx.browser && cx.data.native_symbol_crates.contains_key(def.native()) {
            return Err(format!(
                "native {} (`#native \"{}\"` has no browser host import, so it cannot be \
                 called from a page; avoid it on the browser target)",
                def.original_name(),
                def.native()
            ));
        }
        if let Some(runtime) = in_binary_native(def.native()) {
            return forwarded_native(cx, d, ret, runtime);
        }
        if let Some((pkg_dir, lib)) = prebuilt_library(cx.data, def.native()) {
            return library_native(cx, d, ret, &pkg_dir, &lib);
        }
        if let Some(why) = native_refusal(cx.data, d) {
            return Err(why);
        }
        return unloaded_native(cx, d, ret);
    }
    // `@FR-R-Apart` instance 2: an `__apv` twin answers its value through `loft_apo` and takes
    // no return buffer; its record parameters arrive as values.
    let apv = if key.has(Assumption::ApartValue) {
        let plan = cx.ap2_plan();
        let rec = *plan
            .twins
            .get(&d)
            .ok_or("an __apv twin of a function the plan has no twin for")?;
        let roles = plan.twin_roles.get(&d).cloned().unwrap_or_default();
        Some((rec, roles, def.hidden_return_buffer_attr()))
    } else {
        None
    };
    let ret = if apv.is_some() { CType::Void } else { ret };
    // `@FR-R-Destination` — a `__d` twin answers its scalar fields as a tuple.
    let ret = if key.has(Assumption::Destination(0)) {
        let shape = cx
            .dest_shape(d)
            .ok_or("a __d twin of a function with no destination shape")?;
        CType::Tuple(cx.tuple_id(shape.scalars.iter().map(dest_scalar_ctype).collect()))
    } else {
        ret
    };
    let vars = def_body.variables();
    // The parameters are the argument variables, in number order: `ref_return` can promote a
    // local into the return buffer's place, so parameter i is not always variable i.
    let args = vars.arguments();
    if args.len() != def.attributes().len() {
        return Err("parameters that do not match their arguments".into());
    }
    let mut shapes = variable_shapes(cx, vars, def_body.code(), &args, data.body_width32(d))?;
    if key.is_plain() {
        trace_shapes(cx, d, &shapes);
        trace_counters(cx, d);
        body::trace_texts(cx, d);
        // `LOFT_TRACE_WRITES=1` — may a call of this function write a store (`call_keeps_stores`,
        // negated)?  A layer of the loft-written generator's comparison.
        if crate::env_once!(std::env::var("LOFT_TRACE_WRITES").is_ok_and(|v| v != "0")) {
            eprintln!(
                "[writes]\t{}\t{}",
                def.name(),
                u8::from(!cx.call_keeps_stores(d))
            );
        }
    }
    let dropped = vr_shapes(cx, d, vr_key, &mut shapes);
    // `@FR-R-Apart` instance 4: an `__apr` twin takes its apart parameter as the field buffers.
    let apr_at = if key.has(Assumption::Apart) {
        Some(
            cx.apr_plan()
                .twins
                .get(&d)
                .ok_or("an __apr twin of a function the plan has no twin for")?
                .1,
        )
    } else {
        None
    };
    let vr_ptr = cx.vr_ptr_params(d);
    // Each parameter's declaration by variable, for a `parallel` arm that reads one.
    let mut param_decls = std::collections::HashMap::new();
    let params: Vec<String> = args
        .iter()
        .enumerate()
        .filter(|(i, _)| dropped != Some(*i))
        .filter(|(i, _)| apv.as_ref().is_none_or(|(_, _, rb)| *rb != Some(*i)))
        .map(|(i, &a)| {
            let c = shapes[a as usize];
            let name = body::var_name(cx, d, a);
            let apv_rec = apv.as_ref().and_then(|(_, roles, _)| roles.apart.get(&a));
            let decl = if let Some(t) = apv_rec.and_then(|r| cx.ap2_ctype(*r)) {
                format!("const {t} *loft_avp{a}")
            } else if apr_at == Some(i) {
                "loft_text *loft_aprp".to_string()
            } else if key.assume.has_place(i) || vars.is_store_text_link(a) {
                format!("loft_ref {name}")
            } else if matches!(vars.tp(a).base(), Type::RefVar(_)) {
                format!("{} *{name}", held(cx, c))
            } else if vr_ptr.contains(&i) {
                format!("const {} *{name}", passed(cx, c))
            } else {
                format!("{} {name}", passed(cx, c))
            };
            param_decls.insert(a, decl.clone());
            decl
        })
        .collect();
    // An `__inv` twin takes the header of each vector it indexes from its caller, which holds
    // them; its body serves those vectors' accesses from them as a loop's held headers.
    let mut params = params;
    // `@FR-R-AppendTwin`'s window clause: the caller's push window over the buffer.
    if key.has(Assumption::AppendBuf) && cx.ap_window(d).is_some() {
        params.push("loft_win *loft_apw".to_string());
    }
    if let Some((rec, _, _)) = &apv {
        let t = cx.ap2_ctype(*rec).ok_or("an __apv twin of no apart type")?;
        params.push(format!("{t} *loft_apo"));
    }
    let has_inv = key.has(Assumption::Inputs);
    let (mut inputs, scalar_inputs) = inv_inputs(cx, d, has_inv, &mut params)?;
    // A `__kh` twin: the caller's header for its vector parameter, by pointer — held, with its
    // base, and derived again through the pointer after each growth (`kept`).
    let kept = key.has(Assumption::Kept);
    if kept {
        let k = crate::opt::apart::kept_growth_param(data, d)
            .ok_or("a __kh twin of a function that keeps no header")?;
        params.push("loft_vh *khp".to_string());
        inputs.push((
            (
                u16::try_from(k).map_err(|_| "a parameter out of range")?,
                Vec::new(),
            ),
            "(*khp)".to_string(),
            true,
        ));
    }
    // `@PLN226`: the store context comes first in every function the unit writes.
    let params = std::iter::once("loft_cx *cx".to_string())
        .chain(params)
        .collect::<Vec<_>>()
        .join(", ");
    let name = spell_twin(data, key);
    let sig = format!("static {} {name}({params})", held(cx, ret));
    // `LOFT_REWRITE_CENSUS_FN`: this body's admissions under its own name, phase `c`, so they
    // line up with the native writer's per function.
    let _census_body = crate::rewrite_census::InBody::enter("c", def.name());
    if let Type::Iterator(elem, ..) = def.returned().base() {
        if !key.is_plain() {
            return Err("a generator handed a store place for a & parameter".into());
        }
        // A tuple rides the frame as a struct copy, a move; a yield copies its texts into the
        // consumer's value (`gen_yield`), and a record it holds is handed over (`(G-Own)`).
        let elem = cx
            .ctype(elem)
            .filter(|c| *c != CType::Void)
            .ok_or_else(|| format!("a generator of {}", type_word(elem)))?;
        let (body, parts) = body::FnWriter::new(cx, d, shapes, CType::Void)
            .yielding(elem)
            .write_gen()?;
        cx.gen_decls.borrow_mut().push_str(&parts.decls);
        cx.gen_bodies.borrow_mut().push_str(&parts.bodies);
        return Ok((sig, body));
    }
    // `@FR-R-Transient`: a plain function with a root site is written with it first, and again
    // without it when the writer declines it.
    // A root of `@FR-R-DecodeView` keeps its decoded values in the store, where their span
    // words are: it takes no transient site.
    let has_dv = key.has(Assumption::DecodeView);
    let dv_root = !has_dv && cx.dv_plan().roots.contains_key(&d);
    let site =
        if key.is_plain() && inputs.is_empty() && scalar_inputs.is_empty() && !kept && !dv_root {
            body::transient::site_plan(cx, d)
        } else {
            None
        };
    let tried = site.and_then(|tf| {
        let mut s = shapes.clone();
        tf.shape(&mut s);
        match cx.trace_attempt(|| {
            body::FnWriter::new(cx, d, s, ret)
                .param_decls(param_decls.clone())
                .places(places)
                .transient(tf)
                .decode_view(has_dv)
                .write()
        }) {
            Ok(b) => {
                // @decline-owed: a producer whose transient twin cannot be written; and WHICH
                //   use of the value no transient arm answers — a field set or append that
                //   would store it, a keyed insert, an escaping return, a computed offset, a
                //   choice between two transient values: the writer's errors are built text,
                //   counted under one test.  The roots' tests report
                crate::rewrite_census::fired("R-Transient", 1);
                Some(b)
            }
            Err(why) => {
                body::transient::declined(cx, d, &why);
                None
            }
        }
    });
    // `@FR-R-Cold`'s loft clause: the ordinary body only — a twin's carries what its call site
    // set up.
    let cold = key.is_plain() && inputs.is_empty() && scalar_inputs.is_empty() && !kept;
    let ordinary = |cold: bool, shapes: Vec<CType>, inputs, scalar_inputs| {
        body::FnWriter::new(cx, d, shapes, ret)
            .param_decls(param_decls.clone())
            .cold_exits(cold)
            .places(places)
            .inputs(inputs)
            .scalar_inputs(scalar_inputs)
            .kept_growth(kept)
            .nn_seed(key.assume.non_sentinel_params())
            .ranged(key.has(Assumption::Interval), has_inv)
            .nokeep(key.has(Assumption::NoKeep))?
            .apart(key.has(Assumption::Apart))
            .apart_value(key.has(Assumption::ApartValue))
            .append_twin(key.has(Assumption::AppendBuf))
            .destination(key.has(Assumption::Destination(0)))
            .version_fast(key.has(Assumption::Fast))?
            .decode_view(has_dv)
            .write()
    };
    // `@FR-R-DecodeView`'s structure clause: a root whose chain holds every decoded value as a
    // position is written in its positional form, under its own name; one this writer cannot
    // write keeps the form it had.
    let tried = match tried {
        None if key.is_plain() && cx.ps_plan().roots.contains(&d) => {
            let mut s = shapes.clone();
            body::decode_structure::consumer_shapes(cx, d, &mut s);
            match cx.trace_attempt(|| {
                body::FnWriter::new(cx, d, s, ret)
                    .param_decls(param_decls.clone())
                    .places(places)
                    .structure(Some(body::decode_structure::PsMode::Consumer(d)))
                    .decode_view(false)
                    .write()
            }) {
                Ok(b) => Some(b),
                Err(why) => {
                    body::decode_structure::declined(cx, d, &why);
                    None
                }
            }
        }
        t => t,
    };
    let body = match tried {
        Some(b) => b,
        // `@FR-R-Cold`'s loft clause refused its own plan: the function as written.
        None if cold => {
            match cx.trace_attempt(|| ordinary(true, shapes.clone(), Vec::new(), Vec::new())) {
                Err(e) if e == body::cold::COLD_ESCAPED => {
                    if crate::env_once!(std::env::var("LOFT_TRACE_COLD").is_ok_and(|v| v != "0")) {
                        eprintln!(
                            "[cold] {}\t-\t-\twritten again in place: {e}",
                            cx.data.def(d).name()
                        );
                    }
                    ordinary(false, shapes, inputs, scalar_inputs)?
                }
                r => r?,
            }
        }
        None => ordinary(false, shapes, inputs, scalar_inputs)?,
    };
    let (body, statements) = body;
    let body = tabulated(cx, d, ret, &params, body);
    // `@FR-R-Inline`: a small function is declared `inline`, its frame wrapper with it.
    // A `__rg` twin is its base's body with plainer operators: it is hinted as its base is.
    let base_key = key.without(Assumption::Interval);
    let inline = small_function(statements) || hot_twin(&base_key, statements);
    crate::rewrite_census::fired("R-Inline", usize::from(inline));
    let helper = !inline && hot_helper_size(&base_key, statements);
    let storage = if inline {
        "static inline".to_string()
    } else if helper {
        cx.hot_candidates.borrow_mut().insert(d);
        format!("static /*loft_hot:{d}*/")
    } else {
        "static".to_string()
    };
    if crate::env_once!(std::env::var("LOFT_TRACE_INLINE").is_ok_and(|v| v != "0")) {
        let verdict = if inline {
            "inline"
        } else if helper {
            "inline if a twin reaches it"
        } else {
            "out of line"
        };
        eprintln!("[inline] {name}: {statements} statements, {verdict}");
    }
    let sig = sig.replacen("static", &storage, 1);
    // Every function keeps its frame: the pushes are macros that a build without the call
    // chain (`LOFT_CALL_CHAIN`, `LOFT_FRAMES`) compiles to nothing, the wrapper then a call
    // the compiler folds into its caller.
    // `@FR-R-DecodeView`: a root names its frame for the length of its call.
    let dv_frame = cx
        .dv_plan()
        .roots
        .get(&d)
        .filter(|_| !has_dv)
        .map(|&b| body::var_name(cx, d, b));
    Ok((
        sig,
        framed(
            cx,
            d,
            &name,
            &params,
            ret,
            &body,
            &storage,
            dv_frame.as_deref(),
        ),
    ))
}

/// The shape an `__inv` twin takes a scalar input in (`@FR-R-Inputs`' scalar clause): the
/// getter's result, for the kinds a loop holds a record scalar in; `None` for any other, which
/// the twin reads from its record as before.  Asked by the twin's signature and by its call
/// site alike, so the two cannot disagree on which inputs cross.
pub(crate) fn twin_scalar_shape(cx: &Cx, getter: &Value) -> Option<CType> {
    let Value::Call(g, _) = getter.unspan() else {
        return None;
    };
    let c = cx.ctype(cx.data.def(*g).returned())?;
    matches!(
        c,
        CType::Int | CType::Float | CType::Single | CType::Bool | CType::Enum | CType::Char
    )
    .then_some(c)
}

/// An `__inv` twin's inputs, appended to `params` — first each record scalar it reads
/// (`is{k}`, rustc's `__is_k`), then each header (`hi{k}`) — and the frames its body serves
/// them from: the scalars as a loop's held scalars, the headers as its held headers.  None when
/// `has_inv` is false.
#[allow(clippy::type_complexity)]
fn inv_inputs(
    cx: &Cx,
    d: u32,
    has_inv: bool,
    params: &mut Vec<String>,
) -> Result<
    (
        Vec<(crate::opt::writes::PathKey, String, bool)>,
        Vec<(crate::opt::hoist::ScalarKey, String, CType)>,
    ),
    String,
> {
    let mut inputs = Vec::new();
    let mut scalars = Vec::new();
    if has_inv {
        let fi = cx
            .callee_inputs(d)
            .ok_or("an __inv twin of a function with no inputs")?;
        for (k, (p, fld, getter)) in fi.scalars.iter().enumerate() {
            if let Some(c) = twin_scalar_shape(cx, getter) {
                params.push(format!("{} is{k}", held(cx, c)));
                scalars.push(((*p, *fld), format!("is{k}"), c));
            }
        }
        for (k, (p, offs, _)) in fi.headers.iter().enumerate() {
            params.push(format!("loft_vh hi{k}"));
            inputs.push(((*p, offs.clone()), format!("hi{k}"), true));
        }
        if inputs.is_empty() && scalars.is_empty() {
            return Err("an __inv twin of a function with no inputs".into());
        }
    }
    Ok((inputs, scalars))
}

/// `@FR-R-ValueLocal` — `d`'s value locals (the tuple parameters among them) take their struct
/// shapes, and an admitted function's return buffer is no parameter: answers the attribute
/// the signature drops.
fn vr_shapes(cx: &Cx, d: u32, vr_key: Option<u16>, shapes: &mut [CType]) -> Option<usize> {
    let n = value_local_shapes(cx, d, shapes);
    crate::rewrite_census::fired("R-ValueLocal", n);
    vr_key.and_then(|_| crate::opt::attrs::ret_buffer_attr(cx.data.def(d)))
}

/// `d`'s value locals — its tuple and value-record parameters among them — given their struct
/// shapes: the shapes every body of `d` is written with, a twin's too.  Answers how many.
pub(crate) fn value_local_shapes(cx: &Cx, d: u32, shapes: &mut [CType]) -> usize {
    // In variable order: `vr_ctype` numbers a tuple type the first time it is asked.
    let mut locals: Vec<(u16, u16)> = cx.vr_locals(d).into_iter().collect();
    locals.sort_unstable();
    let n = locals.len();
    for (v, key) in locals {
        if let Some(c) = cx.vr_ctype(key)
            && (v as usize) < shapes.len()
        {
            shapes[v as usize] = c;
        }
    }
    n
}

/// A `#c` binding (`c_signature`, `c_call`): a wrapper declaring the callee by the author's own
/// signature text — so it agrees with a system header that declares it too — and calling it with
/// each scalar cast to its declared C type and each text as a NUL-terminated copy; an integer
/// result widened to 64 bits by its signedness, a floating one as is.  A vector argument is not
/// carried yet.
#[expect(
    clippy::too_many_lines,
    reason = "one wrapper: the callee's declaration in both link forms, each argument's cast, the result's read"
)]
fn c_binding(cx: &Cx, d: u32) -> Result<(String, String), String> {
    use crate::c_signature::{self as cs, CArg};
    let data = cx.data;
    let def = data.def(d);
    let sig = cs::of(data, d, cs::CTarget::host())
        .ok_or("a C binding without a signature")?
        .map_err(|e| format!("a C binding whose signature does not parse: {e}"))?;
    // PACKAGES_C_BINDING.md § The wasm and browser targets: on wasm only a
    // package's `[c] shim` is compiled into the module; any other `#c` call is refused by name
    // — the sentence the Rust writer gives.  A symbol the WASI libc happens to export would
    // otherwise link and trap, and an absent one fail at the link naming no package.
    if cx.wasm {
        let owner = data.c_owner_pkg(def.position().file.as_str());
        let shim = owner.is_some_and(|pkg| {
            data.c_libraries
                .iter()
                .any(|l| l.pkg_dir == pkg && !l.shim.is_empty())
        });
        if !shim {
            let name = def.name().strip_prefix("n_").unwrap_or(def.name());
            let (which, flag) = if cx.browser {
                ("browser", "--html")
            } else {
                ("wasm (wasip2)", "--native-wasm")
            };
            let from = owner.map_or_else(String::new, |pkg| {
                format!(" (package `{}`)", crate::file_access::name_of(pkg))
            });
            return Err(format!(
                "{CONTRACT}`{name}` is bound to the C symbol '{}' with #c{from}, and the {which} \
                 target has no C ABI to reach it — a wasm module cannot open a shared library.  \
                 Give the library a wasm implementation (a `[c] shim`), host it out of process, \
                 or drop the {flag} claim",
                sig.symbol
            ));
        }
    }
    let params: Vec<Type> = def.attributes().iter().map(|a| a.typedef.clone()).collect();
    let plan = cs::plan_for(&params, &sig, cx.c_twins.contains(&d))
        .map_err(|_| "a C binding whose arguments do not fit")?;
    // The author's spelling: `<ret>(<param>, …)`.
    let text = def.c_sig.trim();
    let open = text
        .find('(')
        .ok_or("a C signature without its parameters")?;
    let ret_text = text[..open].trim();
    let inner = text[open + 1..].trim_end().trim_end_matches(')').trim();
    let c_params: Vec<&str> = if inner.is_empty() || inner == "void" {
        Vec::new()
    } else {
        inner.split(',').map(str::trim).collect()
    };
    let ret = cx
        .ctype(def.returned())
        .ok_or_else(|| format!("returns {}", type_word(def.returned())))?;
    let mut decl_params = Vec::new();
    let mut body = String::new();
    let mut args = Vec::new();
    let mut frees = Vec::new();
    for (i, (arg, tp)) in plan.iter().zip(&params).enumerate() {
        let c = cx
            .ctype(tp)
            .filter(|c| *c != CType::Void)
            .ok_or_else(|| format!("parameter of type {}", type_word(tp)))?;
        decl_params.push(format!("{} a{i}", passed(cx, c)));
        let ct = c_params.get(args.len()).copied().unwrap_or("int");
        match arg {
            CArg::Scalar => args.push(format!("({ct}) a{i}")),
            CArg::TextPointer => {
                // Up to 512 bytes in the call's frame (plans/244 C1, `loft_cstr_in`).
                let _ = writeln!(
                    body,
                    "    char r{i}[512];\n    char *s{i} = loft_cstr_in(cx, a{i}, r{i}, sizeof r{i});"
                );
                args.push(format!("s{i}"));
                frees.push(format!("    loft_cstr_end(cx, s{i}, r{i}, a{i});"));
            }
            // A vector crosses as its element pointer, and a count where the C signature has
            // one (@C107), exactly as the interpreter's `c_call` hands them.
            CArg::VectorPtr | CArg::VectorPtrCount => {
                args.push(format!("({ct}) loft_cvec_ptr(cx, a{i})"));
                if *arg == CArg::VectorPtrCount {
                    let cn = c_params.get(args.len()).copied().unwrap_or("int64_t");
                    args.push(format!("({cn}) loft_vec_len(cx, a{i})"));
                }
            }
        }
    }
    let params_text = if c_params.is_empty() {
        "void".to_string()
    } else {
        c_params.join(", ")
    };
    // A symbol of a package with `[c] optional-libs` is resolved when first called, through
    // the program and then the package's optional libraries (`loft_c_lazy_sym`):
    // a `#c` declaration does not name its library, so the whole package goes this way.
    let file = def.position().file.to_string();
    let (decl, call) = if data.c_symbol_is_lazy(&file) {
        let pkg = data.c_owner_pkg(&file).unwrap_or_default();
        (
            format!(
                "    static void *loft_cfs = 0;\n    \
                 {ret_text} (*loft_cfp)({params_text});\n    \
                 void *loft_p;\n    \
                 LOFT_PUB_GET(loft_cfs, loft_p);\n    \
                 if (!loft_p) {{ loft_p = loft_c_lazy_sym(cx, {}, {}); LOFT_PUB_SET(loft_cfs, loft_p); }}\n    \
                 memcpy(&loft_cfp, &loft_p, sizeof loft_p);\n    \
                 if (!loft_cfp) loft_c_missing_symbol(cx, {});",
                body::c_string(&sig.symbol),
                told_package(pkg),
                body::c_string(&sig.symbol)
            ),
            format!("loft_cfp({})", args.join(", ")),
        )
    } else if let Some(when) = bound_by(data, &file) {
        // A library a shipped program opens at start is not linked, so its symbol is
        // found once, in the program and then in that library; an ordinary build calls it.
        (
            format!(
                "#if defined({when})\n    \
                 static void *loft_cfs = 0;\n    \
                 {ret_text} (*loft_cfp)({params_text});\n    \
                 void *loft_p;\n    \
                 LOFT_PUB_GET(loft_cfs, loft_p);\n    \
                 if (!loft_p) {{ loft_p = loft_c_bound_sym(cx, {sym}); LOFT_PUB_SET(loft_cfs, loft_p); }}\n    \
                 memcpy(&loft_cfp, &loft_p, sizeof loft_p);\n    \
                 if (!loft_cfp) loft_c_missing_symbol(cx, {sym});\n\
                 #else\n    \
                 extern {ret_text} ({})({params_text});\n    \
                 {ret_text} (*const loft_cfp)({params_text}) = ({});\n\
                 #endif",
                sig.symbol,
                sig.symbol,
                sym = body::c_string(&sig.symbol),
            ),
            format!("loft_cfp({})", args.join(", ")),
        )
    } else {
        // The name in parentheses: a C library may also define it as a function-like macro
        // (macOS's fortified `<string.h>` does for `memcpy`), and a parenthesised name is
        // never expanded, so the prototype and the call name the function itself.
        (
            format!("    extern {ret_text} ({})({params_text});", sig.symbol),
            format!("({})({})", sig.symbol, args.join(", ")),
        )
    };
    let mut out = format!("{decl}\n{body}");
    c_binding_result(cx, &mut out, &sig.ret, ret, &call, &frees);
    // `@FR-R-Inline`: the wrapper is one call, so it goes into its caller whatever the
    // caller's size — out of line it doubles the call a binding stands for.
    let sig_c = format!(
        "LOFT_HOT_INLINE {} {}({})",
        held(cx, ret),
        c_name(data, d),
        cx_params(&decl_params)
    );
    Ok((sig_c, out))
}

/// The macro under which a `#c` symbol declared in `file` is found at run time rather than
/// linked: `LOFT_BIND_LIBS` when its package ships a library of its own (a shipped program opens
/// that at start), `LOFT_BIND_SHIMS` when it has only a `[c] shim` (opened at start only by a
/// `--dynamic` build).  None for a package with neither — its symbols are the system's.
fn bound_by(data: &Data, file: &str) -> Option<&'static str> {
    let pkg = data.c_owner_pkg(file)?;
    let shipped = data.shipped_c_libraries();
    let own = shipped.iter().filter(|(l, _)| l.pkg_dir == pkg);
    let mut shim = false;
    for (l, _) in own {
        if l.shim.is_empty() {
            return Some("LOFT_BIND_LIBS");
        }
        shim = true;
    }
    shim.then_some("LOFT_BIND_SHIMS")
}

/// The call of a `#c` binding and its result: an integer widened to 64 bits by its signedness, a
/// floating one as is, each text argument's copy freed after the call.
fn c_binding_result(
    cx: &Cx,
    out: &mut String,
    c_ret: &crate::c_signature::CType,
    ret: CType,
    call: &str,
    frees: &[String],
) {
    use crate::c_signature as cs;
    match (c_ret, ret) {
        (cs::CType::Void, _) | (_, CType::Void) => {
            let _ = writeln!(out, "    {call};");
            for f in frees {
                let _ = writeln!(out, "{f}");
            }
            if ret != CType::Void {
                let _ = writeln!(
                    out,
                    "    {{ {} r = {}; return r; }}",
                    held(cx, ret),
                    cx.initial(ret)
                );
            }
        }
        // A `char *` return is copied up to its NUL, NULL the null text (`c_call`).
        (cs::CType::Pointer { .. }, CType::Text) => {
            let _ = writeln!(out, "    loft_text r = loft_text_from_cstr(cx, {call});");
            for f in frees {
                let _ = writeln!(out, "{f}");
            }
            out.push_str("    return r;\n");
        }
        (r, c) => {
            let widened = match r {
                cs::CType::Int { signed: false, .. } => format!("(int64_t) (uint64_t) {call}"),
                cs::CType::Int { .. } => format!("(int64_t) {call}"),
                // A handle: the pointer's value as an integer.
                cs::CType::Pointer { .. } => format!("(int64_t) (intptr_t) {call}"),
                _ => format!("(double) {call}"),
            };
            let value = match c {
                CType::Float => format!("(double) ({widened})"),
                CType::Single => format!("(float) ({widened})"),
                CType::Bool => format!("(uint8_t) (({widened}) != 0)"),
                _ => format!("(int64_t) ({widened})"),
            };
            let _ = writeln!(out, "    {} r = {value};", held(cx, c));
            for f in frees {
                let _ = writeln!(out, "{f}");
            }
            out.push_str("    return r;\n");
        }
    }
}

/// The page's C twin of a web-library native (`loft_web_page.h`).
fn page_web_native(native: &str) -> Option<&'static str> {
    Some(match native {
        "n_http_do" => "loft_wp_http_do",
        "n_http_body" => "loft_wp_http_body",
        "n_http_headers" => "loft_wp_http_headers",
        "n_http_head_size" => "loft_wp_http_head_size",
        "n_ws_connect" => "loft_wp_ws_connect",
        "n_ws_client_send" => "loft_wp_ws_client_send",
        "n_ws_client_send_binary" => "loft_wp_ws_client_send_binary",
        "n_ws_client_recv" => "loft_wp_ws_client_recv",
        "n_ws_client_message" => "loft_wp_ws_client_message",
        "n_ws_client_opcode" => "loft_wp_ws_client_opcode",
        "n_ws_client_close" => "loft_wp_ws_client_close",
        "n_sleep_ms" => "loft_wp_sleep_ms",
        "n_frame_yield" => "loft_wp_frame_yield",
        "n_pack_reset" => "loft_wp_pack_reset",
        "n_pack_u8" => "loft_wp_pack_u8",
        "n_pack_u16_le" => "loft_wp_pack_u16_le",
        "n_pack_u32_le" => "loft_wp_pack_u32_le",
        "n_pack_take" => "loft_wp_pack_take",
        "n_byte_at" => "loft_wp_byte_at",
        "n_ws_group_clear" => "loft_wp_ws_group_clear",
        "n_ws_group_add" => "loft_wp_ws_group_add",
        "n_ws_group_poll" => "loft_wp_ws_group_poll",
        _ => return None,
    })
}

/// Where the runtime ends in a unit and the written code starts: the close of the pragma region
/// that keeps the runtime's uncalled helpers quiet.
///
/// Behind it, since a pragma ahead of it ends with the region: a `#c` binding states its
/// function's prototype, as ISO C allows beside the system header's own.  The Windows headers mark
/// theirs `dllimport`; GCC then warns that the second one is without the mark (`-Wattributes`),
/// and calls the function through its import stub, which is right.
const RUNTIME_END: &str = "\n#if defined(__GNUC__) && !defined(LOFT_LINT_RUNTIME_UNUSED)\n#pragma GCC diagnostic pop\n#endif\n#if defined(_WIN32) && defined(__GNUC__) && !defined(__clang__)\n#pragma GCC diagnostic ignored \"-Wattributes\"\n#endif\n";

/// What a unit holds of the program itself: all of it behind the runtime's own text.
#[must_use]
pub fn written_for_program(unit: &str) -> &str {
    unit.find(RUNTIME_END)
        .map_or(unit, |at| &unit[at + RUNTIME_END.len()..])
}

/// The runtime function behind a native of an `in_binary` library — one whose natives live in
/// loft's own binary (`[native] in_binary = true`, `native.rs`' table): the C runtime carries
/// each one the C programs reach.
fn in_binary_native(native: &str) -> Option<&'static str> {
    match native {
        "n_process_run" => Some("loft_process_run"),
        // web's byte builder and reader (`src/web_bytes.rs`): the context's buffer in the
        // binary, so a byte costs a store where the component call cost a crossing.
        "n_pack_reset" => Some("loft_pack_reset"),
        "n_pack_u8" => Some("loft_pack_u8"),
        "n_pack_u16_le" => Some("loft_pack_u16_le"),
        "n_pack_u32_le" => Some("loft_pack_u32_le"),
        "n_pack_take" => Some("loft_pack_take"),
        "n_byte_at" => Some("loft_web_byte_at"),
        "n_git_query" => Some("loft_git_query"),
        // `lib/engine_host`'s kernel (`loft_engine.h`), its build swap and background rebuild
        // included.  A `swap_world` call whose world type is known is written at its call site
        // (`swap_world_call`); this forwarded one has no layout and restores no image.
        "n_swap_world" => Some("loft_swap_world_untyped"),
        "n_swap_start" => Some("loft_swap_start"),
        "n_rebuild_start" => Some("loft_rebuild_start"),
        "n_rebuild_status" => Some("loft_rebuild_status"),
        "n_kernel_rebuild_artifact" => Some("loft_kernel_rebuild_artifact"),
        "n_kernel_listen" => Some("loft_kernel_listen"),
        "n_kernel_pump" => Some("loft_kernel_pump"),
        "n_kernel_next_event" => Some("loft_kernel_next_event"),
        "n_kernel_event_cid" => Some("loft_kernel_event_cid"),
        "n_kernel_event_kind" => Some("loft_kernel_event_kind"),
        "n_kernel_event_payload" => Some("loft_kernel_event_payload"),
        "n_kernel_event_status" => Some("loft_kernel_event_status"),
        "n_kernel_tick_due" => Some("loft_kernel_tick_due"),
        "n_kernel_send" => Some("loft_kernel_send"),
        "n_kernel_broadcast" => Some("loft_kernel_broadcast"),
        "n_kernel_http_fetch" => Some("loft_kernel_http_fetch"),
        "n_live_flip" => Some("loft_live_flip"),
        "n_kernel_swap_step" => Some("loft_kernel_swap_step"),
        "n_swap_retired" => Some("loft_swap_retired"),
        "n_kernel_idle" => Some("loft_kernel_idle"),
        "n_kernel_clients" => Some("loft_kernel_clients"),
        "n_kernel_post" => Some("loft_kernel_post"),
        "n_kernel_alive" => Some("loft_kernel_alive"),
        "n_kernel_stop" => Some("loft_kernel_stop"),
        "n_kernel_frame" => Some("loft_kernel_frame"),
        "n_kernel_udp_bound" => Some("loft_kernel_udp_bound"),
        "n_kernel_sync_class" => Some("loft_kernel_sync_class"),
        "n_kernel_sync_class_keyed" => Some("loft_kernel_sync_class_keyed"),
        "n_kernel_keyframe" => Some("loft_kernel_keyframe"),
        "n_kernel_sync_next" => Some("loft_kernel_sync_next"),
        "n_kernel_sync_cid" => Some("loft_kernel_sync_cid"),
        "n_kernel_sync_seq" => Some("loft_kernel_sync_seq"),
        "n_kernel_sync_payload" => Some("loft_kernel_sync_payload"),
        "n_kernel_connect" => Some("loft_kernel_connect"),
        "n_kernel_client_pump" => Some("loft_kernel_client_pump"),
        "n_kernel_client_alive" => Some("loft_kernel_client_alive"),
        "n_kernel_client_next_event" => Some("loft_kernel_client_next_event"),
        "n_kernel_client_event_kind" => Some("loft_kernel_client_event_kind"),
        "n_kernel_client_event_cid" => Some("loft_kernel_client_event_cid"),
        "n_kernel_client_event_payload" => Some("loft_kernel_client_event_payload"),
        "n_kernel_client_event_status" => Some("loft_kernel_client_event_status"),
        "n_kernel_client_tick_due" => Some("loft_kernel_client_tick_due"),
        "n_kernel_client_idle" => Some("loft_kernel_client_idle"),
        "n_kernel_client_send" => Some("loft_kernel_client_send"),
        "n_kernel_client_sync_next" => Some("loft_kernel_client_sync_next"),
        "n_kernel_client_sync_seq" => Some("loft_kernel_client_sync_seq"),
        "n_kernel_client_sync_payload" => Some("loft_kernel_client_sync_payload"),
        "n_kernel_client_udp_bound" => Some("loft_kernel_client_udp_bound"),
        "n_kernel_client_frame" => Some("loft_kernel_client_frame"),
        "n_kernel_client_stop" => Some("loft_kernel_client_stop"),
        "n_kernel_default_host" => Some("loft_kernel_default_host"),
        "n_kernel_local" => Some("loft_kernel_local"),
        _ => None,
    }
}

/// The parameters of a body-less declaration — its attributes, a `&` one as a pointer — each
/// declared as `a<i>`.
fn declared_params(cx: &Cx, d: u32) -> Result<Vec<String>, String> {
    let def = cx.data.def(d);
    // `@PLN226`: the store context first, as in every function the unit writes.
    let mut params = vec!["loft_cx *cx".to_string()];
    for (i, a) in def.attributes().iter().enumerate() {
        let c = cx
            .ctype(a.typedef.peel_link())
            .filter(|c| *c != CType::Void)
            .ok_or_else(|| format!("parameter of type {}", type_word(&a.typedef)))?;
        params.push(if matches!(a.typedef.base(), Type::RefVar(_)) {
            format!("{} *a{i}", held(cx, c))
        } else {
            format!("{} a{i}", passed(cx, c))
        });
    }
    Ok(params)
}

/// The component loft ships that a `#native` symbol's package names (the loft-ffi C ABI): the
/// file the interpreter loads for it too (`native_build::prebuilt_native_lib`), with the
/// package's directory.  None for a package without one — never a build.
fn prebuilt_library(data: &Data, native: &str) -> Option<(String, String)> {
    let krate = data.native_symbol_crates.get(native)?;
    let (_, pkg_dir) = data
        .native_packages
        .iter()
        .find(|(c, _)| c.replace('-', "_") == *krate)?;
    crate::native_build::prebuilt_native_lib(pkg_dir).map(|lib| (pkg_dir.clone(), lib))
}

/// A library native's arguments as the loft-ffi ABI takes them: the typed parameters, the
/// expression for each, the statements that compute a vector's data record first, and the
/// argument whose store is handed over.
struct FfiArgs {
    params: Vec<String>,
    args: Vec<String>,
    prep: String,
    store_arg: Option<usize>,
    /// Every heap argument in declaration order, with whether it is a vector.
    heap: Vec<(usize, bool)>,
    /// The heap arguments a call copies into the store it hands over when they lie in another
    /// (`Stores::bridge_args`): `(argument, vector, copy type, element width, writable)` — the
    /// type `0xFFFF` and the width set for a vector whose elements own no heap.
    moved: Vec<(usize, bool, u16, u32, bool)>,
}

/// How a heap argument of type `tp` is copied into the store a library call hands over when it
/// lies in another (`moved_args`): `(vector, copy type, element width)` — a vector whose
/// elements own no heap as `width`-byte elements (type `0xFFFF`), any other by its element type,
/// a record by its own; `None` for a kind no copy is written for (a keyed collection).
fn moved_copy(cx: &Cx, tp: &Type) -> Option<(bool, u16, u32)> {
    match tp {
        Type::Vector(elm, _) => match elm.base() {
            Type::Integer(_)
            | Type::Float
            | Type::Single
            | Type::Boolean
            | Type::Character
            | Type::Enum(_, false, _) => Some((
                true,
                u16::MAX,
                u32::try_from(crate::data::element_storage_size(elm)).unwrap_or(0),
            )),
            other => {
                let d = cx.data.type_elm(other);
                let k = if d == u32::MAX {
                    u16::MAX
                } else {
                    cx.data.def(d).known_type()
                };
                (k != u16::MAX).then_some((true, k, 0))
            }
        },
        Type::Reference(d, _) | Type::Enum(d, true, _) => {
            let k = cx.data.def(*d).known_type();
            (k != u16::MAX).then_some((false, k, 0))
        }
        _ => None,
    }
}

fn ffi_args(cx: &Cx, d: u32) -> Result<FfiArgs, String> {
    let def = cx.data.def(d);
    let mut ffi_params: Vec<String> = Vec::new();
    let mut ffi_args: Vec<String> = Vec::new();
    let mut prep = String::new();
    let mut store_arg: Option<usize> = None;
    let mut heap = Vec::new();
    let mut moved = Vec::new();
    for (i, a) in def.attributes().iter().enumerate() {
        let tp = a.typedef.base();
        if tp.heap_dep().is_some() {
            store_arg.get_or_insert(i);
            heap.push((i, matches!(tp, Type::Vector(_, _))));
            if let Some((is_vec, k, size)) = moved_copy(cx, tp) {
                moved.push((i, is_vec, k, size, !(a.constant || a.value_const)));
            }
            ffi_params.push("loft_ffi_ref".into());
            if matches!(tp, Type::Vector(_, _)) {
                let _ = writeln!(
                    prep,
                    "    loft_ffi_ref r{i} = {{ a{i}.store_nr, a{i}.rec ? loft_collection_rec(cx, loft_store_of(cx, a{i}), a{i}.rec, a{i}.pos) : 0, 0 }};"
                );
            } else {
                let _ = writeln!(
                    prep,
                    "    loft_ffi_ref r{i} = {{ a{i}.store_nr, a{i}.rec, a{i}.pos }};"
                );
            }
            ffi_args.push(format!("r{i}"));
            continue;
        }
        match tp {
            Type::Text(_) => {
                ffi_params.push("const uint8_t *".into());
                ffi_params.push("size_t".into());
                ffi_args.push(format!("(const uint8_t *) a{i}.p"));
                ffi_args.push(format!("a{i}.len"));
            }
            Type::Integer(s) if s.forced_size.is_none() => {
                ffi_params.push("int64_t".into());
                ffi_args.push(format!("a{i}"));
            }
            Type::Integer(_) => {
                ffi_params.push("int32_t".into());
                ffi_args.push(format!("(int32_t) a{i}"));
            }
            Type::Float => {
                ffi_params.push("double".into());
                ffi_args.push(format!("a{i}"));
            }
            Type::Single => {
                ffi_params.push("float".into());
                ffi_args.push(format!("a{i}"));
            }
            Type::Boolean => {
                ffi_params.push("bool".into());
                ffi_args.push(format!("a{i} == 1"));
            }
            _ => {
                return Err(format!(
                    "native {} (a library parameter of type {})",
                    def.original_name(),
                    type_word(&a.typedef)
                ));
            }
        }
    }
    Ok(FfiArgs {
        params: ffi_params,
        args: ffi_args,
        prep,
        store_arg,
        heap,
        moved,
    })
}

/// The loft-ffi C type a library native answers with (`loft-ffi/include/loft_ffi.h`), or the
/// refusal for an answer the ABI does not carry.
fn ffi_return_ctype(def: &crate::data::Definition) -> Result<&'static str, String> {
    Ok(match def.returned().base() {
        Type::Void => "void",
        Type::Integer(s) if s.forced_size.is_none() => "int64_t",
        Type::Integer(_) => "int32_t",
        Type::Float => "double",
        Type::Single => "float",
        Type::Boolean => "uint8_t",
        Type::Text(_) => "loft_ffi_str",
        // A heap answer comes back as a ref into the store handed over.
        Type::Vector(_, _) | Type::Reference(_, _) => "loft_ffi_ref",
        other => {
            return Err(format!(
                "native {} (a library answer of type {})",
                def.original_name(),
                type_word(other)
            ));
        }
    })
}

/// A `#native` function of a package whose native part is a prebuilt library (@PLN205): a body
/// that resolves the library's typed symbol on the first call and calls it with the loft-ffi
/// signature (`loft-ffi/include/loft_ffi.h`): a store first when an argument or the answer is
/// a heap value, a text as its bytes and length, a vector as its data record.
fn library_native(
    cx: &Cx,
    d: u32,
    ret: CType,
    pkg_dir: &str,
    lib: &str,
) -> Result<(String, String), String> {
    let def = cx.data.def(d);
    let params = declared_params(cx, d)?;
    let FfiArgs {
        params: mut ffi_params,
        args: mut ffi_args,
        prep,
        store_arg,
        heap,
        moved,
    } = ffi_args(cx, d)?;
    let ffi_ret = ffi_return_ctype(def)?;
    let heap_answer = ffi_ret == "loft_ffi_ref";
    // The store handed over: the first heap argument's, else — for a heap answer — one minted
    // for the answer, as the interpreter's bridge mints it (`Stores::bridge_args`).
    let minted = store_arg.is_none() && heap_answer;
    let (mut select, mut copies) = (String::new(), String::new());
    let mut post = foreign_vector_args(&heap, heap_answer, &mut select, &mut copies);
    // Whether `foreign_vector_args` chose a `pin` at run time (`pin`, `pminted`).
    let pin = !post.is_empty();
    // loft#2227 — a heap answer pinned to an argument's store is copied out of it after the
    // call, and only what the call claimed there is deleted (`loft_ffi_own_*`): log it.  A store
    // minted for the call (`pminted`) is never owned, as `Stores::own_bridge_answer` skips it.
    let owned_answer = store_arg.is_some() && heap_answer && def.native_answer_tp != u16::MAX;
    if owned_answer {
        cx.copy_type(def.native_answer_tp)?;
    }
    let mut log = String::new();
    if let Some(i) = store_arg {
        ffi_params.insert(0, "loft_ffi_store".into());
        // The first heap argument's store, or `pin` when a vector argument may be foreign
        // (`foreign_vector_args` chooses it then).
        let store = if post.is_empty() {
            format!("a{i}.store_nr")
        } else {
            "pin".to_string()
        };
        ffi_args.insert(0, format!("loft_ffi_store_of(cx, {store})"));
        if owned_answer {
            call_store_copy(def, &store, post.is_empty(), &mut select);
            // After the copies: their records are `post`'s to delete, never the log's.
            let only = if post.is_empty() {
                ""
            } else {
                "if (!pminted) "
            };
            let _ = writeln!(log, "    {only}loft_ffi_log_begin(cx, {store});");
        }
        moved_args(cx, &moved, heap.len(), &store, &mut copies, &mut post)?;
    } else if minted {
        log.push_str("    uint16_t ns = (uint16_t) loft_store_new(cx);\n");
        ffi_params.insert(0, "loft_ffi_store".into());
        ffi_args.insert(0, "loft_ffi_store_of(cx, ns)".into());
    }
    component_cx_arg(pkg_dir, lib, &mut ffi_params, &mut ffi_args);
    cx.ffi_libs
        .borrow_mut()
        .insert((pkg_dir.to_string(), lib.to_string()));
    let sig = format!(
        "static {} {}({})",
        held(cx, ret),
        c_name(cx.data, d),
        if params.is_empty() {
            "void".to_string()
        } else {
            params.join(", ")
        }
    );
    let mut body = String::new();
    let _ = writeln!(
        body,
        "    static void *fp_sym = 0;\n    {ffi_ret} (*fp)({});\n    void *s_;",
        if ffi_params.is_empty() {
            "void".to_string()
        } else {
            ffi_params.join(", ")
        }
    );
    resolve_library_symbol(&mut body, lib, def.native());
    // The pin and its copy first, then the arguments read, the foreign copies, the log.
    body.push_str(&select);
    body.push_str(&prep);
    body.push_str(&copies);
    body.push_str(&log);
    let call = format!("fp({})", ffi_args.join(", "));
    let answer_store = if owned_answer {
        AnswerStore::Owned(def.native_answer_tp, pin)
    } else if minted {
        AnswerStore::Minted
    } else {
        AnswerStore::Given
    };
    library_answer(&mut body, def, ret, ffi_ret, &call, &post, answer_store);
    Ok((sig, body))
}

/// `@FR-C-Boundary`: a component loft builds from its own runtime (`component::NAMES`) keeps its
/// state in a context of its own per caller context, handed to each of its symbols first
/// (`loft_component_cx`).  Any other component is a plain loft-ffi library and takes none.
fn component_cx_arg(pkg_dir: &str, lib: &str, params: &mut Vec<String>, args: &mut Vec<String>) {
    if crate::native_build::component_of(pkg_dir)
        .is_some_and(|name| component::NAMES.contains(&name.as_str()))
    {
        params.insert(0, "void *".into());
        args.insert(
            0,
            format!(
                "loft_component_cx(cx, {}, {})",
                body::c_string(lib),
                body::c_string(&crate::file_access::file_name(lib).unwrap_or_default())
            ),
        );
    }
}

/// The statements that put a library native's symbol in `fp`.  `@FR-C-Publish`: the symbol is
/// published by the first thread that resolves it.  The build's own path for a run in place; a
/// shipped program finds the file by name among the libraries it opened at start
/// (`loft_c_bind_libraries`).  ISO C has no conversion from an object pointer to a function
/// pointer, so the symbol is copied into `fp` (strict C99 refuses the cast; every host's ABI
/// makes the bytes the same).
fn resolve_library_symbol(body: &mut String, lib: &str, symbol: &str) {
    let _ = writeln!(
        body,
        "    LOFT_PUB_GET(fp_sym, s_);\n    \
         if (!s_) {{ s_ = loft_ffi_sym(cx, {}, {}, {}); LOFT_PUB_SET(fp_sym, s_); }}\n    \
         memcpy(&fp, &s_, sizeof fp);",
        body::c_string(lib),
        body::c_string(&crate::file_access::file_name(lib).unwrap_or_default()),
        body::c_string(symbol)
    );
}

/// `Stores::bridge_args` for the arguments of OTHER stores: the library reads every heap argument
/// through the one store it is handed (`store`, the expression [`library_native`] hands over), so
/// one that lies in another store is deep-copied into it after the arguments are read
/// (`loft_ffi_move_in`), and after the call written back when its parameter is not `const`
/// and released (`loft_ffi_move_back`) — before the foreign copies' end in `post`.  Nothing with
/// fewer than two heap arguments: the one there is pins the store.
fn moved_args(
    cx: &Cx,
    moved: &[(usize, bool, u16, u32, bool)],
    heap: usize,
    store: &str,
    copies: &mut String,
    post: &mut String,
) -> Result<(), String> {
    if heap < 2 {
        return Ok(());
    }
    let mut back = String::new();
    for &(j, is_vec, tp, size, writable) in moved {
        if tp != u16::MAX {
            cx.copy_type(tp)?;
        }
        let (v, w) = (i32::from(is_vec), i32::from(writable));
        let _ = writeln!(
            copies,
            "    loft_ref mv{j} = {{ 0, 0, 0, 0 }};\n    \
             if (a{j}.rec && a{j}.store_nr != (uint16_t) ({store}) && !loft_ffi_is_foreign(cx, a{j})) {{ \
             mv{j} = loft_ffi_move_in(cx, loft_types, (uint32_t) ({store}), a{j}, {v}, {tp_c}, {size}); \
             r{j} = loft_ffi_moved_ref(cx, mv{j}, {v}); }}",
            tp_c = cx.type_number(tp)
        );
        let _ = writeln!(
            back,
            "    if (mv{j}.rec) loft_ffi_move_back(cx, loft_types, loft_ntypes, a{j}, mv{j}, {v}, {tp}, {size}, {w});"
        );
    }
    post.insert_str(0, &back);
    Ok(())
}

/// loft#2239 — a store a running `par` shares is never grown: a library call that builds its
/// answer in `store` works in a copy of it (`loft_ffi_call_store`), and every argument that
/// lived there is renamed to the copy BEFORE the arguments are read and the foreign copies
/// claimed.  With foreign vector arguments (`!plain`) `store` is the `pin` chosen at run time,
/// and a `pin` minted for the call is its own already.  Writes `pn` and `cs` into `select`.
fn call_store_copy(def: &crate::data::Definition, store: &str, plain: bool, select: &mut String) {
    let (pn, cs) = if plain {
        (store.to_string(), "loft_ffi_call_store(cx, pn)")
    } else {
        (
            "(uint16_t) pin".to_string(),
            "pminted ? pn : loft_ffi_call_store(cx, pn)",
        )
    };
    let _ = writeln!(select, "    uint16_t pn = {pn};\n    uint16_t cs = {cs};");
    for (j, a) in def.attributes().iter().enumerate() {
        if a.typedef.base().heap_dep().is_some() {
            let _ = writeln!(select, "    if (a{j}.store_nr == pn) a{j}.store_nr = cs;");
        }
    }
    if !plain {
        let _ = writeln!(select, "    pin = cs;");
    }
}

/// Where a library native's heap answer is built, which decides what follows the call.
#[derive(Clone, Copy)]
enum AnswerStore {
    /// The store handed over is an argument's, and the answer is not copied out of it.
    Given,
    /// A store minted for the answer (`ns`); it goes when there is no answer.
    Minted,
    /// An argument's store, the answer copied out of it with this type (loft#2227); whether
    /// `foreign_vector_args` chose that store at run time (`pin`, `pminted`).
    Owned(u16, bool),
}

/// The statements after a library native's call (`call`): the answer read in its C shape,
/// `post` run (the copies a foreign argument took going), and the loft value returned — a text
/// owned, a heap answer behind its header (`loft_ffi_vector_answer` /
/// `loft_ffi_record_answer`), a narrow integer widened with its null kept.
fn library_answer(
    body: &mut String,
    def: &crate::data::Definition,
    ret: CType,
    ffi_ret: &str,
    call: &str,
    post: &str,
    answer_store: AnswerStore,
) {
    match def.returned().base() {
        Type::Void => {
            let _ = writeln!(body, "    {call};");
            body.push_str(post);
        }
        Type::Text(_) => {
            let _ = writeln!(body, "    loft_ffi_str t = {call};");
            body.push_str(post);
            let _ = writeln!(
                body,
                "    return loft_text_own(cx, loft_lit(cx, t.ptr ? (const char *) t.ptr : \"\", t.len));"
            );
        }
        // A vector answer behind its header, a record as it is: the conversion
        // `loft_ffi_vector_answer` / `loft_ffi_record_answer` make.
        tp if ffi_ret == "loft_ffi_ref" => {
            let _ = writeln!(body, "    loft_ffi_ref r = {call};");
            let convert = if matches!(tp.base(), Type::Vector(_, _)) {
                "loft_ffi_vector_answer"
            } else {
                "loft_ffi_record_answer"
            };
            if let AnswerStore::Owned(answer_tp, pin) = answer_store {
                let own = if matches!(tp.base(), Type::Vector(_, _)) {
                    "loft_ffi_own_vector"
                } else {
                    "loft_ffi_own_record"
                };
                // Copied out BEFORE `post`, which deletes the foreign copies an identity answer
                // may name (`Stores::own_bridge_answer` before `bridge_args_done`).
                let minted_pin = if pin {
                    format!("pminted ? {convert}(cx, r) : ")
                } else {
                    String::new()
                };
                let _ = writeln!(
                    body,
                    "    loft_ref v = {minted_pin}{own}(cx, loft_types, {answer_tp}, {convert}(cx, r));",
                );
                body.push_str(post);
                // loft#2239 — the copy of a shared store the call worked in goes.
                let _ = writeln!(body, "    loft_ffi_drop_call_store(cx, cs, pn);");
                let _ = writeln!(body, "    return v;");
                return;
            }
            body.push_str(post);
            if matches!(answer_store, AnswerStore::Minted) {
                // No answer: the store minted for it goes.
                let _ = writeln!(
                    body,
                    "    if (r.rec == 0 && r.pos == 0) {{ loft_ref m = {{ ns, 0, 0 }}; loft_free_ref(cx, m); }}"
                );
            }
            let _ = writeln!(body, "    return {convert}(cx, r);");
        }
        // `loft_ffi::widen_i32`: a narrow answer's null is `INT32_MIN`, which a plain widening
        // would turn into an ordinary negative number.
        Type::Integer(_) if ffi_ret == "int32_t" && ret == CType::Int => {
            let _ = writeln!(body, "    int32_t r = {call};");
            body.push_str(post);
            let _ = writeln!(body, "    return r == INT32_MIN ? LOFT_NULL : (int64_t) r;");
        }
        _ if post.is_empty() => {
            let _ = writeln!(body, "    return {call};");
        }
        _ => {
            let _ = writeln!(body, "    {ffi_ret} r = {call};");
            body.push_str(post);
            let _ = writeln!(body, "    return r;");
        }
    }
}

/// `Stores::bridge_args` for a library call: the library reads every vector argument through
/// the ONE store it is handed (`ptr + rec * 8`), so a foreign vector — a `file_map`, whose bytes
/// are in no store — is copied into a record of that store for the call, in one block, and never
/// pins it: the first other heap argument does, or a store is minted (`pin`).  Writes the choice
/// of `pin` into `select` (before the arguments are read, so a copy of a shared `pin` can
/// replace it), the copies into `prep`, and answers the statements after the call
/// (`bridge_args_done`): a copy the library changed is a write the program could not make,
/// refused as one; then the copies go, or the minted store whole when no heap answer lives in
/// it.  Empty — no `pin`, the plain call — when no argument is a vector.
fn foreign_vector_args(
    heap: &[(usize, bool)],
    heap_answer: bool,
    select: &mut String,
    prep: &mut String,
) -> String {
    let mut post = String::new();
    let vec_args: Vec<usize> = heap.iter().filter(|(_, v)| *v).map(|(i, _)| *i).collect();
    if vec_args.is_empty() {
        return post;
    }
    let _ = writeln!(select, "    uint32_t pin = UINT32_MAX; int pminted = 0;");
    for (i, is_vec) in heap {
        let guard = if *is_vec {
            format!(" && !loft_ffi_is_foreign(cx, a{i})")
        } else {
            String::new()
        };
        let _ = writeln!(
            select,
            "    if (pin == UINT32_MAX{guard}) pin = a{i}.store_nr;"
        );
    }
    let _ = writeln!(
        select,
        "    if (pin == UINT32_MAX) {{ pin = loft_store_new(cx); pminted = 1; }}"
    );
    for i in &vec_args {
        let _ = writeln!(
            prep,
            "    uint32_t cp{i} = loft_ffi_is_foreign(cx, a{i}) ? loft_ffi_copy_in(cx, pin, a{i}) : 0;"
        );
        let _ = writeln!(
            prep,
            "    if (cp{i}) r{i} = (loft_ffi_ref) {{ (uint16_t) pin, cp{i}, 0 }};"
        );
    }
    let _ = writeln!(post, "    int changed = 0;");
    for i in &vec_args {
        let _ = writeln!(
            post,
            "    if (cp{i}) changed |= loft_ffi_copy_changed(cx, a{i}, pin, cp{i});"
        );
    }
    if heap_answer {
        let _ = writeln!(post, "    if (!cx->stores[pin].read_only) {{");
    } else {
        let _ = writeln!(
            post,
            "    if (pminted) loft_free_ref(cx, (loft_ref) {{ (uint16_t) pin, 1, 0, 0 }});"
        );
        let _ = writeln!(post, "    else if (!cx->stores[pin].read_only) {{");
    }
    for i in &vec_args {
        let _ = writeln!(
            post,
            "        if (cp{i}) loft_st_delete(cx, &cx->stores[pin], cp{i});"
        );
    }
    let _ = writeln!(post, "    }}");
    let _ = writeln!(post, "    if (changed) loft_locked_write();");
    post
}

/// A library native in a browser page's module: the host import the page's script supplies
/// under the native's symbol (`host_imports`, the Rust writer's `loft_gl` block), declared once,
/// and a body that hands it a text's bytes and length, a vector's elements and count, and each
/// scalar in the import's width.
fn browser_import_native(
    cx: &Cx,
    d: u32,
    ret: CType,
    imp: &crate::host_imports::HostImport,
) -> Result<(String, String), String> {
    use crate::host_imports::Arg;
    let def = cx.data.def(d);
    let params = declared_params(cx, d)?;
    let import = format!("loft_host_{}", imp.symbol);
    let mut decl = Vec::new();
    let mut args = Vec::new();
    let mut body = String::new();
    let visible = def
        .attributes()
        .iter()
        .enumerate()
        .filter(|(_, a)| !a.name.starts_with("__"));
    for ((i, _), (_, arg)) in visible.zip(&imp.args) {
        match arg {
            Arg::Text => {
                decl.push("const uint8_t *".to_string());
                decl.push("uint32_t".to_string());
                args.push(format!("(const uint8_t *) a{i}.p"));
                args.push(format!("(uint32_t) a{i}.len"));
            }
            Arg::Vector(elem) => {
                let e = elem.c();
                decl.push(format!("const {e} *"));
                decl.push("uint32_t".to_string());
                let _ = writeln!(
                    body,
                    "    uint32_t r{i} = a{i}.rec ? loft_collection_rec(cx, loft_store_of(cx, a{i}), a{i}.rec, a{i}.pos) : 0;"
                );
                args.push(format!(
                    "r{i} ? (const {e} *) loft_elem_base(cx, loft_store_of(cx, a{i}), r{i}) : 0"
                ));
                args.push(format!("(uint32_t) loft_vec_len(cx, a{i})"));
            }
            Arg::Scalar(sc) => {
                decl.push(sc.c().to_string());
                args.push(if *sc == crate::host_imports::Scalar::U8 {
                    format!("(uint8_t) (a{i} == 1)")
                } else {
                    format!("({}) a{i}", sc.c())
                });
            }
        }
    }
    let ret_c = imp.ret.map_or("void", crate::host_imports::Scalar::c);
    let _ = writeln!(
        cx.gen_decls.borrow_mut(),
        "__attribute__((import_module(\"loft_gl\"), import_name(\"{}\"))) {ret_c} {import}({});",
        imp.symbol,
        if decl.is_empty() {
            "void".to_string()
        } else {
            decl.join(", ")
        }
    );
    let call = format!("{import}({})", args.join(", "));
    match imp.ret {
        None => {
            let _ = writeln!(body, "    {call};");
        }
        Some(crate::host_imports::Scalar::U8) => {
            let _ = writeln!(body, "    return (uint8_t) ({call} != 0);");
        }
        Some(_) => {
            let _ = writeln!(body, "    return ({}) {call};", held(cx, ret));
        }
    }
    let sig = format!(
        "static {} {}({})",
        held(cx, ret),
        c_name(cx.data, d),
        if params.is_empty() {
            "void".to_string()
        } else {
            params.join(", ")
        }
    );
    Ok((sig, body))
}

/// An `in_binary` native the runtime carries: a body that hands its arguments on.
fn forwarded_native(
    cx: &Cx,
    d: u32,
    ret: CType,
    runtime: &str,
) -> Result<(String, String), String> {
    let params = declared_params(cx, d)?;
    // A one-line forward to the runtime: `inline`, and so quiet in a unit whose calls of it are
    // all written another way (`swap_world_call`).
    let sig = format!(
        "static inline {} {}({})",
        held(cx, ret),
        c_name(cx.data, d),
        if params.is_empty() {
            "void".to_string()
        } else {
            params.join(", ")
        }
    );
    // The attributes `a<i>`, after the store context `declared_params` puts first.
    let args: Vec<String> = (0..params.len() - 1).map(|i| format!("a{i}")).collect();
    let call = format!("{runtime}({})", cx_args(&args));
    let body = if ret == CType::Void {
        format!("    {call};\n")
    } else {
        format!("    return {call};\n")
    };
    Ok((sig, body))
}

/// The reason a C build that is no page refuses the body-less `#native` function `d`, or `None`
/// when the C carries it: the runtime or a library's C part implements it, or it is an
/// installed component's, whose call names what is missing (`unloaded_native`).  The one
/// decision the writer of the native and a placed caller's `c_refuses` fact both read
/// (`scopes::placed_facts`).
#[must_use]
pub fn native_refusal(data: &Data, d: u32) -> Option<String> {
    let def = data.def(d);
    if !is_bodyless_native(data, d)
        || in_binary_native(def.native()).is_some()
        || prebuilt_library(data, def.native()).is_some()
    {
        return None;
    }
    // A native loft's own binary implements is never unloaded there: the stub would answer
    // what the interpreter never does, so a native the runtime does not carry refuses.
    if crate::native::FUNCTIONS
        .iter()
        .any(|(name, _)| *name == def.native())
    {
        return Some(format!(
            "native {} (in loft's binary; the C runtime does not carry it)",
            def.original_name()
        ));
    }
    if component_unbuildable(data, def).is_some() {
        return None;
    }
    // Any other native is a Rust crate's, which a C build never links (`native_build::c_target`):
    // the interpreter's "cdylib missing or stale / a poisoned call index" reading does not apply
    // to a call the C makes by name, so the message says what does.
    // The package by the crate the symbol was registered from, else by the manifest above the
    // function's own source: a hand-written cdylib (`[library] native`) registers no crate.
    let library = data
        .native_symbol_crates
        .get(def.native())
        .map(|krate| {
            data.native_packages
                .iter()
                .find(|(c, _)| c.replace('-', "_") == *krate)
                .map_or_else(|| krate.clone(), |(_, pkg_dir)| package_identity(pkg_dir).0)
        })
        .or_else(|| {
            std::path::Path::new(def.position().file.as_str())
                .ancestors()
                .skip(1)
                .find(|d| crate::file_access::exists(d.join("loft.toml")))
                .map(|d| package_identity(&d.to_string_lossy()).0)
        });
    // A Rust-only native part is refused here, at build, rather than compiled into a stub
    // that panics at the call: such a release is deprecated (its native part is Rust,
    // which loft does not build), and a newer release of the library has a C part.
    let Some(library) = library else {
        return Some(format!(
            "native {} (its library has only a Rust native part, which loft does not build \
             — take a release of it with a C part)",
            def.original_name()
        ));
    };
    let package = library
        .split_whitespace()
        .next()
        .unwrap_or(&library)
        .to_string();
    Some(format!(
        "native {} (its library, {library}, has only a Rust native part, which loft does \
         not build — that release is deprecated; take a newer {package} with a C part: \
         loft install {package})",
        def.original_name()
    ))
}

/// Why a native of a package whose natives are a component (@PLN205) cannot be built: such a
/// package is installed, never rebuilt, so its call says what is missing.
fn component_unbuildable(data: &Data, def: &crate::data::Definition) -> Option<String> {
    data.native_symbol_crates
        .get(def.native())
        .and_then(|krate| {
            data.native_packages
                .iter()
                .find(|(c, _)| c.replace('-', "_") == *krate)
        })
        .and_then(|(_, pkg_dir)| crate::native_build::unbuildable_native_reason(pkg_dir))
}

fn unloaded_native(cx: &Cx, d: u32, ret: CType) -> Result<(String, String), String> {
    let def = cx.data.def(d);
    // A body-less declaration has no variables: its parameters are its attributes.
    let params = declared_params(cx, d)?;
    let sig = format!(
        "static {} {}({})",
        held(cx, ret),
        c_name(cx.data, d),
        if params.is_empty() {
            "void".to_string()
        } else {
            params.join(", ")
        }
    );
    // A package whose natives are a component (@PLN205) is installed, never rebuilt: say what
    // is missing.  Every other native reaching here is refused (`native_refusal`).
    let Some(why) = component_unbuildable(cx.data, def) else {
        return Err(native_refusal(cx.data, d)
            .unwrap_or_else(|| format!("native {} (no C implementation)", def.original_name())));
    };
    let msg = format!("native function {}: {why}", def.native());
    let mut out = String::new();
    // Each attribute `a<i>`; the store context `declared_params` puts first is `cx`.
    for i in 0..params.len() - 1 {
        let _ = writeln!(out, "    (void) a{i};");
    }
    let _ = writeln!(
        out,
        "    loft_panic(cx, loft_lit(cx, {}, {}), loft_lit(cx, \"\", 0), 0);",
        body::c_string(&msg),
        msg.len()
    );
    if ret != CType::Void {
        let _ = writeln!(
            out,
            "    {{ {} r = {}; return r; }}",
            held(cx, ret),
            cx.initial(ret)
        );
    }
    Ok((sig, out))
}

/// A function as the unit writes it: its body becomes `<name>__fr`, and the function
/// pushes its frame (`cr_call_push`'s name and file), calls the body and pops the frame, so
/// every return of the body leaves the frame stack as it found it.
/// `@FR-R-Tabulate` — a classifier of a byte reads its answer from the table the compiler
/// evaluated (`opt::tabulate::table`) when its one parameter is in the table's range, and runs
/// its body otherwise.  Only where the parameter and the result are the 64-bit integers the
/// table holds.
fn tabulated(cx: &Cx, d: u32, ret: CType, params: &str, body: String) -> String {
    // The store context every emitted function takes first (@PLN226 P2a) is no parameter of the
    // loft function: the one a classifier is of comes after it.
    let [param] = params
        .split(", ")
        .filter(|q| *q != "loft_cx *cx")
        .collect::<Vec<_>>()[..]
    else {
        return body;
    };
    let Some(p) = param.strip_prefix("int64_t ") else {
        return body;
    };
    if held(cx, ret) != "int64_t" {
        return body;
    }
    let Some(tab) = crate::opt::tabulate::table(cx.data, d) else {
        return body;
    };
    let entries: Vec<String> = tab.iter().map(|v| format!("INT64_C({v})")).collect();
    format!(
        "    static const int64_t loft_tab[{n}] = {{ {} }}; /* @FR-R-Tabulate */\n    if ((uint64_t) {p} < {n}) return loft_tab[{p}];\n{body}",
        entries.join(", "),
        n = crate::opt::tabulate::DOMAIN,
    )
}

/// `LOFT_TRACE_BODIES=1` — every function body this unit writes, as written (before the unit
/// is tidied and its hot helpers are decided): one line on standard error,
/// `[bodies]<TAB>name<TAB>text`, the text with each backslash doubled and each newline as
/// `\n`; a body `(R-CSplit)` wrote in parts prints `(split)`.  A layer of the loft-written
/// generator's comparison (12-c-generator.md § The layers beside the unit): its function
/// writer prints the same line for each function it carries.
fn trace_body(name: &str, split: bool, whole: &str) {
    if !crate::env_once!(std::env::var("LOFT_TRACE_BODIES").is_ok_and(|v| v != "0")) {
        return;
    }
    if split {
        eprintln!("[bodies]\t{name}\t(split)");
    } else {
        eprintln!(
            "[bodies]\t{name}\t{}",
            whole.replace('\\', "\\\\").replace('\n', "\\n")
        );
    }
}

/// The storage of a frame wrapper's body: `LOFT_HOT_INLINE` where the function is hinted
/// `inline`, the hot-helper marker's body form where that is still undecided
/// (`resolve_hot_helpers`), the function's own storage otherwise.
fn always_inline_body(storage: &str) -> String {
    if storage == "static inline" {
        "LOFT_HOT_INLINE".to_string()
    } else if let Some(d) = storage
        .strip_prefix("static /*loft_hot:")
        .and_then(|r| r.strip_suffix("*/"))
    {
        format!("static /*loft_hot_body:{d}*/")
    } else {
        storage.to_string()
    }
}

/// Whether `d`'s calls reach `d` again — directly, or through other functions with a body.
/// Answered for every function the question reaches at once, by the call graph's strongly
/// connected components (`frame_calls::call_sccs`): a function is on a cycle when its
/// component holds another function, or it calls itself.  Walked function by function over
/// the closure, a call chain re-walked everything below each function (@PLN229 A3).
fn on_call_cycle(cx: &Cx, d: u32) -> bool {
    if let Some(&known) = cx.on_cycle.borrow().get(&d) {
        return known;
    }
    let sccs = {
        let known = cx.on_cycle.borrow();
        crate::frame_calls::call_sccs(d, &|f| direct_callees(cx, f), &|f| known.contains_key(&f))
    };
    let mut memo = cx.on_cycle.borrow_mut();
    for scc in sccs {
        let cyclic = scc.len() > 1;
        for &f in &scc {
            memo.insert(f, cyclic || direct_callees(cx, f).contains(&f));
        }
    }
    memo.get(&d).copied().unwrap_or(false)
}

/// Every function `d`'s body calls by name, or for one placed from its header the calls its
/// header carries (@PLN249 B18).  A missed call could hide a cycle and leave a recursive body
/// forced inline, so the walk visits every node.
fn direct_callees(cx: &Cx, d: u32) -> Vec<u32> {
    if let Some(calls) = cx
        .placed_calls
        .get_or_init(|| crate::headers::placed_calls(cx.data))
        .get(&d)
    {
        return calls.clone();
    }
    let mut out = Vec::new();
    if d < cx.data.definitions() {
        cx.data.body(d).code.walk(&mut |v| {
            if let crate::data::Value::Call(c, _) = v
                && !out.contains(c)
            {
                out.push(*c);
            }
        });
    }
    out
}

/// `body` without its hand-over points (`FnWriter::expand_safepoints`).
fn strip_safepoints(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(at) = rest.find("/*LOFT_SP*/") {
        out.push_str(&rest[..at]);
        rest = rest[at..]
            .find("/*LOFT_PS*/")
            .map_or("", |e| &rest[at + e + "/*LOFT_PS*/".len()..]);
    }
    out.push_str(rest);
    out
}

/// The walk frame of a body that registers a walk (`loft_walk_begin`): the statements that
/// enter it and leave it, or two empty strings for a body that registers none.  A walk's slot
/// is owned by `cx->walk_depth` (`loft_rt.h`), and a `loft_walk_begin` frees a live slot of the
/// same owner and site, the slot an earlier pass of the same loop left.  So every frame that
/// registers a walk raises the depth: a callee whose walk took its caller's depth would free
/// the caller's walk at its own begin when the two loops share a site number, and its
/// `OpWalkEndFrame` would end the caller's walks too, and the caller's loop would stop
/// early (`@FR-I-Position`).  Every wrapper that calls a body keeps it — [`framed`]'s and each
/// twin's, beside [`frame_push`].
pub(crate) fn walk_frame(body: &str) -> (&'static str, &'static str) {
    if body.contains("loft_walk_begin(") {
        (
            "    uint32_t wm = ++cx->walk_depth;\n",
            "    if (cx->nlive_walks) loft_walk_end_frame(cx, wm);\n    cx->walk_depth--;\n",
        )
    } else {
        ("", "")
    }
}

/// The statement that pushes the frame a call of loft function `d` keeps: the call chain a
/// halt prints and, in a development build, the call-depth cap (`loft_frame_push`).  Every
/// form a call of `d` can take keeps it — [`framed`]'s wrapper and each twin's (the work
/// twin's `__wr`, the transient twin's `__tr…`): a twin that pushes none drops its function
/// from the chain and recurses past the cap (`@FR-F-Rec`).  Its name as the interpreter
/// spells it: a plain function by its source name, a method as `Type.name`
/// (`Definition::trace_name`).
pub(crate) fn frame_push(cx: &Cx, d: u32) -> String {
    let def = cx.data.def(d);
    let frame_name = if def.name().starts_with("n_") {
        def.original_name()
    } else {
        def.trace_name()
    };
    format!(
        "    loft_frame_push(cx, {}, {}, {});\n",
        body::c_string(&frame_name),
        body::c_string(&cx.source_name(&def.position().file)),
        def.position().line
    )
}

/// [`framed`] for a function of no other variant: a positional twin of
/// `@FR-R-DecodeView`'s structure clause.
pub(crate) fn framed_plain(
    cx: &Cx,
    d: u32,
    name: &str,
    params: &str,
    ret: CType,
    body: &str,
) -> String {
    framed(cx, d, name, params, ret, body, "static", None)
}

/// The body without the size of the record its roomed variables lie in, that size, and the
/// parameters with the record among them.  The record is the frame's: made before the body,
/// released after it.
fn take_room<'a>(
    body: &'a str,
    params: &'a str,
) -> (&'a str, Option<&'a str>, std::borrow::Cow<'a, str>) {
    let room = body
        .strip_prefix(body::ROOM)
        .and_then(|b| b.split_once("*/\n"));
    match room {
        Some((size, after)) => (
            after,
            Some(size),
            format!("{params}, loft_ref loft_room").into(),
        ),
        None => (body, None, params.into()),
    }
}

fn room_made(size: &str) -> String {
    format!(
        "    loft_ref loft_room = loft_ref_null(cx);\n    loft_database(cx, &loft_room, (uint32_t) ({size}));\n"
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "one wrapper: the function's name, signature and body, its storage, and the frame a decode root names"
)]
fn framed(
    cx: &Cx,
    d: u32,
    name: &str,
    params: &str,
    ret: CType,
    body: &str,
    storage: &str,
    dv_frame: Option<&str>,
) -> String {
    let (body, room, params) = take_room(body, params);
    let params = params.as_ref();
    // `@FR-R-CSplit`: a body over the size budget goes out as a chain of parts.
    let fr = format!("{name}__fr");
    let mut parts = split::split(cx.whole, storage, &held(cx, ret).clone(), &fr, params, body);
    // `@PLN206 P7` — a body written in parts keeps no hand-over: a part's `return` leaves the
    // part, not the routine.
    let unsplit;
    let body = if parts.is_some() && body.contains("/*LOFT_SP*/") {
        unsplit = strip_safepoints(body);
        parts = split::split(
            cx.whole,
            storage,
            &held(cx, ret).clone(),
            &fr,
            params,
            &unsplit,
        );
        unsplit.as_str()
    } else {
        body
    };
    // `@FR-R-Inline`: a body hinted inline is ALWAYS inlined into its frame wrapper, so the
    // wrapper and the body are one unit and the compiler decides once whether that unit goes
    // into the caller.  Hinted alike, gcc could take the wrapper into a loop and leave the
    // body out of line, every argument handed over a second time (stage `pack_instances`
    // +25 % when a frame lost its fn-ref mark and the wrapper fell under gcc's budget).  A
    // split body keeps the hint: its parts are not one unit.
    // A body whose calls reach it again keeps the hint and no more: forced, its own call
    // through the wrapper is a cycle of forced inlining, which gcc 16 at -O3 compiled wrong on
    // Windows (`fact(10)` answered 181440 where the wrapper pushes a frame, `LOFT_CALL_CHAIN`).
    // `@FR-R-CTable`: the parts' runs of releases are written as data.
    let parts = parts.map(|(p, sites)| (reltable::tables(&fr, &p), sites));
    let body_storage = if parts.is_some() || on_call_cycle(cx, d) {
        storage.to_string()
    } else {
        always_inline_body(storage)
    };
    let _ = writeln!(
        cx.gen_decls.borrow_mut(),
        "{body_storage} {} {name}__fr({params});",
        held(cx, ret)
    );
    let whole = format!(
        "{body_storage} {} {fr}({params}) {{\n{body}}}\n",
        held(cx, ret)
    );
    trace_body(name, parts.is_some(), &whole);
    // `@FR-R-CTail`: the whole body's shared release tails are written once.  The parts keep
    // every exit's own statements (a part cannot jump into another), and the body trace above
    // shows the body before this pass, as the body comparisons read it.
    let whole = match tail::merge(name, &held(cx, ret), body) {
        Some(body) => format!(
            "{body_storage} {} {fr}({params}) {{\n{body}}}\n",
            held(cx, ret)
        ),
        None => whole,
    };
    // The parts alone where a budget was asked for; otherwise both forms, and the C compiler
    // takes the parts above its own size (`LOFT_C_SPLIT_ABOVE`, loft_cc.h).
    let text = match parts {
        Some((parts, _)) if split::everywhere() => parts,
        Some((parts, sites)) => format!(
            "#if LOFT_C_SPLIT_ABOVE > 0 && {sites} > LOFT_C_SPLIT_ABOVE\n{parts}#else\n{whole}#endif\n"
        ),
        None => whole,
    };
    if cx.split_units.get()
        && let Some(file) = split_file(cx.data, d)
    {
        // @PLN229 B1: the body goes to its function's unit, beside the frame wrapper.
        let _ = write!(
            cx.gen_bodies.borrow_mut(),
            "\n{SPLIT_FN}{file}*/\n{text}{SPLIT_FN_END}\n"
        );
    } else {
        let _ = write!(cx.gen_bodies.borrow_mut(), "\n{text}");
    }
    let args: Vec<String> = if params == "void" {
        Vec::new()
    } else {
        params
            .split(", ")
            .map(|p| p.rsplit([' ', '*']).next().unwrap_or("").to_string())
            .collect()
    };
    let call = format!("{name}__fr({})", args.join(", "));
    // `@FR-R-DecodeView`: the frame a root's spans read, named for the call and given back
    // after it.
    let (dv_enter, dv_leave) = match dv_frame {
        Some(b) => (
            format!("    loft_ref dvo = cx->dv_frame;\n    cx->dv_frame = {b};\n"),
            "    cx->dv_frame = dvo;\n".to_string(),
        ),
        None => (String::new(), String::new()),
    };
    let push = frame_push(cx, d);
    // The body names the texts it holds (`LOFT_HOLD`); the frame drops them on its return.
    let mut push = format!("{push}    LOFT_HOLD_MARK(hm);\n");
    let mut release = String::new();
    let (walk_enter, walk_leave) = walk_frame(body);
    push.push_str(walk_enter);
    release.push_str(walk_leave);
    if let Some(size) = room {
        push.push_str(&room_made(size));
        release.push_str("    loft_free_ref(cx, loft_room);\n");
    }
    if ret == CType::Void {
        format!(
            "{push}{dv_enter}    {call};\n{dv_leave}{release}    LOFT_HOLD_BACK(hm);\n    loft_frame_pop(cx);\n"
        )
    } else {
        format!(
            "{push}{dv_enter}    {} r = {call};\n{dv_leave}{release}    LOFT_HOLD_BACK(hm);\n    loft_frame_pop(cx);\n    return r;\n",
            held(cx, ret)
        )
    }
}

/// Every unit this process writes from now on is a shipped artefact's (`--ship`, NATIVE.md
/// § Optimisation tiers): its functions stay whole, as [`functions_whole`] says.  The fact
/// itself lives in [`crate::ship_tier`], where the parser reads it too.
pub fn ship_units() {
    crate::ship_tier::ship_units();
}

/// Whether the unit being written keeps every function whole: a shipped artefact's (a
/// `--ship` run, an ESP app), which takes full optimisation of its C as written.  A semantics
/// build splits an over-budget function into parts instead (`(R-CSplit)`, `split::budget`),
/// so the C compiler's optimiser time stays bounded.
pub fn functions_whole() -> bool {
    crate::ship_tier::shipped_units()
}

/// Whether a shipped unit is written with its parts all the same (`LOFT_C_SPLIT_SHIP=1`): a
/// build that must fit a machine's memory, such as the gate's tools on a GitHub runner.
pub fn split_shipped() -> bool {
    split::split_shipped()
}

/// [`emit_program`] for a `--native-wasm` module: the same unit, written knowing it is compiled
/// to wasm32, so a `#c` binding no `[c] shim` provides is refused by name rather
/// than failing at the wasm link.
///
/// # Errors
/// As [`emit_program`].
pub fn emit_wasm_program(
    data: &Data,
    stores: &Stores,
    expected: &dyn Fn(&str) -> Vec<String>,
) -> Result<String, Refusal> {
    let shape = UnitShape {
        wasm: true,
        ..UnitShape::default()
    };
    emit_program_shaped(data, stores, expected, &shape)
}

/// The comment that ends a function's run of `#line` markers in a unit written with source
/// lines: [`resolve_line_resets`] turns each into a `#line` back to the C file itself.
pub const LINE_RESET: &str = "/*@loft-c-line*/";

/// [`emit_program`] for a debugger: every statement that carries a loft line is preceded by
/// `#line <n> "<its .loft file>"`, so the binary's debug information — the line table gdb,
/// lldb, a profiler and a crash backtrace read — names the loft source, and each function ends
/// with a [`LINE_RESET`] for [`resolve_line_resets`].  Only the debug tier asks for it: a C
/// compiler's own diagnostics then also point at loft lines, which is what a debugger wants and
/// a defect report of the C backend does not.
///
/// # Errors
/// As [`emit_program`].
pub fn emit_program_with_source_lines(
    data: &Data,
    stores: &Stores,
    expected: &dyn Fn(&str) -> Vec<String>,
) -> Result<String, Refusal> {
    let shape = UnitShape {
        source_lines: true,
        ..UnitShape::default()
    };
    emit_program_shaped(data, stores, expected, &shape)
}

/// The unit `c` with each [`LINE_RESET`] turned into `#line <the next line> "<c_path>"`, so the
/// code between the loft functions — their frame wrappers, the tables, `main` — is attributed
/// to the C file it is written in rather than to the last loft line before it.
#[must_use]
pub fn resolve_line_resets(c: &str, c_path: &str) -> String {
    let path = body::c_string(c_path);
    let mut out = String::with_capacity(c.len());
    for (i, line) in c.lines().enumerate() {
        if line.trim() == LINE_RESET {
            let _ = writeln!(out, "#line {} {path}", i + 2);
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Does the program have anything to run — a `main`, or a test?  A program with neither (a
/// library, a file of declarations) compiles to nothing a driver could run.
#[must_use]
pub fn has_entry(data: &Data) -> bool {
    data.def_nr("n_main") < data.definitions() || !test_functions(data).is_empty()
}

/// The program's tests, the way `loft --tests` picks them (@FR-F-Test, C23-D1: the
/// interpreter's run of a program without `main` asks the same question).
fn test_functions(data: &Data) -> Vec<u32> {
    data.program_tests()
}

/// A program without `main` is run as its tests: a C `main` that runs each, catches a failed
/// assert, and exits 1 when any test failed — `loft --tests`'s exit status.
fn emit_tests(
    data: &Data,
    stores: &Stores,
    expected: &dyn Fn(&str) -> Vec<String>,
    shape: &UnitShape,
) -> Result<String, Refusal> {
    let tests = test_functions(data);
    if tests.is_empty() {
        return Err(Refusal {
            function: "main".into(),
            why: "neither a main nor a test".into(),
        });
    }
    emit_tests_shaped(data, stores, &tests, expected, shape)
}

/// The tests `tests` as one C unit whose `main` runs each in turn, or only the one its first
/// argument names — the test runner (`loft test --native` on C, @PLN203 C5) runs every test
/// in a process of its own, so each starts from fresh stores as on the interpreter.  The exit
/// status is 1 when any test that ran failed.
///
/// # Errors
/// The first [`Refusal`].
pub fn emit_tests_of(
    data: &Data,
    stores: &Stores,
    tests: &[u32],
    expected: &dyn Fn(&str) -> Vec<String>,
) -> Result<String, Refusal> {
    emit_tests_shaped(data, stores, tests, expected, &UnitShape::default())
}

/// The releases of the closures the tuple `at` holds, written after it: a test that answers one
/// hands it to nobody.  A tuple with a text, a record or a collection is written into the caller's
/// buffers, hidden parameters, so its function is no test.
fn drop_closure_members(elems: &[Type], at: &str, out: &mut String) {
    for (i, e) in elems.iter().enumerate() {
        match e.base() {
            Type::Function(..) => {
                let _ = write!(
                    out,
                    " loft_drop_closure(cx, {at}.f{i}); loft_free_var(cx, &{at}.f{i}.clos);"
                );
            }
            Type::Tuple(inner) => drop_closure_members(inner, &format!("{at}.f{i}"), out),
            _ => {}
        }
    }
}

/// The C that runs test `d` and releases what it answers: a test hands its answer to nobody, the
/// interpreter drops it, and the store it built would outlive the run.  A function that takes the
/// file's `@ARGS` is handed what follows the selector, as a program's `main` is.
fn test_run_call(data: &Data, d: u32) -> String {
    let (pre, given, post) = if data.def(d).attributes().is_empty() {
        ("", "cx", "")
    } else {
        (
            "loft_ref loft_args = loft_arguments(cx); ",
            "cx, loft_args",
            " loft_free_ref(cx, loft_args);",
        )
    };
    let call = format!("{}({given})", c_name(data, d));
    let run = match data.def(d).returned().base() {
        Type::Reference(..)
        | Type::Vector(..)
        | Type::Hash(..)
        | Type::Sorted(..)
        | Type::Index(..)
        | Type::Radix(..)
        | Type::Trie(..)
        | Type::Enum(_, true, _) => format!("loft_free_ref(cx, {call});"),
        Type::Text(_) => format!("loft_text loft_r = {call}; loft_text_free(cx, &loft_r);"),
        Type::Function(..) => {
            format!(
                "loft_fn loft_r = {call}; loft_drop_closure(cx, loft_r); loft_free_var(cx, &loft_r.clos);"
            )
        }
        Type::Tuple(elems) => {
            let mut ends = String::new();
            drop_closure_members(elems, "loft_r", &mut ends);
            if ends.is_empty() {
                format!("{call};")
            } else {
                format!("__typeof__({call}) loft_r = {call};{ends}")
            }
        }
        _ => format!("{call};"),
    };
    format!("{pre}{run}{post}")
}

/// [`emit_tests_of`] written for `shape`.
fn emit_tests_shaped(
    data: &Data,
    stores: &Stores,
    tests: &[u32],
    expected: &dyn Fn(&str) -> Vec<String>,
    shape: &UnitShape,
) -> Result<String, Refusal> {
    // A failed test `longjmp`s past its frames' frees: the unit keeps the texts they hold
    // (`LOFT_HOLD`) so the halt releases them (loft#2198).
    // The selector in `argv[1]` stands where a program's path stands: it is taken out before
    // `loft_start`, so `arguments()` lists only what follows it — `[]` from the runner, as on
    // the interpreter — and `argv[0]` stays the executable (loft#2905).
    // A per-file build roots what another file can call and what the link names, as a
    // program's build does (`emit_program_counted`).
    let mut keep = std::collections::HashSet::new();
    let unit = if data.per_file && split_units_asked(shape.browser || shape.wasm || shape.fragment)
    {
        let own = tests.first().map_or(u16::MAX, |&t| data.def(t).source);
        let callable = per_file_roots(data, u32::MAX, own);
        let seeded: Vec<u32> = link::seeded_functions(data, stores)
            .into_iter()
            .filter(|d| !tests.contains(d))
            .collect();
        let others: Vec<u32> = callable
            .iter()
            .copied()
            .filter(|d| !tests.contains(d))
            .collect();
        let (out, unwritten) = emit_per_file(data, stores, tests, &others, &seeded, shape)?;
        // One duplicate-name table for every name kept, not one per name.
        let _fn_dups = FnDupsScope::enter(data);
        keep.extend(
            callable
                .iter()
                .filter(|d| !unwritten.contains(d))
                .flat_map(|&d| std::iter::once(c_name(data, d)).chain(place_form::name(data, d))),
        );
        keep.extend(link::seeded_kept());
        out
    } else {
        emit_unit_shaped(data, stores, tests, shape)?
    };
    let mut out = format!("#define LOFT_HALT_RELEASE 1\n{unit}");
    let _ = write!(
        out,
        "\nint main(int argc, char **argv) {{\n    loft_cx *cx = &loft_main_cx;\n    volatile int failed = 0;\n    volatile uint64_t loft_mark = 0;\n    const char *volatile loft_only = loft_test_named(&argc, &argv);\n    loft_bind_tables();\n    loft_start(cx, argc, argv);\n    {}\n    cx->in_test = 1;\n",
        anchor(stores)
    );
    // Each test runs in a wrapper of its own, called through a `volatile` pointer that no
    // compiler inlines through: the test's locals then live in a frame the failed assert's
    // `longjmp` unwinds past, never in `main`'s, where a `setjmp` would leave them clobbered.
    let mut wrappers = String::new();
    for (i, &d) in tests.iter().enumerate() {
        let name = data.def(d).original_name();
        let subs = expected(&name);
        let _ = writeln!(
            out,
            "    if (!loft_only || !strcmp(loft_only, {})) {{",
            body::c_string(&name)
        );
        let call = test_run_call(data, d);
        let _ = writeln!(
            wrappers,
            "static void loft_test_run{i}(loft_cx *cx) {{ {call} }}"
        );
        let run =
            format!("{{ void (*volatile loft_f)(loft_cx *) = loft_test_run{i}; loft_f(cx); }}");
        if subs.is_empty() {
            let _ = writeln!(
                out,
                "    LOFT_FRAMES_RESET();\n    loft_mark = cx->stores_allocated;\n    if (setjmp(cx->test_jmp) == 0) {{ {run} }} else {{ loft_release_stores_since(cx, loft_mark); failed++; fputs(\"FAIL {name}\\n\", stderr); }}",
            );
        } else {
            // Passes only by failing, with one of the expected messages in its own.
            let list: Vec<String> = subs
                .iter()
                .map(|s| format!("loft_lit(cx, {}, {})", body::c_string(s), s.len()))
                .collect();
            let _ = writeln!(
                out,
                "    LOFT_FRAMES_RESET();\n    loft_mark = cx->stores_allocated;\n    {{ const loft_str want[] = {{ {} }};\n      \
                 if (setjmp(cx->test_jmp) == 0) {{ {run} failed++; fputs(\"FAIL {name} (expected to fail)\\n\", stderr); }}\n      \
                 else {{ loft_release_stores_since(cx, loft_mark); if (!loft_failed_with(cx, want, {})) {{ failed++; fputs(\"FAIL {name}\\n\", stderr); }} }} }}",
                list.join(", "),
                subs.len()
            );
        }
        out.push_str("    }\n");
    }
    out.push_str("    if (!failed) loft_leak_report(cx);\n    return failed ? 1 : 0;\n}\n");
    // The wrappers go before `main`, which names them.
    let at = out
        .rfind("\nint main(int argc, char **argv) {")
        .unwrap_or(out.len());
    out.insert_str(at, &format!("\n{wrappers}"));
    // What nothing names is not written; then the split build's units, cut last (B1).
    crate::timeout::checkpoint_phase("codegen-c/drop-unnamed");
    let out = tidy::drop_unnamed_keeping(&out, RUNTIME_END, &keep);
    Ok(units::into_units_exporting(
        &out,
        RUNTIME_END,
        &keep,
        shipped_parts(),
    ))
}

/// Does a value of type `tp` hold, at some depth, another value of its own type?  Such data
/// nests as deep as it is built or read, so walking it recursively needs more than one stack.
/// A stored `reference<T>` is not followed: a render writes a marker for it, not its target.
fn type_nests(stores: &crate::database::Stores, tp: u16) -> bool {
    fn reaches(
        stores: &crate::database::Stores,
        tp: u16,
        target: u16,
        seen: &mut Vec<u16>,
    ) -> bool {
        use crate::database::Parts;
        let Some(t) = stores.types.get(tp as usize) else {
            return false;
        };
        let mut next: Vec<u16> = match &t.parts {
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => {
                fields.iter().map(|f| f.content).collect()
            }
            Parts::Enum(variants) => variants.iter().map(|(v, _)| *v).collect(),
            Parts::Vector(c)
            | Parts::Array(c)
            | Parts::Sorted(c, _)
            | Parts::Ordered(c, _)
            | Parts::Hash(c, _)
            | Parts::Index(c, _)
            | Parts::Radix(c, _)
            | Parts::Trie(c, _)
            | Parts::ChildRec(c) => vec![*c],
            _ => Vec::new(),
        };
        next.retain(|&c| c != u16::MAX);
        for c in next {
            if c == target {
                return true;
            }
            if !seen.contains(&c) {
                seen.push(c);
                if reaches(stores, c, target, seen) {
                    return true;
                }
            }
        }
        false
    }
    reaches(stores, tp, tp, &mut Vec::new())
}
