// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model (Value/Type/Data)

//! Hold all definitions
//! Those are the combinations of types, records, and routines.
//! Many definitions can hold fields of their own, a routine
//! has parameters that behave very similarly to fields.
//!
//! This file holds [`Data`], the whole program, with its creation, rollback and pass caches, and
//! the adding of definitions.  The rest is under `data/`, one subject a file:
//! - what a program is made of: `value` (the nodes), `types`, `deps` (what a type borrows),
//!   `layout` (what a type occupies), `definition`;
//! - finding a definition: `def_index` (by name), `lookup`, `sources`, `imports` (what a source
//!   may name), `operators`, `functions` (by receiver and overload), `drivers` (C libraries);
//! - what a definition holds or is made from: `fields`, `interfaces`, `instances`, `drops`;
//! - text for a user or a dump: `names`.

// These structures are rather inefficient right now, but they are the basis
// for a far more efficient database design later.
#![allow(dead_code)]

use crate::diagnostics::{Level, diagnostic_format};
use crate::lexer::Lexer;

// Re-export Position so external consumers (tests, integrations) can
// construct / pattern-match positions without depending on the private
// `lexer` module.
pub use crate::lexer::Position;
use std::collections::{HashMap, HashSet};
use std::fmt::Debug;

mod body;
mod def_index;
mod definition;
mod deps;
mod drivers;
mod drops;
mod fields;
mod functions;
mod imports;
mod instances;
mod interfaces;
mod layout;
mod lookup;
mod names;
mod operators;
mod other_files;
mod own_names;
mod sources;
mod types;
mod value;

pub use body::{Bodies, Body};
pub(crate) use def_index::DefIndex;
pub use definition::*;
pub use deps::*;
pub use layout::*;
pub use other_files::*;
pub use types::*;
pub use value::*;

static OPERATORS: &[&str] = &[
    "OpAdd", "OpMin", "OpMul", "OpDiv", "OpRem", "OpPow", "OpNot", "OpBitNot", "OpLand", "OpLor",
    "OpEor", "OpSLeft", "OpSRight", "OpEq", "OpNe", "OpLt", "OpLe", "OpGt", "OpGe", "OpAppend",
    "OpConv", "OpCast",
];

/// Is the operator definition `name` a member of the family `op` (`OpNe` → `OpNeInt`, `OpNeRef`)?
/// A member is the family's name followed by its type's, which starts with a capital letter, or
/// the family's name alone.  A plain prefix test also took `OpNewRecord` into `!=`, `OpRemove…`
/// into `%`, `OpLength…` into `<=` and `OpGet…` into `>=`, where an operand that fitted their
/// first parameters reached them: `p != 1` built a record.
fn op_family_member(name: &str, op: &str) -> bool {
    name.strip_prefix(op)
        .is_some_and(|rest| rest.chars().next().is_none_or(char::is_uppercase))
}

pub static I32: Type = Type::Integer(IntegerSpec::signed32());

/// Full-width integer (post-2c, 8 bytes, i64 range up to u32::MAX bound).
/// Produced by the parser when it sees `long`, `integer limit(..., > i32::MAX)`,
/// or an integer literal whose magnitude exceeds i32::MAX.  At rest: i64.
///
/// Phase 2c round 10c — replaces the former `Type::Long` variant.  The `max`
/// field can't hold full i64::MAX (it's u32), so u32::MAX is used as a
/// "wide" sentinel; all downstream code just observes "max - min >= 256"
/// and picks 8-byte storage.
pub static I64: Type = Type::Integer(IntegerSpec::wide());

/// @PLN22 Phase 2 — source numbering: `STD_SOURCE` (0) = the stdlib prelude AND
/// the home of program-global synthetic wrappers (`__tuple<…>`, `__fn_ref`,
/// `main_vector<…>`); `MAIN_SOURCE` (1) = the user's main program; 2.. = imported
/// libraries.  The main file gets its OWN source (not the prelude's) so a user
/// definition can shadow a prelude name — bare names resolve current-source-first
/// with a fallback to `STD_SOURCE`, while `std::Name` reaches the prelude.
pub const STD_SOURCE: u16 = 0;
/// See [`STD_SOURCE`] for the full source-numbering scheme.
pub const MAIN_SOURCE: u16 = 1;
/// The block name of a field read of an OPEN generic instance (`Parser::TV_FIELD`, @PLN165
/// D5): `[Int(open instance), Int(field), receiver]`, lowered per instance.  Named here so a
/// lower layer can recognise one without naming the parser.
pub const TV_FIELD: &str = "tvfield";
/// The block of a call to an overload set that each generic's instance decides
/// (`Parser::TV_SELECT`).
pub(crate) const TV_SELECT: &str = "tvselect";

/// One source's name-visibility summary, for `--show-resolution`.
pub struct SourceView {
    pub nr: u16,
    /// Display name: the file the source's definitions came from, or the library
    /// name a `use` bound it under.
    pub name: String,
    /// Definitions whose own source this is.
    pub defined: usize,
    /// Names REACHABLE from this source — its own plus every import alias.  The gap
    /// between the two columns is what an import buys, and an import fault shows up
    /// here as the gap closing.
    pub visible: usize,
}

/// One import alias: a name reachable from `into_source` whose definition lives in
/// `from_source`.  Derived from `def_names` rather than from the import log, so the
/// section reports what the table ACTUALLY holds — which is the thing that went
/// missing when a rebuild could not reproduce it.
pub struct AliasView {
    pub name: String,
    pub into_source: u16,
    pub from_source: u16,
    pub def_nr: u32,
}

/// One applied import, retained so a `def_names` rebuild can replay it.
/// `name` is `None` for a wildcard `use lib;` / `use lib::*`, or
/// `Some((name, bind))` for a selective `use lib::name [as bind]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppliedImport {
    pub lib_source: u16,
    pub into_source: u16,
    pub name: Option<(String, String)>,
    /// `pub use`: what this import binds passes on to whoever imports
    /// `into_source`.  A plain `use` binds for `into_source`'s own use only (@C98).
    pub public: bool,
}

pub use crate::narrow::{IntegerSpec, NarrowIntKind};

#[derive(PartialEq, Debug)]
pub enum Context {
    Argument,
    Reference,
    Result,
    Constant,
    Variable,
}

pub use crate::c_libs::CLibrary;

/// The answer to [`Data::lazy_fetch_drivers`], kept beside the definition count
/// that produced it.
///
/// **Clones EMPTY, on purpose.** `Data` is `Clone` and the REPL clones it to take
/// a savepoint; the copy's definitions then diverge from the original's, so
/// carrying an answer across would key it to a program it was not computed from.
/// An empty cache costs one walk and cannot be wrong.
#[derive(Default)]
struct LazyDriverCache(
    #[allow(clippy::type_complexity)]
    std::sync::Mutex<Option<(usize, std::result::Result<Vec<(String, u32)>, String>)>>,
);

impl Clone for LazyDriverCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

/// The answer to [`Data::op_sets`], kept beside the definition count that produced it.
///
/// Keyed by COUNT rather than computed once, because the first question arrives while
/// the definition table is still growing: pinning the answer to that moment made every
/// later question a miss (measured: 7.5 M rebuilds over the script corpus).
/// The count settles before the analysis phase, so re-keying costs a handful of builds
/// and then hits for the rest of the run.
///
/// **Clones EMPTY, on purpose** — same reason as [`LazyDriverCache`]: a clone's
/// definitions diverge from the original's, and a count alone cannot tell two tables of
/// equal size apart.
#[derive(Default)]
struct OpSetCache(
    #[allow(clippy::type_complexity)]
    std::sync::Mutex<Option<(usize, std::sync::Arc<crate::op_sets::OpSets>)>>,
);

impl Clone for OpSetCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

/// The answer to [`Data::is_name_only`], kept beside the definition count that produced it —
/// the [`OpSetCache`] shape, for its reasons: the table is still growing when the first
/// question arrives, and a clone's definitions diverge, so a clone starts EMPTY.
#[derive(Default)]
struct NameOnlyCache(std::sync::Mutex<Option<(u32, std::sync::Arc<HashSet<u32>>)>>);

impl Clone for NameOnlyCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

/// `@PLN226` — a pass's memo or scratch about THIS program, kept with it rather than in a
/// thread-local: a thread-local outlived the program it was about, and the next program a
/// process compiled read its answers by the same definition numbers and addresses.  Behind a
/// lock, so the `Data` stays shareable with the threads that read it; each access is one short
/// closure, never held across a call that asks again.  A clone starts EMPTY, as [`OpSetCache`]
/// does: its definitions diverge from the original's.
#[derive(Default)]
pub struct PassCell<T: Default>(std::sync::Mutex<T>);

impl<T: Default> Clone for PassCell<T> {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl<T: Default> PassCell<T> {
    /// Run `f` on the cell's value.
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        f(&mut self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))
    }
}

/// `@PLN226` — a pass's memo that holds only inside a SPAN: [`Self::open`] sets it and answers a
/// guard that puts the previous value back when dropped, so a nested span leaves the outer one
/// intact.  The guard keeps a handle, not the `Data`, so the code inside the span may still
/// borrow the `Data` mutably; each span's own doc says why no body it reads changes inside it.
/// Held without naming the pass's type, as [`PassAny`] is: the core layer names no higher one
/// (`tests/extraction_hygiene.rs`).  A clone of the `Data` starts it empty, as [`PassCell`] does.
#[derive(Default)]
pub struct ScopedCell(std::sync::Arc<std::sync::Mutex<ScopedSlot>>);

/// A [`ScopedCell`]'s value and the boxes of spans that ended: a span that opens again takes a
/// spare of its type and writes its value into it, so a pass that opens one span per function
/// allocates its box once, not once per function.
#[derive(Default)]
pub struct ScopedSlot {
    open: Option<Box<dyn std::any::Any + Send>>,
    spare: Vec<Box<dyn std::any::Any + Send>>,
}

impl Clone for ScopedCell {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl ScopedCell {
    /// Run `f` on the open span's value, `None` outside any span.
    ///
    /// # Panics
    /// When one memo is read as two types: each field has one pass, which names one type.
    pub fn with<T: 'static, R>(&self, f: impl FnOnce(Option<&mut T>) -> R) -> R {
        let mut slot = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(slot.open.as_mut().map(|v| {
            v.downcast_mut::<T>()
                .expect("a span memo is read as the one type its pass names")
        }))
    }

    /// Run `f` on a [`Lazy`] span's value, computing it with `make` on the span's first read.
    /// Outside any span, and while `make` runs (a read it makes itself), `f` sees `None`: the
    /// caller answers as it does with no span open.  Only a span whose code holds the `Data`
    /// shared may be lazy — its bodies are the same at its first read as at its opening.
    ///
    /// # Panics
    /// When one memo is read as two types, as [`Self::with`].
    pub fn with_lazy<T: Send + 'static, R>(
        &self,
        make: impl FnOnce() -> T,
        f: impl FnOnce(Option<&mut T>) -> R,
    ) -> R {
        let pending = self.with(|m: Option<&mut Lazy<T>>| match m {
            Some(l @ Lazy::Pending) => {
                *l = Lazy::Computing;
                true
            }
            _ => false,
        });
        if pending {
            let value = make();
            self.with(|m: Option<&mut Lazy<T>>| {
                if let Some(l) = m {
                    *l = Lazy::Ready(value);
                }
            });
        }
        self.with(|m: Option<&mut Lazy<T>>| match m {
            Some(Lazy::Ready(v)) => f(Some(v)),
            _ => f(None),
        })
    }

    /// Open a span holding `value` until the answered guard drops.
    pub fn open<T: Send + 'static>(&self, value: T) -> ScopedSpan {
        let mut slot = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let boxed: Box<dyn std::any::Any + Send> =
            match slot.spare.iter().rposition(|b| b.is::<T>()) {
                Some(at) => {
                    let mut b = slot.spare.swap_remove(at);
                    if let Some(v) = b.downcast_mut::<T>() {
                        *v = value;
                    }
                    b
                }
                None => Box::new(value),
            };
        let prev = slot.open.replace(boxed);
        drop(slot);
        ScopedSpan {
            cell: self.0.clone(),
            prev,
        }
    }
}

/// A span value computed on its first read ([`ScopedCell::with_lazy`]): a phase that never
/// asks pays nothing for it.
pub enum Lazy<T> {
    /// Opened, not yet read.
    Pending,
    /// Being computed; a read from inside the computation answers as no span would.
    Computing,
    Ready(T),
}

/// The open span of a [`ScopedCell`]; dropping it restores the value the span replaced.
#[must_use]
pub struct ScopedSpan {
    cell: std::sync::Arc<std::sync::Mutex<ScopedSlot>>,
    prev: Option<Box<dyn std::any::Any + Send>>,
}

impl Drop for ScopedSpan {
    fn drop(&mut self) {
        let prev = self.prev.take();
        let mut slot = self
            .cell
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(ended) = std::mem::replace(&mut slot.open, prev) {
            slot.spare.push(ended);
        }
    }
}

/// A per-program memo of a pass above the core layer, held by `Data` without naming the pass's
/// type: the core layer names no higher one (`tests/extraction_hygiene.rs`).  The pass names
/// its type at each use, and the first use makes it `T::default()`; a clone of the `Data`
/// starts it empty, as a [`PassCell`] does.
#[derive(Default)]
pub struct PassAny(std::sync::Mutex<Option<Box<dyn std::any::Any + Send>>>);

impl Clone for PassAny {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PassAny {
    /// Run `f` on the memo, made `T::default()` on first use.
    ///
    /// # Panics
    /// When one memo is read as two types: each field has one pass, which names one type.
    pub fn with<T: Default + Send + 'static, R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let mut slot = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let memo = slot.get_or_insert_with(|| Box::new(T::default()));
        f(memo
            .downcast_mut::<T>()
            .expect("a pass memo is read as the one type its pass names"))
    }
}

/// The suffix [`Data::retire_def_name`] gives a definition taken out of the name index.  A
/// retired definition is still the one at its number: [`Data::def_identity`] reads the name it
/// was declared under.
pub const RETIRED: &str = "_retired";

/// C23-R7 — what a made definition's name index key ends in: a `#` no identifier a program
/// writes can hold, so a written name never reaches the compiler's definition.
pub const MADE_KEY: &str = "#made";

/// The name index key of a definition named `name`, made by the compiler when `made`.
#[must_use]
pub fn made_key(name: &str, made: bool) -> std::borrow::Cow<'_, str> {
    if made {
        std::borrow::Cow::Owned(format!("{name}{MADE_KEY}"))
    } else {
        std::borrow::Cow::Borrowed(name)
    }
}

/// [`Data::params_elsewhere`]'s kinds: the parameters a function reassigns whole.
pub const PARAMS_REASSIGNS: u8 = 0;
/// … rebinds to a store it owns.
pub const PARAMS_REBINDS_OWNED: u8 = 1;
/// … writes whole (a reassignment, or a record copied into a `&` place).
pub const PARAMS_WHOLE_WRITES: u8 = 2;

/// When and how a function's text answer got a buffer of its caller's after the second pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LateText {
    /// The round of `Parser::after_pass2`'s loop that gave it, from 1.
    pub round: u16,
    /// The buffer's place among the parameters.
    pub attr: u16,
    /// The parameters the answer borrowed before.
    pub borrows: Vec<u16>,
}

impl LateText {
    /// As a header's `@fact` holds it: `<round> <place> <borrowed parameter>…`.
    #[must_use]
    pub fn encode(&self) -> String {
        let mut out = format!("{} {}", self.round, self.attr);
        for b in &self.borrows {
            out.push(' ');
            out.push_str(&b.to_string());
        }
        out
    }

    /// [`Self::encode`] read back; `None` for a text that is not one.
    #[must_use]
    pub fn decode(text: &str) -> Option<Self> {
        let mut parts = text.split(' ').map(|n| n.parse::<u16>().ok());
        let round = parts.next()??;
        let attr = parts.next()??;
        let borrows = parts.collect::<Option<Vec<u16>>>()?;
        Some(Self {
            round,
            attr,
            borrows,
        })
    }
}

#[allow(dead_code)]
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone)]
/// The immutable data of a parsed loft program
pub struct Data {
    pub definitions: Vec<Definition>,
    /// The IR of each definition, under its number.
    pub bodies: Bodies,
    /// @PLN244 — the coding standard's census sites the parser found (`crate::cs_census`);
    /// empty unless `LOFT_CS_CENSUS` is set.
    pub cs_sites: Vec<crate::cs_census::Site>,
    /// `@FR-D-Function` — the functions a text, a `JsonValue` or a store file can name, each
    /// under its type ([`Self::function_slot_name`]).
    pub functions_by_type: Vec<(String, u32)>,
    /// The structural limits this program is compiled under (`crate::limits::Limits`): the
    /// defaults, or lowered by a test.
    pub limits: crate::limits::Limits,
    /// Parsing continues against this `Data` after it is compiled — the REPL, the debugger,
    /// live reload, a host calling functions by name.  A whole-program rewrite that changes
    /// a SIGNATURE (`value_record::rewrite_program`, `@FR-R-ValueRecord`) runs only on a
    /// closed program: a later parse would type a call by the rewritten signature, and a
    /// caller outside loft would read a record the function no longer returns.
    pub open_world: bool,
    /// `@FR-R-InlineLeaf`, the lambda clause: an open program built for the native live tier
    /// still inlines its LAMBDA LITERALS.  A lambda is written inside the function that calls
    /// it, so an edit replaces both and an inlined copy is never stale; a debugger session,
    /// which wants the lambda's own lines, never sets this.  Set by the native build path
    /// alone.
    pub inline_open_lambdas: bool,
    /// A per-file build (`@PLN249`): each used file is compiled against its header, so a
    /// fact a file's header carries — a function's signature, its hidden parameters — is
    /// decided from that file alone, never from the files that use it.
    pub per_file: bool,
    /// @PLN249 B5 — the functions placed from a header (`headers::place`) that have a loft
    /// body in their own file: a declaration carries no code, so [`Data::has_loft_body`]
    /// reads this for them.
    pub bodied_elsewhere: crate::fxhash::FxHashSet<u32>,
    /// `@FR-E-Place` — a function here whose written place a function of a file built apart
    /// moves: the place follows its element only where that body is at hand
    /// (`parser::place_follow`), so the program is built whole.
    pub whole_only: Option<String>,
    /// @PLN249 — the keyed collection types the placed files' functions hold
    /// (`headers::Header::keyed`): no placed body is parsed here to register them, so the
    /// layout registers these (`typedef::fill_all`).
    pub placed_keyed: Vec<Type>,
    /// @PLN250 — the functions the header sweep read with a loft body.  On the body sweep a
    /// caller can reach one before its body is read, and asks it as a parsed one
    /// ([`Data::loft_defined`], [`Data::is_native_callee`]): a body read later in the same
    /// walk is a body all the same (`@FR-F-Order`).
    pub bodied_ahead: crate::fxhash::FxHashSet<u32>,
    /// @PLN251 — the walks that have ended, for [`Data::row`] (`crate::rows`).
    pub(crate) rows: crate::rows::Rows,
    /// @PLN249 B10d — the files this program placed from their headers: their header is the
    /// one it read, never one it writes, as the facts of their bodies are not here.
    pub placed_sources: HashSet<u16>,
    /// @PLN249 — the parameters each of [`Self::bodied_elsewhere`]'s functions writes through,
    /// from its header (`headers::Header::writes`); absent is none.
    pub written_elsewhere: HashMap<u32, HashSet<u16>>,
    /// @PLN249 B18 — the functions each of [`Self::bodied_elsewhere`]'s functions calls, by
    /// key, from its header (`headers::Header::calls`; resolved by `headers::placed_calls`).
    pub calls_elsewhere: HashMap<u32, Vec<String>>,
    /// @PLN249 B18 — the sources of the files a job builds as one member of a `use` cycle by
    /// itself (`per_file::lone_member`): a partner placed before such a file declared its
    /// functions names them by a late mark (`headers::bind_late`).
    pub lone_sources: Vec<u16>,
    /// @PLN249 B18 — each function the body sweep walks in mention order: where its item
    /// starts (line, column) and the names its body mentions (`walk_order::walk_rank`).  A
    /// header carries them (`Header::mentions`), so a job that places a file its member reaches
    /// back from walks the groups the whole program walks.
    pub walk_marks: HashMap<u32, (u32, u32, Vec<String>)>,
    /// @PLN249 B10 — what each of [`Self::bodied_elsewhere`]'s functions answers, as its body's
    /// return class (`use_analysis::return_ownership`) and how it delivers a heap answer
    /// (`use_analysis::heap_return_delivery`), from its header (`headers::Header::returns`,
    /// encoded by `use_analysis::own_code` and `use_analysis::delivery_code`).
    pub returns_elsewhere: HashMap<u32, (u8, u16, u8)>,
    /// @PLN249 B18 — how many parameters each function has before its body is read: the
    /// header sweep's signature, `__retbuf` and `#break` flags included, without the buffers
    /// a body adds (`text_return`, `ref_return`).  A call read before the body hands that many;
    /// a function placed from its header has them all, and a lone job's walk shows a caller
    /// only these while the whole program's walk would not have read the callee yet
    /// (`headers::Header::declared`, `Parser::walks_later`).
    pub declared_attrs: HashMap<u32, u16>,
    /// @PLN253 — the borrows of each function's return as the body sweep left them
    /// ([`Self::note_swept_borrows`]); for a function placed from its header, only where its
    /// final return has others (`headers::Header::swept`).
    pub swept_borrows: HashMap<u32, Vec<u16>>,
    /// The functions whose text answer got its hidden buffer after the second pass
    /// (`Parser::targeted_tret_promotion`): a header names them (`scopes::FACT_LATE_TEXT`).
    pub late_text: HashMap<u32, LateText>,
    /// For each of [`Self::late_text`] placed from its header and not yet given its buffer:
    /// the buffer's parameter and the return type that borrows it ([`Self::withhold_late_text`]).
    pub withheld_text: HashMap<u32, (Attribute, Type)>,
    /// The body and variables of each template before a call in it took a late text buffer
    /// ([`Self::late_text`]).  Its instances were made from that body, so its header holds it.
    pub templates_before_late_text: HashMap<u32, (Value, crate::variables::Function)>,
    /// @PLN249 B10 — per function of [`Self::bodied_elsewhere`], the parameters its body
    /// reassigns whole (`parser::callee_param_reassigns`), rebinds to a store it owns
    /// (`parser::callee_param_rebinds_owned`) and writes whole (`callee_param_whole_writes`),
    /// from its header (`headers::Header::params`); absent is none.
    pub params_elsewhere: HashMap<(u32, u8), HashSet<u16>>,
    /// @PLN249 B10 — the functions of [`Self::bodied_elsewhere`] that never mint the store
    /// they answer (`use_analysis::never_mints`), from their header.
    pub never_mints_elsewhere: HashSet<u32>,
    /// @PLN249 B10 — every other body fact of [`Self::bodied_elsewhere`]'s functions, by name
    /// (`scopes::placed_facts`), from their headers: `scopes::placed_fact` reads it.
    pub facts_elsewhere: HashMap<(u32, &'static str), String>,
    /// @PLN249 B10 — the facts of a function placed from its header whose body as parsed
    /// answered otherwise than its final body (`None`: absent), read before the scope pass.
    pub parsed_facts_elsewhere: HashMap<(u32, &'static str), Option<String>>,
    /// The scope pass has started: a carried fact is read as the final body answers it.
    pub scoped: bool,
    /// `@FR-Op-Compound` (VP-Q1, ruling QR): the parameters a body writes with `⊕=`, keyed
    /// (function, attribute index) to the operator spelled, marked on the first pass so a call
    /// met before its callee's body still knows them.  A variant-typed place handed to such a
    /// struct-enum parameter is refused at the call (`refuse_variant_for_compound_param`).  In
    /// `Data` because a header carries it (@PLN249 B10).
    pub compound_place_params: HashMap<(u32, usize), String>,
    /// @PLN249 B6 — the generic templates placed from a header with their body: final from
    /// the start, so an instance made from one is never rebuilt from a later pass's body.
    pub final_templates: HashSet<u32>,
    /// `@FR-R-TailSelf` — the functions (and generic instances) whose source shape the parser
    /// found calling itself in tail position and admitted as a jump, so it warned nothing.
    /// The pass asserts it finds a tail call in each of their lowered bodies: one it cannot
    /// find would stay a call that nothing warned about (`opt::tail_self::rewrite_program`).
    pub tail_self_admitted: HashSet<u32>,
    /// @PLN249 B10 — the `Parse` facts (`scopes::placed_facts::Phase`) of this program's own
    /// functions, taken before the scope pass, and whether they were.
    pub parse_facts: HashMap<(u32, &'static str), String>,
    /// @PLN253 B12 — the return class, off its body as parsed, of each function on a circle of
    /// calls through more than one file, and whether the scope pass still answers every ask
    /// about one from it (`use_analysis::pin_return_classes`).
    pub pinned_classes: HashMap<u32, (u8, u16)>,
    pub class_pinned: bool,
    /// The return class of each function that calls itself as the scope pass left its body,
    /// encoded alike: what every ask after the pass answers
    /// (`use_analysis::unpin_return_classes`).
    pub settled_classes: HashMap<u32, (u8, u16)>,
    pub parse_facts_taken: bool,
    /// @PLN249 B10 — what each function reorders, moves and grows through its parameters,
    /// for a header (`parser::walk_position`, `scopes::placed_facts::FACT_WALK_EFFECTS`):
    /// taken by the walk pass when a header is written.
    pub walk_effects: HashMap<u32, String>,
    /// `@FR-E-Place` — what the files of this process ask of other files' functions, and answer
    /// of their own (`parser::place_follow::list_forms`).
    pub asks: Asks,
    /// `@FR-L-Escape` — in a per-file build, each closure a file read here writes into a function
    /// field, by field and file, once the fields are settled (`Parser::settle_field_fills`).
    pub field_fills: Vec<FieldFill>,
    /// Those of the files placed from their headers, until then.
    pub placed_fills: Vec<FieldFill>,
    /// @PLN249 B6 — the bodies that travel ([`Self::body_travels`]) as the parse left them,
    /// with their variable tables: what a header carries for them.
    pub parse_bodies: HashMap<u32, (Value, crate::variables::Function)>,
    /// @PLN249 B6 — the travelling bodies of functions placed from a header that are compiled
    /// in their own unit (not a generic template, whose body is its `code`): a caller copies
    /// one from here.
    pub bodies_elsewhere: HashMap<u32, (Value, crate::variables::Function)>,
    /// The functions a body that travels names ([`Data::body_travels`], [`Data::note_copied_callees`]):
    /// another file's unit holds a copy of that body, so it calls them, private or not.
    pub copied_callees: HashSet<u32>,
    /// @PLN249 — a file placed from a header calls a store loader in one of its bodies
    /// (`headers::Header::loads`): the program makes the upgrade drain and its fill functions,
    /// which that file's own build calls, as it would for a caller parsed here.
    pub loads_elsewhere: bool,
    /// @PLN249 — of the functions placed from a header, what each answers through its hidden
    /// return buffer (`headers::Header::buffers`, the `headers::BUFFER_*` bits); absent is
    /// nothing.
    pub buffers_elsewhere: HashMap<u32, u8>,
    /// @PLN249 — of the functions placed from a header, what each fn-carrying parameter's body
    /// does with it, by `(function, parameter)` (`headers::Header::closure_params`): bit 1 the
    /// body only calls it, bit 2 it hands it back or only calls it (`scopes::closure_keep`).
    /// A placed function's parameter missing here is read as escaping.
    pub closure_params_elsewhere: HashMap<(u32, u16), u8>,
    /// The closure-record attributes that SHARE a captured vector, by `(record, attribute)`,
    /// with the vector's type.  `closure_attr_type` stores such a capture as a 12-byte `DbRef`
    /// spelled `Reference(element)` — the spelling a shared RECORD capture has too — so the
    /// drop cascade reads this to walk the vector rather than release one element-typed
    /// record at the vector's slot (loft#1606).  A keyed collection is spelled the same way and is
    /// kept here too: its records' hooks are the author's to run (`@FR-H-Drop-Not`), so the cascade
    /// passes over it.  A placed file's come from its header
    /// (`headers::Header::shared`): a closure record is a declaration, the fact is its body's.
    pub closure_shared_vectors: std::collections::HashMap<(u32, String), Type>,
    /// The whole-program rewrites (`compile::close_program`) have run on this `Data`.  They
    /// read facts the scope pass leaves on each function that the program cache's image does
    /// not carry (scopes, loops, intervals), so a program is closed BEFORE its image is taken
    /// and a warm load marks the decoded `Data` closed rather than closing it a second time
    /// from a degraded table (loft#1858).
    pub program_closed: bool,
    /// The fault sites `LOFT_LEDGER` instrumented when the program was closed, indexed by
    /// the site number each instrumented call passes (`opt::ledger_sites`, @PLN201).  Empty
    /// in every other run.
    pub ledger_sites: Vec<crate::ledger::Site>,
    /// Definitions below this number have had their parse unit finished and their cascades
    /// synthesized, so what their fn FIELDS hold is known ([`Self::fn_field_record`]).  A
    /// field's closure record is learned while the parse meets the lambda written into it, so
    /// during that parse the answer grows; [`Self::owns_droppable`] steers parse-time
    /// lowerings that must answer alike in both passes, and asks it only for a settled host.
    pub fn_fields_settled: u32,
    /// The run this program is compiled for OBSERVES function entries — `loft test`'s
    /// coverage, which counts a function covered when a call enters it.  A rewrite that
    /// removes calls (`leaf_inline::rewrite_program`, `@FR-R-InlineLeaf`) leaves them alone
    /// here, as it does in an `open_world` program, so the report names what the tests call.
    pub observes_entries: bool,
    /// Per function, the positions of the `&` arguments it may replace while the caller walks
    /// them (`@FR-I-Replace`; `Parser::isolate_replaced_walk_sources`'s map, its fixpoint over
    /// calls included).  Read by the store checker (@PLN237 H4), which marks a caller's walk over
    /// such an argument as reading what replaced it.  Kept in memory only: no image carries it.
    pub walk_replaced: HashMap<u32, Vec<u16>>,
    /// @PLN133 S9 — the lazy drivers, answered once per definition set.
    ///
    /// [`Data::lazy_fetch_drivers`] walks every definition, and it is asked on
    /// the MISS path — the one place @PLN129 measures in queries per lookup, so
    /// a per-miss scan of the whole program is exactly the cost that feature
    /// exists not to pay.
    ///
    /// Keyed on the definition COUNT rather than answered once and for all: the
    /// REPL and the debugger parse fresh sources into a live `Data`, so a driver
    /// can appear after a lookup has already asked. Parsing only appends, so the
    /// count is a sufficient witness — and getting this wrong would cache
    /// "no driver" past the point where one exists.
    ///
    /// A `Mutex` rather than a `Cell` because a `par` worker taking its own
    /// fault reads the same `Data` through a shared pointer.
    lazy_drivers: LazyDriverCache,
    /// Index on definitions on name
    def_names: DefIndex,
    /// C23-R7 — the definitions [`Self::add_def`] makes now are the compiler's
    /// ([`Self::add_made`]).
    minting_made: bool,
    use_names: HashMap<String, u16>,
    /// loft#925 — libraries already parsed into this `Data` before the program
    /// parse begins, re-seeded into `use_names` by every [`reset`](Self::reset).
    ///
    /// A `use <lib>` loads the library's file only when `use_names` does not
    /// already name it, and `reset` runs at the start of each parse AND between
    /// the two passes — so ordinarily every pass re-parses every library from
    /// disk.  A caller that has already parsed a set of libraries records them
    /// here (see [`freeze_uses`](Self::freeze_uses)); their `use` then resolves
    /// to the definitions that are already present and no file is read.
    ///
    /// Empty for every ordinary parse, which is what keeps this inert: only a
    /// caller that deliberately seeded a base — `loft test`, sharing one library
    /// parse across the test files that `use` exactly it — ever fills it.
    preloaded_uses: HashMap<String, u16>,
    /// @PLN204 — the sources parsed under the 32-bit regime (`#width 32`, or `LOFT_WIDTH=32`
    /// for every source, the stdlib too): there a plain `integer` is an `i32`, a plain `float`
    /// a `single`, and arithmetic on 32-bit operands stays 32-bit ([`Self::width32`]).
    width32_sources: std::collections::BTreeSet<u16>,
    /// @PLN204 — the generic instances whose TEMPLATE is in a 64-bit source: registered under
    /// the caller's source, their body is the template's, computed in 64 bits
    /// ([`Self::body_width32`]).
    wide_instances: std::collections::BTreeSet<u32>,
    /// Every import that has been applied, so [`rebuild_indices`](Self::rebuild_indices)
    /// can replay it.
    ///
    /// An import is an ALIAS in `def_names` — `(name, importing_source) → def_nr` — and
    /// therefore NOT derivable from `definitions`, each of which knows only its own
    /// source.  A rebuild that reads `definitions` alone silently drops every one, and
    /// the REPL rebuilds on each `savepoint`/`rewind`, so a single rolled-back probe
    /// used to make every `use`d library name unresolvable for the rest of the session
    /// (moros H13's residual: a library call in `eval` answered "couldn't evaluate"
    /// while a same-file call worked).
    ///
    /// Deliberately NOT cleared by [`reset`](Self::reset): a REPL/debugger expression
    /// is parsed as a fresh source that re-declares no `use`, and inheriting the
    /// program's imports is exactly what lets it name the frame's own vocabulary.
    applied: Vec<AppliedImport>,
    /// Every bare `use lib;` as `(importing source, qualifier, the source it bound)`, noted
    /// where the `use` binds.  A bare `use` binds only the qualifier (@C98), so a name of the
    /// library written bare does not resolve; this is what lets that error name the library
    /// and the two cures.  The SOURCE is kept, not re-resolved from the qualifier later: two
    /// packages' modules can share a short name, and the name then answers for whichever
    /// bound it last — which blamed the wrong package for a name it never used.
    bare_uses: Vec<(u16, String, u16)>,
    /// @PLN249 — each qualifier a `use` with a spec or an alias binds, as `(importing source,
    /// qualifier, the source it bound)`: `use math::*;` in a package binds `math::` onto the
    /// module labelled `<pkg>::math`, and `use lib as m;` binds `m::`.  A placed file binds them
    /// again from its header (`headers::aliases_of`); a bare `use` is in `bare_uses`.
    spec_qualifiers: Vec<(u16, String, u16)>,
    /// `@FR-F-Reach` — each library a file reaches directly, as `(into_source, lib_source)`:
    /// every `use` it writes, in any spelling (bare, `as m`, `::(…)`, `::*`), and each library a
    /// file that writes no `use` had loaded for a qualifier it names (`Disp-Trigger`'s
    /// qualifier half).
    reach_edges: Vec<(u16, u16)>,
    /// `@FR-F-Surface` — `(name, source, def)`: an importer's type bound in a file that names it
    /// ([`Self::bind_importer_type`]).  Not an import — a private type is still the library's
    /// own to name — so a rebuild re-applies these beside the import log.
    importer_types: Vec<(String, u16, u32)>,
    /// Names a plain `use` bound in a source, as `source → key → (the def it bound, the
    /// library the import read it from)`: they
    /// serve that source only and are not passed on to whoever imports it; a `pub use`
    /// binding is absent here, so it is (@C98, the rustc rule).  Keyed by the def so a
    /// later local definition of the same name is never hidden.  Rebuilt by
    /// [`replay_imports`](Self::replay_imports) from the `public` flag of each import.
    private_imports: HashMap<u16, HashMap<String, (u32, u16)>>,
    /// The file each source was parsed from, as the parser met it.  A definition written
    /// in a source's own file is never a private import there — adoption can leave a
    /// declaration under the `source` of the file that first NAMED it (@C98).
    source_files: HashMap<u16, crate::lexer::FileName>,
    /// What the parse read of each file (`Lexer::read_files`), noted for the headers it writes.
    pub read_files: HashMap<String, (u64, u64)>,
    /// `@FR-F-Package` — the files whose directives include `#package`, by their canonical
    /// path.  Filled while each file is parsed; read by [`Data::shares_internals`].
    package_files: HashSet<String>,
    /// @PLN199 G0b-2 — the name each library source was loaded under (`use_add`): what a
    /// library artifact names that source's types and functions by ([`Data::source_label`]),
    /// because the source NUMBER depends on the order a program's `use`s load it in.
    source_labels: HashMap<u16, String>,
    /// loft#788 — bare names that MORE THAN ONE import binds, and to different
    /// definitions: `(name, importing_source) → the losing def_nrs`.
    ///
    /// The binding itself is unchanged (first import wins), because the answer
    /// to an ambiguity is not a different winner — it is a question. This
    /// records that there WAS a question, so the site that resolves the bare
    /// name can refuse instead of picking.
    ///
    /// Recorded at import and reported at USE, deliberately. A program where two
    /// packages both export `Chunk` and nobody writes it bare is well-defined
    /// and compiles today; refusing at the `use` line would break it for a
    /// collision it never has (COMPATIBILITY.md — no functioning program
    /// breaks). What is not well-defined is the bare name, and that is exactly
    /// where this is consulted.
    ambiguous: HashMap<(String, u16), Vec<u32>>,
    /// `@FR-F-Hide` — what each file that is being read declares ([`Self::claim_own_names`]):
    /// a wildcard import leaves those names out.
    own_names: HashMap<u16, std::collections::HashSet<String>>,
    /// The names the wildcards left out ([`own_names::HiddenImport`]), for the advice.
    hidden_imports: Vec<own_names::HiddenImport>,
    /// loft#874 — key fields named by a keyed collection that its ELEMENT type does
    /// not have: `(declaring def, attribute nr, element def, the name)`.
    ///
    /// Recorded during `fill_database`, which has no lexer, and reported by
    /// `fill_all`, which does — the same record-here / report-there split
    /// `defer_unknown` uses. Not derivable afterwards: `set_mutable` is the only
    /// place that asks the element for the name, and `Data::attr`'s answer for a
    /// name it cannot find is `usize::MAX` — a not-found sentinel, not an index
    /// into `attributes[…]`.
    unknown_key_fields: Vec<(u32, usize, u32, String)>,
    /// Forward-reference stubs a declaration has upgraded IN PLACE this pass (loft#944).
    ///
    /// Recorded rather than inferred: after the upgrade an adopted stub looks like any
    /// other real def, and a generic template's type VARIABLE also carries
    /// `Type::Unknown` — sweeping by shape rewrote `vector<T>` and broke the stdlib.
    /// Drained by [`Data::resolve_adopted_stubs`] at the end of pass 1.
    adopted_stubs: Vec<u32>,
    /// `@FR-Fact-Twin` — IR-materialised twins (`add_variant_fn`, `_tuple`, `_in`, `@st`) and
    /// their origin definitions.  A twin runs its origin's code, so parse-time designations
    /// (sandbox profiles, loft#2158) carry over through [`crate::twins::Twins::origin_of`].
    pub twins: crate::twins::Twins,
    /// `@PLN239` P4 S7 — the value bodies the parser named (`Parser::fn_value_def`): each a
    /// definition that, for now, calls its origin, paired with that origin.  Drained before
    /// the scope pass ([`crate::variants::fill_value_bodies`]), which gives each the origin's
    /// body with every exit answering in the return buffer.
    pub value_bodies: Vec<(u32, u32)>,
    /// `@FR-F-Ret` — the functions that answer a copy of a part of a parameter, made before their
    /// releases (`answer_copies`): a call of one answers in the buffer it is handed.
    pub copied_answers: crate::fxhash::FxHashSet<u32>,
    /// Current source file
    pub source: u16,
    /// @PLN101 — struct def_nrs declared `value struct`: a value (copy) type stored inline
    /// wherever it lives (record field / vector element already inline out-of-the-box), never
    /// aliased via a DbRef, non-null. A thin marker (a set, not a Definition field — those
    /// serialize) consulted by the few value-semantics chokepoints.
    pub value_structs: HashSet<u32>,
    /// `@FR-H-Removed`, `@C145` — the struct def_nrs a stored `reference<T>` field names,
    /// recomputed at each `fill_all` before the layout (`note_stored_ref_targets`).  A `τ?`
    /// slot of such a `τ` holds `τ` in a record of its own, so a `null` written to the slot
    /// removes the record a reference may name ([`Self::payload_has_home`]).
    pub stored_ref_targets: HashSet<u32>,
    /// The ones only another file of the program names, handed to a library process of a
    /// per-file build (`program_layouts`).
    pub given_ref_targets: Vec<u32>,
    /// `@FR-Op-Conv` — whether the program declares any function named `to_<type>`, an
    /// `operator` or not; `x as T` asks for one only then, so a program without conversions
    /// pays nothing at its casts.
    pub user_operator_conversions: bool,
    /// @PLN196 step 9 (`@FR-L-Upgrade-Source`) — per (struct, field) whose default reads the
    /// record, the paths of the stored fields it reads (`inner.label`).  What `loft layout
    /// accept` records beside the baseline, so a later release that drops one is told which
    /// computed field it came from.  Not part of a program image: only the layout command
    /// reads it, from a fresh parse.
    pub default_sources: std::collections::BTreeMap<(String, String), Vec<String>>,
    /// @PLN196 — the types whose values outlive the program that wrote them, and so must
    /// convert when their layout changes: what a `store_load*` / `store_persist*` /
    /// `swap_world` call hands over (a reload swaps the world, never a frame), every `pub`
    /// type the project declares (a library's user stores those), and every type one of them
    /// holds.  Struct and enum definition numbers.  `None` — not computed, or a store call
    /// whose argument names no concrete type — means every user type counts.  The parser sets
    /// it after pass 2; the release baseline, `loft layout check` and the
    /// `layout-upgrade-refused` warning read it.
    pub surviving: Option<std::collections::BTreeSet<u32>>,
    /// @PLN165 D7 — generic structs refused at their declaration for an irregular self-mention
    /// (`D-Regular`): `instance_def` mints none of them, so closing their fields cannot descend
    /// forever.  A refused program does not run, so this needs no place in the image.
    pub refused_type_templates: HashSet<u32>,
    /// @PLN165 B2 — the bound set each type-variable placeholder stands for, as its sorted
    /// interface names joined with `+` (`"Ordered+Printable"`; `""` unbounded).  A placeholder
    /// is minted per (spelling, bound set), so this is what tells two variables of one bound set
    /// apart from two of different sets when a TEMPLATE is keyed up to renaming
    /// ([`Data::full_spelling`]).  A thin marker, like `value_structs`.
    pub type_var_bound_keys: HashMap<u32, String>,
    used_definitions: HashSet<u32>,
    used_attributes: HashSet<(u32, usize)>,
    /// This definition is referenced by a specific definition, the code is used to update this
    referenced: HashMap<u32, (u32, Value)>,
    /// Static data
    statics: Vec<u8>,
    pub(crate) op_codes: u16,
    /// The next number within each priority class (`OP_HOT`, `OP_NORMAL`, `OP_COLD`) —
    /// `Data::op_code`.
    op_next: [u16; 3],
    possible: HashMap<String, Vec<u32>>,
    pub(crate) operators: HashMap<u16, u32>,
    /// PKG.4: native function symbols — loft function name → Rust symbol path.
    /// Populated when packages with `[native.functions]` are loaded.
    /// Keys are the user-facing loft names (e.g. `save_png`), not the internal
    /// `n_save_png` or `t_8graphics_save_png` forms.
    pub native_symbols: HashMap<String, String>,
    /// PKG.4: native package crate directories — (`crate_name`, `pkg_dir`).
    /// Used to construct `--extern` flags for `rustc`.
    pub native_packages: Vec<(String, String)>,
    /// @PLN24 arc D — every C library a loaded package declares, and whether it
    /// is required or optional.
    ///
    /// Read by the interpreter (which `dlopen`s them so `#c` symbols resolve),
    /// by `--native` (which links or lazily resolves them for the same symbols),
    /// and by the availability query. One parse, one flag, every reader — the
    /// plan counts `N × silence` at exactly these re-assertion sites.
    pub c_libraries: Vec<CLibrary>,
    /// Map from `#native "symbol"` names to the Rust crate that provides them.
    /// Populated when a package declares `[native] crate` in loft.toml.
    /// Used by native codegen to emit `crate::symbol(args)` calls.
    pub native_symbol_crates: HashMap<String, String>,
    /// loft#907 — `#native "symbol"` → the Rust fn that actually carries loft's
    /// C-ABI for it, for the libraries where the two names DIFFER.
    ///
    /// A library registers its implementations by loft symbol
    /// (`loft_register_bridges! { "S" => X__loft_bridge }`), and that mapping is
    /// free to name an `X` other than `S`.  The interpreter follows it; native
    /// codegen used to link the C symbol literally called `S`, so a remapped
    /// symbol bound a *different* function — whatever else the library happened
    /// to export under that name — and marshalled the call into it.  Filled by
    /// [`crate::extensions::resolve_native_impl_symbols`] from the loaded
    /// cdylibs' own registrations, so both backends resolve through one fact.
    /// Absent key = the names agree (the common case, nothing to redirect).
    pub native_impl_symbols: HashMap<String, String>,
    /// lib_plan-29 W1c: WASM bridge package directories — (`crate_name`,
    /// `pkg_dir`).  Populated from each loaded package's `[wasm.bridge].crate`.
    /// The `--html` driver builds `<pkg_dir>/wasm/` to a
    /// `wasm32-unknown-unknown` rlib and links it via `--extern`.
    pub wasm_bridge_packages: Vec<(String, String)>,
    /// lib_plan-29 W1c: WASM bridge routes — loft `#native` symbol
    /// (e.g. `n_load_png`) → `(crate_name, bridge_fn)`.  Read by
    /// `host_imports` and `extensions`.
    pub wasm_bridge_routes: HashMap<String, (String, String)>,
    /// lib_plan-29 W2: absolute paths to per-library JS host-imports
    /// files (resolved from `[wasm.bridge].host_js` relative to each
    /// package root).  The `--html` driver reads each file and
    /// concatenates it into the HTML preamble; the bundled JS pushes
    /// a registration callback onto `globalThis.LOFT_WASM_EXTENSIONS`
    /// which the preamble dispatches after `buildLoftImports` returns.
    pub wasm_bridge_host_js_files: Vec<String>,
    /// @PLN146 F5 — the `[[font]]` declarations of every package reached by a
    /// `use`, in resolution order.  A library that draws its own text declares the
    /// font it draws with, and the `--html` driver brings each one into the page
    /// (`crate::html_fonts`).  The entry program's own manifest is read by the
    /// driver rather than collected here, because a main script's package is never
    /// resolved as a library.
    pub declared_fonts: Vec<crate::manifest::FontDecl>,
    /// @PLN146 F4 — the `[[embed]]` declarations of every package reached by a
    /// `use`, in resolution order.  Each carries the directory of the manifest that
    /// declared it, so a library's file is found in the LIBRARY rather than wherever
    /// the consumer happens to build (`crate::html_embed`).  The entry program's own
    /// manifest is read by the driver, for the same reason `declared_fonts` says.
    pub declared_embeds: Vec<crate::manifest::EmbedDecl>,
    /// Plan-06 phase 5b' (DESIGN.md D12) — lazy caller-graph cache.
    /// Maps callee def_nr → list of caller def_nrs.  Built once on
    /// first `callers_of` call by walking every user fn's body and
    /// collecting `Value::Call` edges.  `OnceLock` (not RefCell) so
    /// `Data` stays `Sync` — required because tests park `Data` in
    /// a process-wide `OnceLock<(Data, Stores)>` and parallel
    /// workers read from a `&Data` across threads.
    caller_index: std::sync::OnceLock<HashMap<u32, Vec<u32>>>,
    /// Lazy cache of the op-number sets the use/dead-store/ownership walks read
    /// (see [`crate::op_sets::OpSets`] and [`OpSetCache`]).
    op_sets: OpSetCache,
    /// @PLN187 — the name-only types ([`Self::is_name_only`]).
    name_only: NameOnlyCache,
    /// The enums, and the interface default bodies by their name, in definition order: what a
    /// lookup of either asks instead of every definition of the program.  Filled where a
    /// definition enters the table, and by the index rebuild.
    enum_defs: Vec<u32>,
    iface_default_defs: Vec<u32>,
    /// `@PLN226` — the range analysis's call memo (`opt::range`).
    pub(crate) range_memo: PassAny,
    /// `@PLN226` — the non-null analysis's answers (`opt::non_sentinel`).
    pub(crate) nn_memo: PassAny,
    /// `@PLN226` — the function names two definitions share, held for one C unit's emission
    /// (`c::FnDupsScope`, @PLN229).
    pub(crate) fn_dups_memo: PassAny,
    /// `@PLN226` — the ownership oracle's definitions of the function being emitted
    /// (`use_analysis::defs_memo_scope`).
    pub(crate) defs_memo: ScopedCell,
    /// `@PLN226` — every callee's return class and definitions walk inside a span in which no
    /// body changes (`use_analysis::ownership_memo_scope`).
    pub(crate) span_memo: ScopedCell,
    /// The open span of [`Data::open_droppable_memo`].
    droppable_memo: ScopedCell,
    /// `@PLN226` — the parameter-write summary (`parser::param_writes_summary`).
    pub(crate) param_writes: ScopedCell,
    /// The functions that build each closure (`parser::par_input::builders_summary`).
    pub(crate) closure_builders: ScopedCell,
    /// `@PLN226` — the written-parameter summary (`use_analysis::written_params_summary`).
    pub(crate) written_params: ScopedCell,
    /// The open instances [`Data::instance_def`] is catching up (`catch_up_open_instance`).
    catching_up: PassCell<HashSet<u32>>,
    /// `LOFT_TRACE_REFILL_TEXT`'s lines already printed (`hoist::trace_refill_text_once`).
    pub(crate) refill_traced: PassCell<HashSet<String>>,
    /// How deep `complete_writes::buffer_complete` is nested in itself.
    pub(crate) buffer_complete_depth: PassCell<u32>,
    /// `@PLN226` — the copy manifest of this compilation (`copy_manifest`).
    pub(crate) copies: PassAny,
}

impl Default for Data {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(dead_code)]
/// @T0.3 — the loft type a newcomer's habit from another language means.
///
/// Suggestion only: these names stay **undefined**, they are not aliases you can
/// write (making `int` legal is a language question, not a diagnostic one — see
/// `DESIGN_DECISIONS.md`).  Every entry is a name verified to be UNDEFINED in
/// loft; the width types that ARE legal (`i8`/`i16`/`i32`/`u8`/`u16`/`u32`) are
/// deliberately absent, since a legal name never reaches an unknown-type error.
///
/// @C103 — `int` / `str` / `bool` are suggested, never legal.
pub(crate) fn builtin_type_alias(name: &str) -> Option<&'static str> {
    Some(match name {
        // Rust / C / Java / Go habits for the 64-bit integer loft calls `integer`.
        // (`i64` and `f64` are legal names since @PLN204: the 64-bit forms a 32-bit file asks for.)
        "int" | "u64" | "long" => "integer",
        // `float` is 64-bit and `single` is 32-bit, so double→float and f32→single.
        "double" => "float",
        "f32" => "single",
        "str" | "string" => "text",
        "bool" => "boolean",
        "char" => "character",
        _ => return None,
    })
}

impl Data {
    /// The definitions the C backend works from: each `#c_twin`'s loft body taken out, so the
    /// function is, to every pass of that backend, the `#c` binding it is there — the C routine
    /// with its declared arguments, no variant, no hoisted input.  The numbers of the twins come
    /// with it (`Cx::c_twins`): their C routine may take a float, a binding's cannot.  A twin
    /// placed from its file's header (@PLN249) is one too: its body is in its file's unit, so
    /// the definition holds none, and its header says it has one (`bodied_elsewhere`) — read
    /// as a binding, a call passing it a float is refused where the file's own build writes
    /// it.  `None` when the program has no twin.
    #[must_use]
    pub fn with_c_twins_bound(&self) -> Option<(Data, Vec<u32>)> {
        let twins: Vec<u32> = (0..self.definitions())
            .filter(|&d| {
                let def = self.def(d);
                let def_body = self.body(d);
                def.is_c_twin(def_body)
                    || (!def.c_sig.is_empty() && self.bodied_elsewhere.contains(&d))
            })
            .collect();
        if twins.is_empty() {
            return None;
        }
        let mut bound = self.clone();
        for &d in &twins {
            bound.bodies[d as usize].code = Value::Null;
        }
        Some((bound, twins))
    }

    /// Refuse definition `d_nr`'s frame as past [`crate::limits::Limits`]'s frame cap — at its
    /// position, by its name (`crate::limits::frame_too_large`, which names no `Data`: the
    /// runtime set stays free of the IR).
    pub fn frame_too_large(&self, d_nr: u32) -> ! {
        let d = self.def(d_nr);
        crate::limits::frame_too_large(d.position(), d.display_name(), self.limits)
    }

    /// map a vector's content `Type` to a narrow
    /// database element type-nr when the content is a `Type::Integer`
    /// (@FR-H-Stride — the width is read off the TYPE, never off the def it resolves to)
    /// with a `forced_size` annotation that [`IntegerSpec::vector_narrow_width`]
    /// accepts — 1, 2 and 4 bytes, so every narrow alias (`i8`/`u8`/`i16`/`u16`/`i32`/`u32`)
    /// is direct-encoded.
    ///
    /// Returns `None` for:
    /// - non-Integer content (structs, enums, nested vectors, …);
    /// - `Type::Integer` without `forced_size` (plain `integer`,
    ///   `integer limit(...)`), which keeps the wide 8-byte slot.
    ///
    /// The caller falls back to the default wide storage (the
    /// content's own `known_type`, or the plain-`integer` slot) when
    /// this returns `None`.  Single source of truth for narrow
    /// detection — invoked by `typedef.rs::fill_database`'s Vector
    /// arm for struct fields AND by `Parser::vector_of` for locals,
    /// parameters, return types, and literals.
    // `self` is not currently read but the helper belongs on `Data`
    // semantically — future refactors (e.g. looking up an alias's
    // captured forced_size via a Data-side registry) will need it.
    #[allow(clippy::unused_self)]
    /// The narrow element a vector's STORAGE is registered with: `(spec, nullable, width)`,
    /// or `None` when the content is not a direct-encoded narrow integer.
    ///
    /// @FR-H-Stride — the width is the declared TYPE's and never the definition's.  One
    /// `integer` def serves all seven widths, so a def cannot carry one: asking it answers the
    /// 8-byte base for `u8` as readily as for `integer`.  This is the ONE home for the
    /// question, so the layout [`narrow_vector_content`] registers and the stride
    /// [`Parser::element_store_size`] measures are decided by the same code and cannot drift.
    #[must_use]
    pub fn narrow_vector_element(content: &Type) -> Option<(&IntegerSpec, bool, u8)> {
        let (spec, nullable) = match content {
            Type::Integer(spec) => (spec, false),
            // A nullable narrow element (`vector<u8?>`) reserves a null sentinel the same way a
            // nullable FIELD does, so its width is the NULLABLE one.
            Type::Optional(inner) => match &**inner {
                Type::Integer(spec) => (spec, true),
                _ => return None,
            },
            _ => return None,
        };
        Some((spec, nullable, spec.vector_narrow_width(nullable)?))
    }

    /// The name [`Data::narrow_vector_content`] registers `content`'s row under, `None` for an
    /// element that is not stored narrow.
    #[must_use]
    pub fn narrow_element_name(content: &Type) -> Option<String> {
        if let Some((spec, nullable, n)) = Self::narrow_vector_element(content) {
            return NarrowIntKind::of(n, nullable, true, spec.unsigned_wide())
                .part_name(spec.part_min(n, nullable), nullable);
        }
        Self::is_function_element(content)
            .then(|| NarrowIntKind::Int4.part_name(0, false))
            .flatten()
    }

    /// Whether a vector stores `content` as a function's four-byte definition number.
    fn is_function_element(content: &Type) -> bool {
        matches!(content, Type::Function(..))
    }

    pub fn narrow_vector_content(
        &self,
        content: &Type,
        database: &mut crate::database::Stores,
    ) -> Option<u16> {
        // A nullable narrow element (`vector<u8?>`) reserves a null sentinel the
        // same way a nullable FIELD does — peel the `Optional` and register the
        // NULLABLE narrow Parts so the element can hold null (@PLN25 item 2).  A
        // non-nullable `vector<u8>` element stays raw (full range, no sentinel).
        if let Some((spec, nullable, n)) = Self::narrow_vector_element(content) {
            // The Part carries the offset the OPS encode against (`part_min`), not the
            // declared `min` — they differ for a nullable signed narrow slot.
            let m = spec.part_min(n, nullable);
            // One home for the width→Part decision, shared with the struct-field mint
            // and keyed on the same `NarrowIntKind` the element's read and write ops
            // come from.  `narrow_vec` is true here — that is what this site IS — which
            // at 2 bytes selects the direct encoding for a non-null element.
            return NarrowIntKind::of(n, nullable, true, spec.unsigned_wide())
                .part(database, m, nullable);
        }
        // Fn-ref vector elements are 4-byte
        // d_nrs (`element_stack_size(Type::Function) = 4`).  The previous
        // routing via `vector_of` → `type_elm(Function)` →
        // `def_nr("i32").known_type` lands on a placeholder type
        // with `size = 0`, so `vector_append`'s stride is 0 and
        // every literal element overwrites offset 8 — yielding a
        // `length=3` vector whose elements after the last write are
        // all the SAME d_nr (the last one written) at offset 8 with
        // zeros at offsets 12 and 16.  Routing through
        // `database.int(0, false)` (Parts::Int with `size = 4`)
        // makes `vector_append` step through the storage in 4-byte
        // increments, matching `OpSetInt4`'s narrow writes.
        if Self::is_function_element(content) {
            return Some(database.function(&self.function_slot_name(content)));
        }
        None
    }

    /// Use this for the schema type id of a vector ELEMENT whose loft type is
    /// `content` — the ONE derivation of that fact.
    ///
    /// Three rules, in order: a narrow numeric (or fn-ref) leaf resolves through
    /// [`Data::narrow_vector_content`]; a NESTED vector recurses, so the inner
    /// element's width survives; anything else uses the leaf's own registered
    /// `known_type`.
    ///
    /// `None` means "not derivable yet" — the leaf has no registered type id
    /// (a forward reference, a generic type variable, an unresolved content
    /// type).  Each caller keeps its own recovery for that case, because the
    /// options differ: `typedef.rs::fill_database` can fill the missing type on
    /// the spot, while `Parser::vector_of` must bake a sentinel and let the
    /// later fill pass re-derive.
    ///
    /// Every writer AND reader of a vector element type routes here, which is
    /// the point: the three independent derivations this replaces agreed only
    /// when the element happened to be 8 bytes wide, so a declared
    /// `vector<vector<u16>>` REGISTERED as `vector<vector<integer>>` and the
    /// renderer read two 2-byte elements as one 8-byte slot
    /// (`doc/claude/plans/nested-narrow-width/`).
    /// The db element type a vector's storage is registered with — the ONE home for
    /// @FR-H-Stride on the vector side.  A site that derives the element from a DEFINITION
    /// instead loses the declared width of every narrow integer, because one `integer` def
    /// serves seven widths.
    pub fn vector_element_type(
        &self,
        content: &Type,
        database: &mut crate::database::Stores,
    ) -> Option<u16> {
        if let Some(narrow) = self.narrow_vector_content(content, database) {
            return Some(narrow);
        }
        if let Some(row) = self.link_word_row(content, database) {
            return Some(row);
        }
        // A nested vector element is itself a vector.  `type_elm` collapses a
        // level here (`Vector(inner)` → `type_def_nr(inner)`), which loses the
        // inner width; recurse instead so the registered outer content type is
        // a real `vector<<inner storage>>`.
        if let Type::Vector(inner, _) = content.base() {
            let elem = self.vector_element_type(inner, database)?;
            return Some(database.vector(elem));
        }
        let c_nr = self.type_elm(content);
        if c_nr == u32::MAX {
            return None;
        }
        let c_tp = self.def(c_nr).known_type();
        if c_tp == u16::MAX { None } else { Some(c_tp) }
    }

    /// Take `table`, a definition table read back from a cached image, in place of this one.
    /// How this run compiles — the modes its caller set before the load — stays: an image
    /// records what was parsed, not what for.
    pub fn take_table(&mut self, table: Data) {
        *self = Data {
            limits: self.limits,
            open_world: self.open_world,
            inline_open_lambdas: self.inline_open_lambdas,
            per_file: self.per_file,
            observes_entries: self.observes_entries,
            ..table
        };
    }

    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "one initialiser per field of `Data`, in the order the struct declares them"
    )]
    pub fn new() -> Data {
        Data {
            definitions: Vec::new(),
            bodies: Bodies::default(),
            cs_sites: Vec::new(),
            limits: crate::limits::Limits::default(),
            open_world: false,
            per_file: false,
            functions_by_type: Vec::new(),
            bodied_elsewhere: crate::fxhash::FxHashSet::default(),
            whole_only: None,
            placed_keyed: Vec::new(),
            bodied_ahead: crate::fxhash::FxHashSet::default(),
            rows: crate::rows::Rows::default(),
            placed_sources: HashSet::new(),
            written_elsewhere: HashMap::new(),
            calls_elsewhere: HashMap::new(),
            lone_sources: Vec::new(),
            walk_marks: HashMap::new(),
            returns_elsewhere: HashMap::new(),
            declared_attrs: HashMap::new(),
            swept_borrows: HashMap::new(),
            late_text: HashMap::new(),
            withheld_text: HashMap::new(),
            templates_before_late_text: HashMap::new(),
            params_elsewhere: HashMap::new(),
            never_mints_elsewhere: HashSet::new(),
            facts_elsewhere: HashMap::new(),
            parsed_facts_elsewhere: HashMap::new(),
            scoped: false,
            compound_place_params: HashMap::new(),
            final_templates: HashSet::new(),
            tail_self_admitted: HashSet::new(),
            parse_facts: HashMap::new(),
            pinned_classes: HashMap::new(),
            class_pinned: false,
            settled_classes: HashMap::new(),
            parse_facts_taken: false,
            walk_effects: HashMap::new(),
            asks: Asks::default(),
            field_fills: Vec::new(),
            placed_fills: Vec::new(),
            parse_bodies: HashMap::new(),
            bodies_elsewhere: HashMap::new(),
            copied_callees: HashSet::new(),
            loads_elsewhere: false,
            buffers_elsewhere: HashMap::new(),
            closure_params_elsewhere: HashMap::new(),
            closure_shared_vectors: std::collections::HashMap::new(),
            inline_open_lambdas: false,
            program_closed: false,
            ledger_sites: Vec::new(),
            fn_fields_settled: 0,
            observes_entries: false,
            walk_replaced: HashMap::new(),
            lazy_drivers: LazyDriverCache::default(),
            def_names: DefIndex::default(),
            minting_made: false,
            use_names: HashMap::new(),
            preloaded_uses: HashMap::new(),
            width32_sources: std::collections::BTreeSet::new(),
            wide_instances: std::collections::BTreeSet::new(),
            applied: Vec::new(),
            bare_uses: Vec::new(),
            spec_qualifiers: Vec::new(),
            reach_edges: Vec::new(),
            importer_types: Vec::new(),
            private_imports: HashMap::new(),
            source_files: HashMap::new(),
            read_files: HashMap::new(),
            package_files: HashSet::new(),
            source_labels: HashMap::new(),
            ambiguous: HashMap::new(),
            own_names: HashMap::new(),
            hidden_imports: Vec::new(),
            unknown_key_fields: Vec::new(),
            adopted_stubs: Vec::new(),
            twins: crate::twins::Twins::default(),
            value_bodies: Vec::new(),
            copied_answers: crate::fxhash::FxHashSet::default(),
            source: STD_SOURCE,
            value_structs: HashSet::new(),
            stored_ref_targets: HashSet::new(),
            given_ref_targets: Vec::new(),
            user_operator_conversions: false,
            default_sources: std::collections::BTreeMap::new(),
            surviving: None,
            refused_type_templates: HashSet::new(),
            type_var_bound_keys: HashMap::new(),
            used_definitions: HashSet::new(),
            used_attributes: HashSet::new(),
            referenced: HashMap::new(),
            statics: Vec::new(),
            op_codes: 0,
            op_next: [0; 3],
            possible: HashMap::new(),
            operators: HashMap::new(),
            native_symbols: HashMap::new(),
            native_packages: Vec::new(),
            c_libraries: Vec::new(),
            native_symbol_crates: HashMap::new(),
            native_impl_symbols: HashMap::new(),
            wasm_bridge_packages: Vec::new(),
            wasm_bridge_routes: HashMap::new(),
            wasm_bridge_host_js_files: Vec::new(),
            declared_fonts: Vec::new(),
            declared_embeds: Vec::new(),
            caller_index: std::sync::OnceLock::new(),
            op_sets: OpSetCache::default(),
            name_only: NameOnlyCache::default(),
            enum_defs: Vec::new(),
            iface_default_defs: Vec::new(),
            range_memo: PassAny::default(),
            nn_memo: PassAny::default(),
            fn_dups_memo: PassAny::default(),
            defs_memo: ScopedCell::default(),
            span_memo: ScopedCell::default(),
            droppable_memo: ScopedCell::default(),
            param_writes: ScopedCell::default(),
            closure_builders: ScopedCell::default(),
            written_params: ScopedCell::default(),
            catching_up: PassCell::default(),
            refill_traced: PassCell::default(),
            buffer_complete_depth: PassCell::default(),
            copies: PassAny::default(),
        }
    }

    pub fn reset(&mut self) {
        self.use_names.clear();
        self.source = STD_SOURCE;
        self.use_names.insert("std".to_string(), STD_SOURCE);
        // loft#925 — a library parsed before this program's parse began stays
        // named, so its `use` binds what is already here instead of reading the
        // file again.  No-op unless a caller called `freeze_uses`.
        for (lib, &src) in &self.preloaded_uses {
            self.use_names.insert(lib.clone(), src);
        }
    }

    /// loft#925 — declare every library currently loaded to be part of the
    /// PRELOADED base, so the parses that follow reuse it instead of re-reading
    /// its files.
    ///
    /// Called once, on a `Data` whose parse is complete, by a caller that will
    /// hand copies of it to several program parses.  The libraries named here
    /// must actually be present in `definitions`: this only stops the loader,
    /// it does not supply anything.
    /// @PLN204 — is source `src` parsed under the 32-bit regime?
    #[must_use]
    pub fn width32_source(&self, src: u16) -> bool {
        self.width32_sources.contains(&src)
    }

    /// @PLN204 — is the source now being parsed under the 32-bit regime?
    #[must_use]
    pub fn width32(&self) -> bool {
        self.width32_source(self.source)
    }

    /// @PLN204 — was function `d`'s body written under the 32-bit regime?  A generic
    /// instance answers for its template, whose source it does not share.
    #[must_use]
    pub fn body_width32(&self, d: u32) -> bool {
        !self.wide_instances.contains(&d) && self.width32_source(self.def(d).source)
    }

    /// @PLN204 — the regime restored from what an image stores per definition
    /// ([`Self::body_width32`], one answer each, in definition order): a source with a 32-bit
    /// body is under the regime, and a body of such a source that is not 32-bit is a wide
    /// instance.  [`Self::body_width32`] then answers for every definition as it did when the
    /// image was written.
    pub fn restore_body_width32(&mut self, bodies: &[bool]) {
        for (d, _) in bodies.iter().enumerate().filter(|(_, on)| **on) {
            let src = self.def(d as u32).source;
            self.width32_sources.insert(src);
        }
        for (d, _) in bodies.iter().enumerate().filter(|(_, on)| !**on) {
            if self.width32_source(self.def(d as u32).source) {
                self.wide_instances.insert(d as u32);
            }
        }
    }

    /// @PLN204 — the sources under the 32-bit regime and the instances minted from a 64-bit
    /// template: parse-time state the IR bundle does not carry, so the program cache's
    /// manifest writes it and a warm load replays it (`startup_cache`).
    #[must_use]
    pub fn width32_state(&self) -> (Vec<u16>, Vec<u32>) {
        (
            self.width32_sources.iter().copied().collect(),
            self.wide_instances.iter().copied().collect(),
        )
    }

    /// @PLN204 — instance `d` was minted from a template in a 64-bit source; @PLN217 — or
    /// `d` is a standard-library binding to the 64-bit runtime.  Either way its body is 64-bit.
    pub fn mark_wide_instance(&mut self, d: u32) {
        self.wide_instances.insert(d);
    }

    /// @PLN204 — record whether source `src` is parsed under the 32-bit regime.
    pub fn set_width32(&mut self, src: u16, on: bool) {
        if on {
            self.width32_sources.insert(src);
        } else {
            self.width32_sources.remove(&src);
        }
    }

    /// @PLN249 B4 — library `id`, placed from its header as `source`, stays bound across the
    /// parser's second pass as a preloaded library does (`freeze_uses`): its `use` binds the
    /// definitions already here instead of reading the file.
    pub fn preload_use(&mut self, id: &str, source: u16) {
        self.preloaded_uses.insert(id.to_string(), source);
    }

    pub fn freeze_uses(&mut self) {
        self.preloaded_uses = self.use_names.clone();
        self.preloaded_uses.remove("std"); // `reset` seeds it unconditionally
    }

    /// @PLN12 phase 02 — transactional rollback for the REPL statement parser.
    ///
    /// Drop every definition added since index `keep` and rebuild the derived
    /// lookup tables (`def_names`, operators, …) from what remains, so a
    /// statement that failed to parse leaves `Data` exactly as it was before
    /// the attempt.  `keep` is the `definitions()` count captured before the
    /// `parse_statement` attempt ran.
    pub(crate) fn rollback_to(&mut self, keep: u32) {
        if (keep as usize) < self.definitions.len() {
            // @PLN120 E.4 guard — the import aliases that MUST survive this rollback:
            // a `def_names` entry whose definition lives in another source and is not
            // itself being truncated away.  Captured before the rebuild, checked after.
            //
            // NOT `#[cfg(debug_assertions)]`: `[profile.dev.package.loft]` turns those
            // off inside this library (they cost ~270x on the store hot paths), so a
            // cfg-gated check here would be dead in `target/debug/loft` AND under
            // `cargo test` — it would only ever run in a release-DA build.  The
            // project's convention for a load-bearing invariant is a plain `assert!`,
            // and this one is load-bearing: a dropped alias makes every `use`d name
            // silently unresolvable for the rest of the session.  Cost is bounded by
            // the `applied.is_empty()` gate — a program with no `use` pays one check.
            //
            // Narrower than `derived_indices_diff` (the cache round-trip oracle) on
            // purpose: a rollback legitimately drops definitions, so a whole-`Data`
            // comparison would report every truncated def as a divergence and drown
            // the one thing that matters.  The property here is only "the rebuild
            // reproduced what it could still reproduce".
            let expected: Vec<(String, u16, u32)> = if self.applied.is_empty() {
                Vec::new()
            } else {
                self.def_names
                    .iter()
                    .filter(|&(_, src, nr)| {
                        nr < keep
                            && self
                                .definitions
                                .get(nr as usize)
                                .is_some_and(|d| d.source != src)
                    })
                    .map(|(n, s, nr)| (n.to_string(), s, nr))
                    .collect()
            };
            self.definitions.truncate(keep as usize);
            self.bodies.truncate(keep as usize);
            self.twins.truncate_defs(keep);
            // `Disp-Key` (@PLN162): an overload that joined a set and is now dropped must
            // leave the set too, or the name's dispatcher carries a routine number nothing
            // defines — a stale member every later selection would rank.
            for d in &mut self.definitions {
                if d.def_type == DefType::Dynamic {
                    d.attributes
                        .retain(|a| !matches!(a.typedef.base(), Type::Routine(r) if *r >= keep));
                }
            }
            self.rebuild_indices();
            for (name, src, nr) in expected {
                assert_eq!(
                    self.def_names.get(&name, src),
                    Some(nr),
                    "a rollback dropped the import alias `{name}` visible from source                      {src} (definition #{nr}).  `rebuild_indices` reconstructs                      `def_names` from `definitions`, which know only their own source,                      so any cross-source binding has to be replayed — see                      `Data::replay_imports`.  A dropped alias makes every `use`d name                      unresolvable for the rest of the session."
                );
            }
        }
    }

    /// Take `d_nr` into the enums, or the interface default bodies, where it is one.
    pub(crate) fn note_kind(&mut self, d_nr: u32) {
        let def = &self.definitions[d_nr as usize];
        let list = if def.def_type == DefType::Enum {
            &mut self.enum_defs
        } else if def.name.starts_with(Self::IFACE_DEFAULT_PREFIX) {
            &mut self.iface_default_defs
        } else {
            return;
        };
        if let Err(at) = list.binary_search(&d_nr) {
            list.insert(at, d_nr);
        }
    }

    /// Rebuild the derived lookup indices from
    /// `definitions` alone, for the startup-cache load path.
    ///
    /// These indices are pure functions of `definitions` and are never
    /// stored in the JSON snapshot; after a decoder restores `definitions`
    /// (and each `Definition.op_code`, serialised by the Definition codec)
    /// this re-derives them so the loaded `Data` matches a fresh parse:
    ///
    /// * `def_names` — `(name, source) -> def_nr`, inserted in definition
    ///   order.  Non-variant kinds are unique per source; an enum VARIANT
    ///   keeps a FIRST-wins key (@PLN22 Phase 1 — reachable as a
    ///   type/constructor, while a bare variant VALUE resolves via context),
    ///   mirroring `add_def`.
    /// * `operators` — `op_code -> def_nr`, and `op_codes` — the
    ///   next-free counter (`max assigned op_code + 1`).  `op_code` values
    ///   themselves are restored from each `Definition` (not recomputed).
    /// * `possible` — operator overload sets, mirroring `add_op`'s fill
    ///   (operator defs only, walked in definition order).
    ///
    /// `caller_index` is intentionally left as its lazy `OnceLock` — it
    /// rebuilds on first `callers_of`.
    ///
    /// Ends by replaying the retained imports ([`applied`](Self::applied)): a
    /// definition knows only its own source, so the loop below can restore
    /// `(name, own_source)` but never the `(name, importing_source)` alias an import
    /// creates.  Without the replay a rollback drops every `use`d name.
    pub(crate) fn rebuild_indices(&mut self) {
        self.rebuild_children();
        // A rollback can REMOVE definitions as well as add them, so the count alone
        // could in principle land back on its old value over a different table.  This
        // is the one place that happens, and dropping the cache here costs one rebuild.
        self.op_sets = OpSetCache::default();
        self.name_only = NameOnlyCache::default();
        self.enum_defs.clear();
        self.iface_default_defs.clear();
        for d_nr in 0..self.definitions.len() as u32 {
            self.note_kind(d_nr);
        }
        self.def_names.clear();
        // loft#788 — derived from the imports exactly as `def_names` is, so it
        // is rebuilt by the same replay. Keeping stale entries would refuse a
        // bare name whose second binding a rollback removed.
        self.ambiguous.clear();
        self.operators.clear();
        self.possible.clear();
        let mut max_op: i32 = -1;
        for d_nr in 0..self.definitions.len() as u32 {
            let def = &self.definitions[d_nr as usize];
            // @PLN22 Phase 1 — mirror add_def: an enum variant keeps a FIRST-wins
            // flat key (reachable as a type/constructor); a later same-key variant
            // does not overwrite it.  Every other def kind is unique per source.
            let key = made_key(&def.name, def.made);
            if def.def_type == DefType::EnumValue {
                self.def_names.insert_if_absent(&key, def.source, d_nr);
            } else {
                self.def_names.insert(&key, def.source, d_nr);
            }
            if def.is_operator() {
                if def.op_code != u16::MAX {
                    self.operators.insert(def.op_code, d_nr);
                    max_op = max_op.max(i32::from(def.op_code));
                }
                for op in OPERATORS {
                    if op_family_member(&def.name, op) {
                        self.possible
                            .entry((*op).to_string())
                            .or_default()
                            .push(d_nr);
                    }
                }
            }
        }
        self.op_codes = (max_op + 1) as u16;
        if self.use_names.is_empty() {
            self.use_names.insert("std".to_string(), STD_SOURCE);
        }
        // The loop above restored each definition under its own source only; an
        // import's cross-source alias has to be re-applied.
        self.replay_imports();
        for (name, src, d) in self.importer_types.clone() {
            self.def_names.insert_if_absent(&name, src, d);
        }
    }

    /// The kept lists of enums and of interface default bodies.
    #[cfg(test)]
    pub(crate) fn kept_kinds(&self) -> (Vec<u32>, Vec<u32>) {
        (self.enum_defs.clone(), self.iface_default_defs.clone())
    }

    /// Cache-verify oracle: compare the DERIVED indices (rebuilt by
    /// `rebuild_indices` from the serialized `definitions`, and NOT themselves
    /// serialized) against `other`.  A warm cache load rebuilds these, so any
    /// binding the fresh parse holds that the rebuild can't reproduce — a
    /// cross-source `def_names` entry, the `use_names` module map — is a silent
    /// round-trip gap that `compare_data` (definitions + header only) misses.
    /// Returns one line per divergence; empty = identical.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn derived_indices_diff(&self, other: &Self) -> Vec<String> {
        let mut out = Vec::new();
        let name_of = |d: &Self, v: u32| {
            d.definitions
                .get(v as usize)
                .map_or("<oob>", |x| x.name.as_str())
                .to_string()
        };
        for (name, src, v) in self.def_names.iter() {
            match other.def_names.get(name, src) {
                None => out.push(format!(
                    "def_names: (\"{name}\", src {src}) -> #{v} '{}' present in FRESH, MISSING in loaded",
                    name_of(self, v)
                )),
                Some(ov) if ov != v => out.push(format!(
                    "def_names: (\"{name}\", src {src}) fresh=#{v} loaded=#{ov}"
                )),
                _ => {}
            }
        }
        for (name, src, v) in other.def_names.iter() {
            if !self.def_names.contains(name, src) {
                out.push(format!(
                    "def_names: (\"{name}\", src {src}) -> #{v} EXTRA in loaded (not in fresh)"
                ));
            }
        }
        if self.operators != other.operators {
            out.push(format!(
                "operators map differs: fresh {} entries, loaded {} entries",
                self.operators.len(),
                other.operators.len()
            ));
        }
        if self.possible != other.possible {
            out.push(format!(
                "possible map differs: fresh {} keys, loaded {} keys",
                self.possible.len(),
                other.possible.len()
            ));
        }
        if self.use_names != other.use_names {
            out.push(format!(
                "use_names module map differs: fresh {:?}, loaded {:?}",
                self.use_names, other.use_names
            ));
        }
        out
    }

    /// Drop every attribute of a definition, so `add_attribute` can rebuild the list from
    /// scratch.
    ///
    /// An attribute list has TWO representations — the ordered `attributes` and the
    /// `attr_names` index into it — and they have to be emptied together: clearing only the
    /// vector leaves `attr_names` claiming a position that no longer exists, and the next
    /// `add_attribute` of the same name indexes an empty list.
    ///
    /// Used where a signature is rebuilt rather than declared once: the second pass
    /// refreshes a bound-method stub whose first-pass return type was still an unresolved
    /// forward reference (`create_bound_method_stubs`).
    pub fn clear_attributes(&mut self, on_def: u32) {
        let def = &mut self.definitions[on_def as usize];
        def.attributes.clear();
        def.attr_names.clear();
    }

    /// Allow a new attribute on a definition with a specified type.
    pub fn add_attribute(
        &mut self,
        lexer: &mut Lexer,
        on_def: u32,
        name: &str,
        typedef: Type,
    ) -> usize {
        if self.def(on_def).attr_names.contains_key(name) {
            let orig_attr = self.def(on_def).attr_names[name];
            let attr = &self.def(on_def).attributes[orig_attr];
            if attr.typedef.is_unknown() {
                if attr.typedef == typedef {
                    diagnostic!(
                        lexer,
                        Level::Error,
                        "Double attribute '{}.{name}'",
                        self.def(on_def).name
                    );
                } else {
                    diagnostic!(
                        lexer,
                        Level::Error,
                        "Cannot change the type of attribute: {}.{name}",
                        self.def(on_def).name
                    );
                }
            }
            return orig_attr;
        }
        let attr = Attribute {
            name: name.to_string(),
            typedef,
            mutable: true,
            constant: false,
            const_field: false,
            value_const: false,
            init: false,
            nullable: true,
            primary: false,
            hidden: false,
            name_made: false,
            work_buffer: false,
            pub_field: false,
            value: Value::Null,
            check: Value::Null,
            check_message: Value::Null,
            alias_d_nr: u32::MAX,
            fact: AliasFact::Plain,
            assigned_lambda_d_nr: u32::MAX,
            links: Vec::new(),
            lexeme: false,
        };
        let next_attr = self.def(on_def).attributes.len();
        let def = &mut self.definitions[on_def as usize];
        def.attr_names.insert(name.to_string(), next_attr);
        def.attributes.push(attr);
        next_attr
    }

    /**
        Add a definitions.
        # Panics
        Will panic if a definition with the same name already exists.
    */
    pub fn add_def(&mut self, name: &str, position: &Position, def_type: DefType) -> u32 {
        let rec = self.definitions();
        // @PLN22 Phase 1 — an enum variant keeps a flat `(name, source)` key
        // (FIRST-wins, no panic) so it is reachable as a TYPE / constructor
        // (`Circle { … }`, `s: Circle`, `fn f(self: Circle)`); two enums may
        // therefore share a variant name.  But a bare variant used as a VALUE
        // resolves ONLY via context (match subject, typed decl, typed
        // reassignment / `rec.field`, parameter, return, `==` LHS, `Enum::`/`lib::`
        // qualifier — the variant_of chokepoints), NEVER via this flat key, so a
        // no-context `s = Red` is an error even when the name is currently unique
        // (see parse_constant_value).  That way adding a second enum with the same
        // variant name can never silently break an existing bare assignment.
        // Every OTHER def kind keeps the flat key + the hard dual-definition guard.
        let key = made_key(name, self.minting_made);
        if def_type == DefType::EnumValue {
            self.def_names.insert_if_absent(&key, self.source, rec);
        } else {
            assert!(
                !self.def_names.contains(&key, self.source),
                "Dual definition of {name} at {position}"
            );
            self.def_names.insert(&key, self.source, rec);
        }
        if crate::env_once!(std::env::var_os("LOFT_TRACE_DEFS").is_some()) {
            crate::loft_eprintln!("[def] {rec} {name}");
        }
        let new_def = Definition {
            bound_holder: false,
            name: name.to_string(),
            source: self.source,
            position: *position,
            def_type,
            parent: u32::MAX,
            first_child: u32::MAX,
            next_sibling: u32::MAX,
            attributes: Vec::default(),
            attr_names: HashMap::default(),
            returned: Type::Unknown(rec),
            returned_not_null: false,
            returned_fact: AliasFact::Plain,
            no_prefill: NoPrefill::default(),
            rust: String::new(),
            native: String::new(),
            native_answer_tp: u16::MAX,
            cap: String::new(),
            op_code: u16::MAX,
            known_type: u16::MAX,
            code_position: 0,
            code_length: 0,
            pub_visible: false,
            null_safe: false,
            op_priority: OP_NORMAL,
            superseded: String::new(),
            c_symbol: String::new(),
            c_sig: String::new(),
            closure_record: u32::MAX,
            mutated_captures: Vec::new(),
            scalars_to_box: Vec::new(),
            bounds: Vec::new(),
            type_params: Vec::new(),
            instance_of: u32::MAX,
            instance_args: Vec::new(),
            builtin: false,
            test_mark: false,
            marks: Vec::new(),
            loop_marks: Vec::new(),
            made: self.minting_made,
            operator_form: false,
            returned_const: false,
            returned_ref: false,
            returned_ref_param: u16::MAX,
            returned_ref_ool: false,
            store_facts: String::new(),
            const_ref: None,
            literal_const: u32::MAX,
            forced_size: None,
            purity: Purity::Unknown,
            field_groups: Vec::new(),
            synthetic: None,
        };
        self.definitions.push(new_def);
        let mut body = Body::none(name, position.file.as_str());
        body.variables.made_def = self.minting_made;
        body.variables.def_source = self.source;
        self.bodies.push(body);
        self.note_kind(rec);
        rec
    }

    /// A copy of function `of` under `name`, in `of`'s source: a VARIANT a rewrite builds
    /// from it (`@FR-R-PureReuse`'s shared-call clause).  The copy is a function of its own —
    /// unlinked from `of`'s parent chain, its code not yet compiled — that the caller then
    /// changes; `of` itself is untouched.
    ///
    /// # Panics
    /// When a definition named `name` already exists in `of`'s source.
    pub fn add_variant_fn(&mut self, of: u32, name: &str, why: &'static str) -> u32 {
        self.add_ir_twin(of, crate::twins::Assumption::Variant(why), name, why)
    }

    /// `@FR-Fact-Twin` — clone function `of` under `name` in `of`'s source and register it in
    /// [`Self::twins`] under `assumption`.
    ///
    /// # Panics
    /// When a definition named `name` already exists in `of`'s source.
    pub fn add_ir_twin(
        &mut self,
        of: u32,
        assumption: crate::twins::Assumption,
        name: &str,
        why: &'static str,
    ) -> u32 {
        let rec = self.definitions();
        let (def, body) = self.twin_image(of, name, why);
        let key = made_key(name, def.made);
        assert!(
            !self.def_names.contains(&key, def.source),
            "Dual definition of {name}"
        );
        self.def_names.insert(&key, def.source, rec);
        self.definitions.push(def);
        self.bodies.push(body);
        self.twins
            .register_ir(of, crate::twins::Assumptions::one(assumption), rec);
        self.note_kind(rec);
        rec
    }

    /// Give the definition `into`, which a pass named before `of` had its final body, a copy
    /// of `of`'s IR, as [`Self::add_ir_twin`] gives a new one.  `into` keeps the name, file and
    /// position it was declared with, so every lookup that found it still does.
    pub fn refill_ir_twin(
        &mut self,
        of: u32,
        into: u32,
        assumption: crate::twins::Assumption,
        why: &'static str,
    ) {
        let old = &self.definitions[into as usize];
        let (name, source, position, made) = (old.name.clone(), old.source, old.position, old.made);
        let (mut def, mut body) = self.twin_image(of, &name, why);
        body.variables.def_source = source;
        def.source = source;
        def.position = position;
        def.made = made;
        self.definitions[into as usize] = def;
        self.bodies[into as usize] = body;
        self.twins
            .register_ir(of, crate::twins::Assumptions::one(assumption), into);
    }

    /// `of`'s definition, renamed `name` and detached from where `of` sits: no parent or
    /// children, no compiled code, not public.
    fn twin_image(&self, of: u32, name: &str, why: &'static str) -> (Definition, Body) {
        let mut def = self.definitions[of as usize].clone();
        let mut body = self.bodies[of as usize].clone();
        def.name = name.to_string();
        body.variables.name = name.to_string();
        def.parent = u32::MAX;
        def.first_child = u32::MAX;
        def.next_sibling = u32::MAX;
        def.code_position = 0;
        def.code_length = 0;
        def.pub_visible = false;
        def.synthetic = Some(why);
        (def, body)
    }

    /// Mark a definition as synthesised by the compiler with a
    /// `&'static` reason string.  Used by fallback dispatch paths
    /// (e.g. `parser/fields.rs::field`'s parent-enum lookup) to skip
    /// auto-generated stubs that look identical to user decls.
    pub fn mark_synthetic(&mut self, d_nr: u32, reason: &'static str) {
        self.definitions[d_nr as usize].synthetic = Some(reason);
    }

    #[must_use]
    pub fn definitions(&self) -> u32 {
        self.definitions.len() as u32
    }

    /// How many hidden `&text` work buffers a FN-REF call of this signature must push.
    ///
    /// A call through a fn-typed slot cannot know which function the slot holds, so it
    /// pushes the most any function of that signature could want and `State::fn_call_ref`
    /// pops what the actual target does not take.  Over-counting costs caller frame space;
    /// under-counting enters the callee one buffer short, which is the corrupt-frame crash
    /// this exists to prevent (loft#1116).
    ///
    /// The candidate test is deliberately LOOSE — a text return and a matching visible
    /// parameter COUNT.  Being loose can only mint a buffer nothing uses, which the pop
    /// removes; being tight risks missing the very candidate the slot holds, and there is
    /// no signal when that happens.  Never less than one, which is the shape every
    /// text-returning fn-ref call had before.
    #[must_use]
    pub fn fnref_text_buffers(&self, params: usize, ret: &Type) -> usize {
        if !matches!(ret.base(), Type::Text(_)) {
            return 0;
        }
        let mut most = 1;
        for d in 0..self.definitions() {
            let def = self.def(d);
            if !matches!(def.def_type(), DefType::Function)
                || !matches!(def.returned().base(), Type::Text(_))
            {
                continue;
            }
            if def.fnref_visible_params() == params {
                most = most.max(def.text_work_buffers());
            }
        }
        most
    }

    #[must_use]
    pub fn def_referenced(&self, d_nr: u32) -> bool {
        self.referenced.contains_key(&d_nr)
    }

    pub fn set_referenced(&mut self, d_nr: u32, t_nr: u32, change: Value) {
        if d_nr != u32::MAX {
            self.referenced.insert(d_nr, (t_nr, change));
        }
    }

    #[must_use]
    pub fn def_type(&self, d_nr: u32) -> DefType {
        if d_nr == u32::MAX {
            DefType::Unknown
        } else {
            self.def(d_nr).def_type.clone()
        }
    }

    /// `@FR-F-Ret` — does `held` hold a record of another definition than `ret` names?  Such a
    /// record is never a function's return buffer: renamed onto it, the buffer the caller
    /// handed holds a record of another layout, and its displaced free releases the caller's
    /// store.  A variant is its enum's record, and a record enum is the same heap record as a
    /// struct (`Type::heap_def_nr`).  The parser asks it before it renames a local onto the
    /// buffer, the store records after (`Run::buffer_answer`).
    #[must_use]
    pub fn another_record(&self, held: &Type, ret: &Type) -> bool {
        let record_of = |d: u32| {
            if self.def_type(d) == DefType::EnumValue {
                self.def(d).parent()
            } else {
                d
            }
        };
        let is_record = |d: u32| {
            matches!(
                self.def_type(d),
                DefType::Struct | DefType::Enum | DefType::EnumValue
            )
        };
        matches!((held.heap_def_nr(), ret.heap_def_nr()),
            (Some(vd), Some(rd)) if is_record(vd) && is_record(rd) && record_of(vd) != record_of(rd))
    }

    /// The roots a unit or a generated program names its sources from: `hosted_root` for a hosted
    /// unit (its package's parent), else the program's directory (`source_name::program_dir`: its
    /// project root, else its `main`'s directory); and the directory
    /// the standard library was read from.  Either is empty when the definitions hold none.
    #[must_use]
    pub fn source_roots(&self, hosted_root: Option<String>) -> crate::source_name::Roots {
        let file_of = |d: u32| {
            (d < self.definitions())
                .then(|| self.def(d).position.file.to_string())
                .filter(|f| !f.is_empty())
        };
        let std_file = (0..self.definitions())
            .find(|&d| self.def(d).source == STD_SOURCE && file_of(d).is_some())
            .and_then(file_of)
            .unwrap_or_default();
        let mut roots = crate::source_name::Roots::of("", &std_file);
        roots.main_dir = match hosted_root {
            Some(root) => root,
            None => {
                crate::source_name::program_dir(&file_of(self.def_nr("n_main")).unwrap_or_default())
            }
        };
        roots
    }

    /**
    Set the return type on a definition.
    # Panics
    When the return type was already set before.
    */
    pub fn set_returned(&mut self, d_nr: u32, tp: Type) {
        assert!(
            self.def(d_nr).returned.is_unknown(),
            // The two types read backwards for a while: the slot's CURRENT value was
            // printed where the message says "to", and the incoming one where it says
            // "was".  Named plainly now — this fires during compiler work, where reading
            // it wrong costs a debugging cycle.
            "Cannot set returned type on [{d_nr}]{} to {} — already {} at {:?}",
            self.def(d_nr).name,
            tp.name(self),
            self.def(d_nr).returned.name(self),
            self.def(d_nr).position
        );
        self.definitions[d_nr as usize].returned = tp;
    }
}

/// The `LOFT_TIMEOUT` breadcrumb for a compiler pass at definition `d_nr`: its source name
/// (`original_name`, else `name`) and where it is declared.  The lookup lives here so the
/// timeout module, a runtime one, names no compiler data.
#[inline]
pub fn checkpoint_def(phase: &'static str, data: &Data, d_nr: u32) {
    if !crate::timeout::armed() {
        return;
    }
    let def = data.def(d_nr);
    let pos = def.position();
    let orig = def.original_name();
    let name = if orig.is_empty() {
        def.name()
    } else {
        orig.as_str()
    };
    crate::timeout::checkpoint_named(phase, name, pos.file.as_str(), pos.line);
}
