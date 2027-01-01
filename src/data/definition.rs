// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, a definition

//! [`Definition`], one named thing of a program (a function, a struct, an enum, a constant), with
//! its [`Attribute`]s and [`Argument`]s, its kind ([`DefType`]) and the marks a pass leaves on it.

use super::{Body, Data, Position, Type, Value};
use std::collections::{BTreeSet, HashMap};
use std::fmt::{Debug, Display, Formatter};

#[derive(Debug, Clone)]
pub struct Argument {
    pub name: String,
    pub typedef: Type,
    pub default: Value, // @F17 — default parameter value
    pub constant: bool, // @F18 — const parameters (compile-time mutation check)
    /// Where the `&` of a `&T` parameter sits, as `(line, column)`, or `(0, 0)` when the
    /// parameter has none.  Captured at the declaration because that is the only place the
    /// token's own position is known: by the time `needless-reference-parameter` decides the
    /// `&` is pointless, the parser is past the whole signature, and the fallback it used —
    /// the variable's source — points into the function BODY.  So the notice's caret was on
    /// the wrong line and `loft fix` had no span to delete.
    ///
    /// Parse-time only, like [`Attribute::lexeme`]: the check runs in the same pass that
    /// fills this, and a position is not a fact the IR store needs to carry.
    pub ref_pos: (u32, u32),
    /// Where the `const` of a `const T` parameter sits, as `(line, column)`, or `(0, 0)`
    /// when there is none.  The `&` field's twin, for `needless-const-parameter`, and
    /// captured separately because one parameter can carry both.
    pub const_pos: (u32, u32),
    /// C23-R7 — the compiler made this parameter (a dispatcher's, a hidden buffer's copy), so
    /// its attribute's [`Attribute::label`] is its name; false for one the program declared.
    pub name_made: bool,
}

impl Argument {
    /// `@FR-B-Name` — what a test of a compiler prefix reads: the name when the compiler made
    /// this parameter, empty when the program declared it ([`Attribute::label`]).
    #[must_use]
    pub fn label(&self) -> &str {
        if self.name_made { &self.name } else { "" }
    }
}

/// @PLN187 (@C140) — where a declared type names a user `type` alias, by position: the alias
/// itself, a vector's elements, a tuple's members.  `type Handle = integer` declared without
/// `pub` is ABSTRACT outside its file (`parser::abstract_alias`), so the checker follows these
/// positions through a program while the `Type` stays the alias's underlying type.  A
/// position no alias names is `Plain`; a compound whose positions are all plain is `Plain`.
/// `@FR-R-CompleteWrite` — the mints of a function whose literal group writes every field, so
/// the default prefill writes nothing that survives.  Decided ONCE, in `close_program`
/// (`opt::complete_write`), and read by every backend: the interpreter's code generator emits
/// the no-prefill twin opcode (`OpDatabaseNP`, `OpNewRecordNP`), rustc and the C write their
/// no-prefill mint.  Keyed so later passes cannot stale it: `locals` by the variable an
/// `OpDatabase(v, …)` mints (every such site covers), `mints` by an `OpNewRecord`'s parent type
/// (every mint of it in the function covers).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct NoPrefill {
    pub locals: BTreeSet<u16>,
    pub mints: BTreeSet<u16>,
}

impl NoPrefill {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.locals.is_empty() && self.mints.is_empty()
    }

    /// The program image's spelling: `l<v>,<v>;m<tp>,<tp>`, `""` for none.
    #[must_use]
    pub fn encode(&self) -> String {
        if self.is_empty() {
            return String::new();
        }
        let join = |s: &BTreeSet<u16>| s.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
        format!("l{};m{}", join(&self.locals), join(&self.mints))
    }

    /// The inverse of [`Self::encode`]; anything it did not write reads as none.
    #[must_use]
    pub fn decode(s: &str) -> Self {
        let mut out = Self::default();
        for part in s.split(';') {
            let (set, rest) = match part.split_at_checked(1) {
                Some(("l", r)) => (&mut out.locals, r),
                Some(("m", r)) => (&mut out.mints, r),
                _ => continue,
            };
            set.extend(rest.split(',').filter_map(|x| x.parse::<u16>().ok()));
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum AliasFact {
    #[default]
    Plain,
    /// The value IS the alias (its def number).
    Alias(u32),
    /// A vector whose elements carry the inner fact.
    Vector(Box<AliasFact>),
    /// A tuple whose members carry these facts, in order.
    Tuple(Vec<AliasFact>),
    /// An empty vector literal `[]` — fits a vector of any fact.  Never recorded.
    Empty,
    /// A lambda whose body yields the inner fact — what binds a generic's result type
    /// variable (`map(v, |x| x)`).  Never recorded.
    Lambda(Box<AliasFact>),
}

impl AliasFact {
    #[must_use]
    pub fn is_plain(&self) -> bool {
        matches!(self, AliasFact::Plain)
    }

    /// Every alias the fact names, at any position.
    pub fn aliases(&self, out: &mut Vec<u32>) {
        match self {
            AliasFact::Alias(a) => out.push(*a),
            AliasFact::Vector(inner) => inner.aliases(out),
            AliasFact::Tuple(ms) => ms.iter().for_each(|m| m.aliases(out)),
            AliasFact::Plain | AliasFact::Empty | AliasFact::Lambda(_) => {}
        }
    }

    /// `vector<inner>`, plain when its elements are.
    #[must_use]
    pub fn vector(inner: AliasFact) -> AliasFact {
        match inner {
            AliasFact::Plain | AliasFact::Empty => AliasFact::Plain,
            f => AliasFact::Vector(Box::new(f)),
        }
    }

    /// `(members…)`, plain when every member is.
    #[must_use]
    pub fn tuple(members: Vec<AliasFact>) -> AliasFact {
        let members: Vec<AliasFact> = members
            .into_iter()
            .map(|m| {
                if m == AliasFact::Empty {
                    AliasFact::Plain
                } else {
                    m
                }
            })
            .collect();
        if members.iter().all(AliasFact::is_plain) {
            AliasFact::Plain
        } else {
            AliasFact::Tuple(members)
        }
    }

    /// The IR's text for it: `""` plain, `a<n>` an alias, `v<f>` a vector, `t(<f>,…)` a tuple,
    /// `_` a plain member inside a tuple.
    #[must_use]
    pub fn encode(&self) -> String {
        fn put(f: &AliasFact, out: &mut String) {
            match f {
                AliasFact::Plain | AliasFact::Empty | AliasFact::Lambda(_) => out.push('_'),
                AliasFact::Alias(a) => {
                    out.push('a');
                    out.push_str(&a.to_string());
                }
                AliasFact::Vector(inner) => {
                    out.push('v');
                    put(inner, out);
                }
                AliasFact::Tuple(ms) => {
                    out.push_str("t(");
                    for (i, m) in ms.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        put(m, out);
                    }
                    out.push(')');
                }
            }
        }
        if self.is_plain() {
            return String::new();
        }
        let mut out = String::new();
        put(self, &mut out);
        out
    }

    /// The inverse of [`Self::encode`]; anything unreadable is `Plain`.
    #[must_use]
    pub fn decode(text: &str) -> AliasFact {
        fn get(b: &[u8], at: &mut usize) -> AliasFact {
            match b.get(*at) {
                Some(b'a') => {
                    *at += 1;
                    let start = *at;
                    while b.get(*at).is_some_and(u8::is_ascii_digit) {
                        *at += 1;
                    }
                    std::str::from_utf8(&b[start..*at])
                        .ok()
                        .and_then(|d| d.parse().ok())
                        .map_or(AliasFact::Plain, AliasFact::Alias)
                }
                Some(b'v') => {
                    *at += 1;
                    AliasFact::vector(get(b, at))
                }
                Some(b't') if b.get(*at + 1) == Some(&b'(') => {
                    *at += 2;
                    let mut ms = Vec::new();
                    loop {
                        ms.push(get(b, at));
                        match b.get(*at) {
                            Some(b',') => *at += 1,
                            Some(b')') => {
                                *at += 1;
                                break;
                            }
                            _ => break,
                        }
                    }
                    AliasFact::tuple(ms)
                }
                Some(b'_') => {
                    *at += 1;
                    AliasFact::Plain
                }
                _ => AliasFact::Plain,
            }
        }
        let mut at = 0;
        get(text.as_bytes(), &mut at)
    }
}

#[derive(Clone)]
#[allow(clippy::struct_excessive_bools)] // independent property flags (mutable/constant/const_field/nullable/primary); an enum would add indirection without clarity
pub struct Attribute {
    /// Name of the attribute for this definition
    pub name: String,
    pub typedef: Type,
    /// This attribute is mutable.
    pub mutable: bool,
    /// Only return the default on this field.
    pub constant: bool,
    /// This field is `const` — write-once at construction; a later reassignment
    /// is rejected. See doc/claude/plans/40-const-fields/.
    pub const_field: bool,
    /// This field is VALUE-const (`v: const T` — `const` before the TYPE): the value it
    /// holds is a read-only borrow, so every mutation THROUGH it (`s.v.x=`, `s.v[i]=`,
    /// `s.v+=`) is rejected, while a rebind `s.v = other` is allowed.  Composes with
    /// `const_field`: `const v: const T` is fully frozen.  @PLN40 Phase 2 (deep-frozen
    /// records); enforced by `validate_write`'s LHS chain-walk.
    pub value_const: bool,
    /// L7: init(expr) field — stored at creation, writable after. `$` allowed.
    pub init: bool,
    /// This attribute is allowed to be null in the substructure.
    pub nullable: bool,
    /// This attribute is holding the primary reference of its records.
    pub(crate) primary: bool,
    /// Hidden return-mechanism parameter added by `text_return` or `ref_return`.
    /// Not a user-declared parameter — should be excluded from dep propagation.
    pub hidden: bool,
    /// C23-R7 — the compiler made this name (`__retbuf`, `__brk_x`, a closure's `x__own`); a
    /// program's parameter or a local promoted to a hidden buffer keeps the program's name.
    /// Each site that adds a hidden attribute says which.
    pub name_made: bool,
    /// `@FR-R-WorkBuffer` — this hidden parameter is a WORK BUFFER: a vector local of the
    /// body that never leaves its frame, promoted to storage the caller supplies.  Hidden
    /// and compound like a return buffer, but not one: it carries no result, so every
    /// route that builds a frame by hand (the argv entry, a par worker, the shared-cdylib
    /// bridge, the engine host, placement) reads this mark to hand it a scratch store or
    /// the null sentinel — never the caller's offered result record.
    pub work_buffer: bool,
    /// @PLN187 (C140) — a field declared `pub`: outside its file it can be read, written,
    /// matched and named in a literal.  Every field is private to its file without it.
    pub pub_field: bool,
    /// The initial value of this attribute if it is not given.
    pub value: Value,
    /// A constraint expression checked on every field write.
    /// Parsed from `assert(expr)` or `assert(expr, message)` in field definitions.
    pub check: Value,
    /// Optional message for a failed constraint check.
    pub check_message: Value,
    /// Post-2c: when the field's declared type was an integer alias with a
    /// `size(N)` annotation (e.g. `i32`), this holds the alias def_nr so
    /// `fill_database` / codegen can consult `forced_size(alias_nr)`.  `0`
    /// means "no alias" — fall back to the limit()-based heuristic.
    /// @PLN187 — where this parameter's or field's DECLARED type names a `type` alias.
    pub fact: AliasFact,
    pub alias_d_nr: u32,
    /// P213: for fn-ref struct fields, the def_nr of the lambda assigned
    /// at the (single) construction site.  Used by `fill_database`'s
    /// `Type::Function` arm to look up the lambda's `closure_record`
    /// schema and register `cb__closure_rec` as `Parts::Vector(closure_kt)`.
    /// `u32::MAX` = no capturing-lambda assignment seen yet (or never
    /// will be — non-capturing case).  Heterogeneous shapes (different
    /// lambdas with different capture schemas) are rejected at the
    /// second assignment site by `set_field_check`.
    pub assigned_lambda_d_nr: u32,
    /// @PLN86 P6.8 (F8b) — the `group#right` capability links the host put on this
    /// member: a struct field's read/update/append rights, or a function parameter's
    /// `…#default` lock.  The single home for both (one fact, one place), so they
    /// round-trip through the IR store (`ATTR_LINKS`) — a warm-cached host type / library
    /// keeps its links instead of losing them with the parser side-maps.  Empty = an
    /// unlinked member.
    pub links: Vec<String>,
    /// @PLN35 — the field marked `#lexeme` on a token-enum variant carries the token's surface
    /// text, so a bare literal in a slice pattern (`[ "fn", … ]`) matches against it (see
    /// `parse_vector_match`'s literal-element path).  Set while parsing the enum, read when a
    /// pattern desugars — in another file too, whose enum is placed from a header, so the IR
    /// store carries it (@PLN249 B10).
    pub lexeme: bool,
}

impl Argument {
    /// C23-R7 — a parameter the parser read from a parameter list: the program's name.
    #[must_use]
    pub fn var_name(&self) -> crate::variables::VarName<'_> {
        crate::variables::VarName::written(&self.name)
    }
}

impl Attribute {
    /// C23-R7 — this parameter's name as its variable is bound: a hidden parameter is the
    /// compiler's (a return buffer, a work buffer), every other the program's.
    #[must_use]
    pub fn var_name(&self) -> crate::variables::VarName<'_> {
        crate::variables::VarName::new(&self.name, self.name_kind())
    }

    /// Is this a hidden `&text` the function writes its text into ([`Definition::text_work_buffers`])?
    #[must_use]
    pub fn is_text_buffer(&self) -> bool {
        self.hidden && matches!(&self.typedef, Type::RefVar(t) if matches!(**t, Type::Text(_)))
    }

    /// C23-R7 — whose name this parameter's is (see [`Self::var_name`]).
    #[must_use]
    pub fn name_kind(&self) -> crate::variables::NameKind {
        if self.name_made {
            crate::variables::NameKind::Made
        } else {
            crate::variables::NameKind::Written
        }
    }

    /// Is this a `&` collection parameter the function may write its caller's collection through?
    #[must_use]
    pub fn takes_member(&self) -> bool {
        !self.value_const
            && matches!(self.typedef.base(), Type::RefVar(inner)
                if crate::data::is_collection(inner.base()))
    }

    /// `@FR-B-Name` — what the compiler asks of this parameter's name: its label when the
    /// compiler made the parameter (a hidden buffer, a dispatcher's), empty when the program
    /// wrote it (C23-R12).  Every test of a compiler prefix reads this; a message reads `name`.
    #[must_use]
    pub fn label(&self) -> &str {
        if self.name_made { &self.name } else { "" }
    }
}

/// The prefix of a fn field's UNION closure record, before the name of the first record it
/// unites.  A lambda's own record is `__closure_<function>_<n>`, so what follows `__closure_`
/// here starts with a digit and then a letter: no function name does, and `__closure_u_` was
/// also the start of every closure record of a function called `u`.
pub const UNION_RECORD: &str = "__closure_0u_";

/// The name of a union record that closures of several files share starts so: the program's, no
/// one file's (`Parser::settle_field_fills`).
pub const PROGRAM_RECORD: &str = "__closure_0u_0p_";

/// What follows a capture's name in the name of its EXIT slot, the hidden slot of a fn field's
/// closure record by which that record takes the frame's store over (`@FR-L-CapOwn`).  A `#` is
/// in no name a program writes, so no captured variable is taken for one.
pub const EXIT_SLOT: &str = "#exit";

impl Debug for Attribute {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format!("{}:{}", self.name, self.typedef))
    }
}

/// Plan-06 phase 5a (DESIGN.md D8.1) — purity classification of a
/// function definition for the `is_par_safe` analyser.
///
/// Set by the `#pure` and `#impure(category)` annotations parsed
/// from `default/*.loft` (and user code, future).  Phase 5b's
/// analyser uses this to short-circuit: a worker fn that calls a
/// `Pure` or `Impure(HostIo|Prng|Io)` stdlib fn is itself still
/// par-safe; calls into `Impure(ParentWrite|ParCall)` are rejected.
///
/// `Unknown` (the default) means "no annotation provided" — phase
/// 5b conservatively treats this as `Impure(ParentWrite)` to avoid
/// false-positive par-safety classifications.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Purity {
    /// No annotation — conservatively treated as parent-write
    /// impure by the analyser to avoid false positives.
    #[default]
    Unknown,
    /// `#pure` — the value is the only effect: no observable side effect, no parent-store
    /// write, and (what a native's declaration also promises) it always returns and reports
    /// nothing, so `@FR-R-PureReuse` may compute a call ahead of a test that skipped it.
    /// Always par-safe.
    Pure,
    /// `#impure(category)` — observable side effect, classified by
    /// category for the par-safety analyser's per-call check.
    Impure(ImpureCategory),
}

/// Plan-06 phase 5a (DESIGN.md D8.1) — sub-classification of
/// observable side effects.  Distinguishes "writes parent state"
/// (forbidden in par workers) from "has side effects but doesn't
/// write parent state" (allowed; host bridges serialise).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ImpureCategory {
    /// Host I/O — log_*, print, file read/write through host
    /// bridges.  Allowed in par workers; the host serialises.
    HostIo,
    /// PRNG state mutation — random_int, random_seed, etc.  Allowed
    /// in par workers (non-deterministic across runs but correct).
    Prng,
    /// Filesystem / network I/O beyond host_io — write_file,
    /// delete_file, network ops.  Allowed in par workers; user
    /// accepts that I/O happens in parallel.
    Io,
    /// Writes to a parent-side store via its first argument
    /// (vector_add, hash_set, vector_insert, vector_remove, etc.).
    /// Compile error in par workers when first arg is non-local.
    ParentWrite,
    /// Spawns parallel workers — par, par_fold, parallel_for.
    /// Allowed if inner worker fn is par-safe (DESIGN.md D8 R2);
    /// the analyser recurses.
    ParCall,
}

/// Which length-counted key form a definition name has ([`Data::split_key`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyKind {
    /// `t_<LEN><spelling>_<method>` — a method, keyed on its receiver's spelling.
    Method,
    /// `f_<LEN><spelling>_<name>` — a free member of an overload set, keyed on the spelling
    /// of every declared parameter.
    FreeOverload,
    /// `i_<LEN><spelling>_<template key>` — an INSTANCE of a generic: the identity spelling
    /// of every type it binds, joined with `#`, then the key of the template it was made from
    /// (`D-Key`, @PLN165).
    Instance,
}

/// A length-counted definition key read back into its parts by [`Data::split_key`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyParts<'a> {
    pub kind: KeyKind,
    /// The length-counted part: a receiver's spelling, or a full parameter spelling.
    pub spelling: &'a str,
    /// What follows the `_` separator — the name the source wrote.
    pub rest: &'a str,
}

#[derive(Clone, PartialEq, Debug)]
pub enum DefType {
    // Not yet known, must be filled in after the first parse pass.
    Unknown,
    // A normal function cannot be defined twice.
    Function,
    // Dynamic function, where all arguments hold references to multiple implementations we can choose
    Dynamic,
    // The possible values are EnumValue definitions in the childs.
    Enum,
    // The parent is the Enum.
    EnumValue,
    // A structure, with possibly conditional fields in the childs.
    Struct,
    // A vector with a unique content (can be a base Type, Struct, Enum or Vector)
    Vector,
    // A type definition, for now only the base types.
    Type,
    // A static constant.
    Constant,
    // A generic function template parameterised by a single type variable.
    // Not compiled until instantiated at a concrete call site.
    Generic,
    // I2: an interface declaration — a named set of required method signatures.
    // Method stubs are stored as attributes on this definition.
    // Used by bounded generics (<T: InterfaceName>) for satisfaction checking (I6).
    Interface,
    // @PLN165 D2 (`D-Template`): a generic STRUCT or ENUM — `struct Box<T> { v: T }`.  Its own
    // kind, so every site that asks `def_type == Struct` reads a template as NOT a struct: it
    // is never laid out and never emitted.  Its instances (`Box<integer>`) are ordinary
    // structs, minted per argument list.
    TypeTemplate,
}

impl Display for DefType {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format!("{self:?}"))
    }
}

impl DefType {
    /// The kind as a diagnostic names it, article included: "an enum", "a type template".
    #[must_use]
    pub fn described(&self) -> &'static str {
        match self {
            DefType::Unknown => "an undefined name",
            DefType::Function | DefType::Dynamic => "a function",
            DefType::Enum => "an enum",
            DefType::EnumValue => "an enum variant",
            DefType::Struct => "a struct",
            DefType::Vector => "a vector type",
            DefType::Type => "a type",
            DefType::Constant => "a constant",
            DefType::Generic => "a generic function",
            DefType::Interface => "an interface",
            DefType::TypeTemplate => "a type template",
        }
    }
}

pub use crate::database::{LinkedFieldGroup, LinkedFieldKind};

/// [`Definition::op_priority`] of a `#hot` operator: the first slots, run inline.
pub const OP_HOT: u8 = 0;
/// [`Definition::op_priority`] of an operator with no priority mark.
pub const OP_NORMAL: u8 = 1;
/// [`Definition::op_priority`] of a `#cold` operator: the last slots, two-byte opcodes.
pub const OP_COLD: u8 = 2;

/// A deviation from the coding standard written above a routine, with its reason
/// (`@FR-F-Mark`, @C199): it says the routine departs from one rule
/// on purpose.  Kept on the definition; what checks it comes with the standard's later steps.
#[derive(Debug, PartialEq, Clone)]
pub enum RoutineMark {
    /// `#recursive "<what bounds the depth>"`, or `#recursive unbounded "<why>"`.
    Recursive { unbounded: bool, why: String },
    /// `#long "<why it is one routine>"`: over 100 lines.
    Long(String),
    /// `#unmeasured "<why>"`: outside the measured set on purpose.
    Unmeasured(String),
    /// `#allocates "<what keeps that safe>"`: measured, and reaches the heap once warm.
    Allocates(String),
}

/// What a marker above a loop with no end of its own says (@PLN244 § The markers).
#[derive(Debug, PartialEq, Clone)]
pub enum LoopMarkKind {
    /// `#ends "<what ends it>"`.
    Ends(String),
    /// `#bound <expression>`: at most that many rounds, checked outside a shipped build
    /// (`@FR-F-Bound`, `Parser::loop_bound_check`).
    Bound(Value),
    /// `#endless "<why>"`: it runs until something outside stops it.
    Endless(String),
    /// `#decreases <measure>`: an integer that is at least 0 where each round starts and below
    /// its value at the round before, checked outside a shipped build (`@FR-F-Decreases`,
    /// `Parser::loop_decreases_check`).
    Decreases(Value),
}

/// A loop's marker, at the `for` or `while` it stands above.
#[derive(Debug, PartialEq, Clone)]
pub struct LoopMark {
    pub at: Position,
    pub kind: LoopMarkKind,
}

/// Game definition, the data cannot be changed, there can be instances with differences
// `Definition` is the parser's per-definition RECORD, and its boolean columns are independent
// facts about one definition rather than a state machine that could be an enum — `bound_holder`
// is a fact about what a name IS, and it does not exclude any of the others.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone)]
pub struct Definition {
    /// Is this a bound HOLDER — a generic's type variable, or an interface's associated type?
    ///
    /// Set by `create_bound_method_stubs`, which is the one place that knows.  A DURABLE flag
    /// and not a structural test: `is_type_var_placeholder` is the natural reading and does not
    /// survive the two passes, so an associated type keyed as concrete on pass 1 and as a
    /// holder on pass 2.  Read by `Data::key_type_name`.
    pub bound_holder: bool,
    pub name: String,
    pub source: u16,
    /// Type of definition.
    pub def_type: DefType,
    /// Parent definition for `EnumValue` or `StructPart`. Initial `u32::MAX`.
    pub parent: u32,
    /// The index behind [`Data::children_of`]: this definition's first child, and the next
    /// child of its own parent, as definition numbers (`u32::MAX` = none), kept in ascending
    /// order.  DERIVED from `parent` and written only by [`Data::set_parent`] and the index
    /// rebuild, so a variant lookup walks the enum's variants and not every definition in
    /// the program (@PLN166 B4: `enums_with_variant` scanned the whole table once per enum
    /// per call, 3.5 % of a compile).  Two links inside the record rather than a list per
    /// definition, so the index allocates nothing the front-end allocation ratchet could see.
    pub(crate) first_child: u32,
    pub(crate) next_sibling: u32,
    /// The source file position where this is defined, only allow redefinitions within the same file.
    /// This might eventually also limit access to protected internals.
    pub position: Position,
    /// Allowed attributes
    pub attributes: Vec<Attribute>,
    /// Allowed attributes on name
    pub attr_names: HashMap<String, usize>,
    /// Related type for fields, and the return type for functions
    pub returned: Type,
    /// Whether the return type was declared `not null` (only meaningful for functions)
    /// @PLN187 — where the DECLARED result type names a `type` alias (`-> Handle`,
    /// `-> (Handle, u8)`); for an alias definition, where its right-hand side does.
    /// `returned` holds the underlying type; this keeps what a caller in another file sees,
    /// so a non-`pub` alias can stay abstract there (C140).
    pub returned_fact: AliasFact,
    /// `@FR-R-CompleteWrite`: this function's mints that skip the default prefill.
    pub no_prefill: NoPrefill,
    pub returned_not_null: bool,
    /// Rust code
    pub rust: String,
    /// Native symbol name for `#native "symbol"` extern dispatch; empty if not native.
    pub native: String,
    /// loft#2227 — for a `#native` with a heap answer, the type id its answer is copied out
    /// with when the native built it in an argument's store (`Stores::own_bridge_answer`): the
    /// ELEMENT type of a vector answer, the record type of a record answer.  `u16::MAX` for
    /// every other definition.  Set by the parser, which alone may register a type.
    pub native_answer_tp: u16,
    /// The function's call-gate capability link — a `group#right` token written in
    /// the signature (@PLN86, e.g. `fs#read`); empty if unlinked.  The sandbox
    /// admission walk gates a TRUSTED symbol against the active profile's grants; a
    /// sandboxed def's own link is ignored (its capabilities derive from what it
    /// reaches, not a self-label).
    ///
    /// Persisted through the IR store (`DEF_CAP`) so a `#cap`-tagged stdlib loaded
    /// from the `LOFT_STDLIB_CACHE` bundle still gates correctly; mirrored in
    /// `selfhost/src/ir.loft` (`Definition.cap`).
    pub cap: String,
    /// Interpreter operator code
    pub op_code: u16,
    /// Position inside the generated code
    pub code_position: u32,
    /// Code length for this function
    pub code_length: u32,
    /// Entry in the known types for the database
    pub known_type: u16,
    /// Whether this definition was declared with `pub`.
    pub pub_visible: bool,
    /// @PLN46 W2 — `#null_safe`: the author asserts every nullable parameter
    /// tolerates null and yields a defined result, so the undefended-fault warning
    /// is suppressed for a fault-prone expression passed DIRECTLY as an argument.
    /// Persisted through the IR store (`DEF_NULL_SAFE`) so a `#null_safe`-annotated
    /// stdlib helper loaded from the `LOFT_STDLIB_CACHE` bundle still suppresses;
    /// mirrored in `selfhost/src/ir.loft` (`Definition.null_safe`).
    pub null_safe: bool,
    /// A standard-library operator's dispatch priority, from `#hot` / `#cold`: [`OP_HOT`] runs
    /// inline in the lean loop on its registers and takes a one-byte opcode, [`OP_COLD`] is
    /// rare and takes a two-byte one, [`OP_NORMAL`] is everything else.  Read at parse time
    /// (`Data::op_code`) and by the `fill.rs` generator.  The image carries it as `op_hot` /
    /// `op_cold` (`DEF_OP_HOT`, `DEF_OP_COLD`), so the loft interpreter numbers the operators
    /// by the same rule.
    pub op_priority: u8,
    /// @PLN102 arc C — `#superseded "Y"`: the bare name of the successor symbol
    /// this callable is superseded by (e.g. `"write_through"`).  Empty = not
    /// superseded.  Set by the `#superseded` attribute; step 1 only parses +
    /// stores it (nothing reads it yet, so it is inert).  A later step reads it
    /// at the call chokepoint to steer an OWNED-source caller toward `Y`, and a
    /// `make ci` lint checks `Y` resolves and this body is a shim over it.
    /// Persisted through the IR store (`DEF_SUPERSEDED`) so a `#superseded`
    /// stdlib symbol loaded from the `LOFT_STDLIB_CACHE` bundle keeps its mark;
    /// mirrored in `selfhost/src/ir.loft` (`Definition.superseded`).
    pub superseded: String,
    /// @PLN24 arc A — the C symbol a `#c` binding names, e.g. `"PQstatus"`.
    /// Empty = not a C binding.  Deliberately NOT stored in `native`: that
    /// field means "dispatch this as a Rust native symbol", and a `#c` function
    /// is not one — reusing it would route the call into the Rust bridge
    /// registry instead of leaving arc A inert.
    ///
    /// Persisted through the IR store (`DEF_C_SYMBOL`) so a cached program does
    /// not come back with the binding silently unbound; mirrored in
    /// `selfhost/src/ir.loft` (`Definition.c_symbol`).
    pub c_symbol: String,
    /// @PLN24 arc A — the C signature exactly as declared, e.g. `"int(void*)"`.
    /// Empty = not a C binding.
    ///
    /// Kept as the author's own spelling rather than a parsed structure,
    /// because the widths it resolves to depend on the TARGET (`long` is 64
    /// bits on Linux, 32 on Windows) — so the portable thing to persist is the
    /// text, and `c_signature::of` is the single place that turns it into
    /// widths.  Nothing may re-derive those from the loft types: `integer` is
    /// i64 whatever the C function takes, which is the whole point.
    pub c_sig: String,
    /// Definition number of the closure record struct for capturing lambdas.
    /// `u32::MAX` if this function does not capture.
    pub closure_record: u32,
    /// Plan-22 phase 01 — names of captured bindings whose value is
    /// mutated inside the lambda body.  Empty for non-capturing
    /// lambdas, for read-only captures (case A), and for non-lambda
    /// definitions.  Populated by `Parser::collect_mutated_captures`
    /// after the lambda body is parsed.  Phases 02-05 consume this
    /// to drive case B/C/D classification + lowering.
    pub mutated_captures: Vec<String>,
    /// Plan-22 phase 02d-i — names of LOCAL bindings in THIS
    /// function's scope that are captured-and-mutated by some
    /// inner lambda, where the local's type is a scalar
    /// (Integer / Text / Float / Single / Boolean / Character /
    /// plain Enum).  Populated by the accumulator pass when an
    /// inner lambda's `mutated_captures` includes scalar-typed
    /// names: we push those names onto the parent function's
    /// `scalars_to_box` so a future 02d-iii pass can rewrite the
    /// outer binding to a hidden cell.
    ///
    /// The accumulator runs in pass 1 (right after each lambda's
    /// mutation walker), so by pass 2 the parent function knows
    /// which of its locals need boxing — required because the
    /// outer-binding decision happens at variable-init time
    /// (BEFORE the lambda literal is parsed).
    ///
    /// Detection-only at phase 02d-i: the field is populated but
    /// not yet consumed.  Phase 02d-iii does the actual
    /// outer-binding rewrite.
    pub scalars_to_box: Vec<String>,
    /// I2: for generic functions — the `def_nr`s of all required interface bounds.
    /// Empty for non-generic or unbounded generic functions.  Multiple bounds (`<T: A + B>`)
    /// are stored as multiple entries; checked for conflicting method signatures at I6.
    pub bounds: Vec<u32>,
    /// @PLN165 D2 — a TYPE TEMPLATE's variables (their placeholders) in HEADER order, which is
    /// the order `Box<integer, text>` binds its arguments in.  Empty for anything else.
    pub type_params: Vec<u32>,
    /// @PLN165 D3 — the type template this struct was minted from (`Box<integer>` → `Box`), or
    /// `u32::MAX`.  A stored fact: reading it back out of the instance's NAME is the decoder
    /// problem finding 3 names.  For an arm of a `parallel` block, the function it was taken
    /// from (`scopes::arm_bodies`).
    pub instance_of: u32,
    /// @PLN165 D3 — the instance's type arguments, in the template's header order.
    pub instance_args: Vec<Type>,
    /// @PLN165 arc E — `#builtin`: this stdlib declaration is a built-in's SIGNATURE — its
    /// place in the name's overload set, its method spelling, what hover and the API listing
    /// read — and a call that selects it lowers through the compiler's special form of its
    /// name, as the bare call always has.  A marker on the declaration, never a name test.
    /// Persisted through the IR store (`DEF_BUILTIN`), mirrored in `selfhost/src/ir.loft`.
    pub builtin: bool,
    /// @FR-F-Test (C23-R10) — written `#test`: a zero-parameter function the test runner and a
    /// program without `main` run as a test.  Persisted through the IR store (`DEF_TEST_MARK`).
    pub test_mark: bool,
    /// @PLN244 — the deviation markers written above this routine ([`RoutineMark`]).  Not
    /// persisted through the IR store yet: nothing reads them from a cached library.
    pub marks: Vec<RoutineMark>,
    /// @PLN244 — the markers above the loops of this routine's body ([`LoopMark`]), in
    /// source order.
    pub loop_marks: Vec<LoopMark>,
    /// C23-R7 — the compiler made this definition (a lambda, its closure record, a parameter
    /// default's function, ...): it is filed under [`made_key`] in the name index, so no name a
    /// program writes reaches it, and a program may define the same name for itself.
    /// Persisted through the IR store (`DEF_MADE`).
    pub made: bool,
    /// @PLN182 — written `operator` in place of `fn`: a call of this method is what an
    /// operator form on its `self` type reaches (`a < b` → `compare`).  A plain `fn` of the
    /// same name is an ordinary method.  Persisted through the IR store (`DEF_OPERATOR_FORM`), so
    /// a cached stdlib keeps the mark; mirrored in `selfhost/src/ir.loft`.
    pub operator_form: bool,
    /// `@FR-Const-Foreign` — the declared return type is `-> const T`: the producer hands out
    /// data loft does not own (a mapped file, a library's adopted buffer), so the value is
    /// value-const and a binding of the call's result takes `(Const-Value)` (@C139).
    /// Persisted through the IR store (`DEF_RETURNED_CONST`), so a cached stdlib keeps it;
    /// mirrored in `selfhost/src/ir.loft`.
    pub returned_const: bool,
    /// `@FR-B-RefType-Return` — declared `-> &T`: returns a caller place rather than a value.
    /// Persisted through the IR store (`DEF_RETURNED_REF`), mirrored in `selfhost/src/ir.loft`.
    pub returned_ref: bool,
    /// `@FR-B-RefType-Return` — in-memory cache of the single borrowed parameter index (`u16::MAX`
    /// when unresolved or not a place-returning function).
    pub returned_ref_param: u16,
    /// `@FR-B-RefType-Return`, `@FR-L-OutOfLine` — true when `returned_ref` returns an out-of-line
    /// child-rec field (`OpGetField` inside `OpRefFromChildRec`), so callers wrap the call in
    /// `OpRefFromChildRec`.
    pub returned_ref_ool: bool,
    /// `@PLN237` — what each store does in this body, over every path, in the source's terms:
    /// one `store=… named=… in=… holds=… ends=… returned` line per store, written by the store
    /// records' graphs where an image is emitted after the scope pass (`LOFT_EMIT_SCOPED`,
    /// `store_records::store_facts`); "" elsewhere.  Persisted through the IR store
    /// (`DEF_STORE_FACTS`), mirrored in `selfhost/src/ir.loft`, printed as `[state]` lines.
    pub store_facts: String,
    /// DbRef into CONST_STORE for pre-built vector constants.
    /// `None` for non-constant definitions or constants that couldn't be pre-built.
    pub const_ref: Option<crate::keys::DbRef>,
    /// `@FR-R-Const` — the CONSTANT definition a literal-bodied function stands for, or
    /// `u32::MAX`.  A zero-parameter function whose whole body is one vector literal over
    /// literals (`fn codes() -> vector<integer> { [32, 33, …] }`) is given a synthetic
    /// `DefType::Constant` twin holding that literal, pre-built once in `CONST_STORE` like
    /// a top-level constant; `const_fn::rewrite` answers a call that only READS the result
    /// with a view of it (`OpConstRef`) instead of the call.  Parse-time only: the scope
    /// pass consumes it before the bundle is written, so the codec omits it.
    pub literal_const: u32,
    /// Post-2c: explicit `size(N)` annotation on an integer subtype
    /// (e.g. `pub type i32 = integer size(4);`).  `None` means use the
    /// limit()-based heuristic; `Some(n)` forces the stored-width to n
    /// bytes (n ∈ {1, 2, 4, 8}).
    pub forced_size: Option<u8>,
    /// Plan-06 phase 5a (DESIGN.md D8.1) — purity classification set
    /// by `#pure` / `#impure(category)` annotations.  Default
    /// `Purity::Unknown` (no annotation provided); phase 5b's
    /// `is_par_safe` analyser treats unknown as ParentWrite-impure
    /// for safety.
    pub purity: Purity,
    /// Linked-field groups on this definition's attributes.
    /// Used **exclusively** for tuple elements (one group covering all
    /// `_0`, `_1`, …).
    /// Empty for ordinary user-defined structs.
    pub field_groups: Vec<LinkedFieldGroup>,
    /// Origin tag for definitions the compiler synthesises rather than
    /// the user declaring directly.  `None` for user-written defs
    /// (the common case); `Some(reason)` identifies the synthesis
    /// site (e.g. `"enum_dispatcher"` for the polymorphic stub
    /// `create_enum_dispatch_fn` builds when only per-variant impls
    /// exist).  Used by parser fallbacks (e.g. method-on-parent-enum
    /// dispatch in `parser/fields.rs`) that must distinguish
    /// user-declared methods from auto-generated stubs to avoid
    /// silently bypassing intentional compile-time errors.  The
    /// reason string is `&'static` for zero-cost comparison and easy
    /// grep.
    pub synthetic: Option<&'static str>,
}

/// The closures a function of `params` takes, as a mask, where it answers one.
pub(crate) fn closures_taken<'a>(params: impl Iterator<Item = &'a Type>, answer: &Type) -> u64 {
    let closure = |tp: &Type| matches!(tp.base(), Type::Function(..));
    if !closure(answer) {
        return 0;
    }
    (params.take(64).enumerate())
        .filter(|(_, tp)| closure(tp))
        .fold(0, |mask, (i, _)| mask | (1 << i))
}

impl Definition {
    /// A function the COMPILER wrote, not the author: a lambda's body (`__lambda_*`), an arm of a
    /// `parallel` block (`__arm_*`), or a
    /// default value lowered into a function of its own (`__dflt_*`, loft#699 for a parameter,
    /// loft#703 for a field).  Never an entry point or a test, whatever its signature: a
    /// default's function has no parameter when its value reads none, and every runner that
    /// counted zero-parameter functions ran it as a test — the C test harness then kept the
    /// collection it built.  The marker of a `par` body (`__par_template`) is one too: it has no
    /// body to run.  Every runner's selection asks this one question.
    #[must_use]
    pub fn is_compiler_written_fn(&self) -> bool {
        self.label().starts_with("n___lambda_")
            || self.label().starts_with("n___dflt_")
            || self.label().starts_with("n___arm_")
            || self.label() == "n___par_template"
    }

    /// Is `def` a CORPUS ENTRY POINT — a function a `tests/scripts/` harness may call on its own
    /// in a file that declares no `main`?
    ///
    /// The corpus is a DIFFERENTIAL: the same file, both backends, the same answer.  That holds
    /// only while both halves run the same SET of functions, so the question has to have ONE
    /// answer.  It did not: one harness excluded value-returning helpers and the other
    /// did not, so 165 zero-parameter value-returning functions across 66 corpus files were
    /// executed on the native pass and on no other — and a differential that runs different code
    /// on its two sides cannot report a divergence.
    ///
    /// The three exclusions, and why each is not a style rule:
    ///
    /// * a **parameter** cannot be supplied, so the call cannot be made at all — hidden
    ///   `__work_` / `__ref_` buffers are the compiler's, not the author's, and do not count;
    /// * a **generator** (`-> iterator<T>`) must be driven by a `for`, and calling one standalone
    ///   runs none of its body;
    /// * a **value-returning** helper hands back a store the call then throws away, which leaks
    ///   it — and the convention the corpus is written to is that entry points return `Void` and
    ///   helpers return values for assignment.
    ///
    /// `src/main.rs`'s shipped native entry-point generator asks the same question about the
    /// tests of a program without `main` and says so in as many words: *"a generated entry point that runs a
    /// different SET than the interpreter is a backend divergence the suite reads as a wrong
    /// answer."*  This is that sentence applied to the two TEST harnesses.
    /// Declared in `default/` — the standard library.
    #[must_use]
    pub fn is_stdlib(&self) -> bool {
        self.position.file.is_stdlib()
    }

    #[must_use]
    pub fn is_corpus_entry_point(&self) -> bool {
        if !matches!(self.def_type, DefType::Function) {
            return false;
        }
        if !self.name.starts_with("n_") || self.is_compiler_written_fn() {
            return false;
        }
        if self.position.file.is_stdlib() {
            return false;
        }
        // Only the AUTHOR's parameters count: `text_return` / `ref_return` add hidden buffers.
        if self
            .attributes
            .iter()
            .any(|a| !a.label().starts_with("__work_") && !a.label().starts_with("__ref_"))
        {
            return false;
        }
        matches!(self.returned, Type::Void)
    }

    // ─── @PLN11 arc C — store-backed-field read seam ───────────────────────
    //
    // Read accessors for the `Definition` fields that live in the store schema
    // (`src/ir_schema_gen.rs`).  Routing reads through these methods (rather than
    // touching the `pub` fields directly) is the precondition for swapping the
    // representation to store-backed per subsystem (§ Incremental migration):
    // when the swap lands, the method body reads the store instead of `self`,
    // and every call site is already correct.  Today they are thin field reads —
    // no behaviour change.  The codegen-DERIVED fields (`code_position` /
    // `code_length`) are intentionally NOT seamed: they are recomputed on load,
    // never stored, so they stay native.

    /// Definition name (`n_<fn>` / type name / …).
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// C23-R7 — the name when the compiler made this definition, else `""`: what every test of
    /// a compiler family's prefix (`n___lambda_`, `__closure_`, `__cell_`, ...) reads, so a
    /// program's definition of such a name is an ordinary one.  Messages read [`Self::name`].
    #[must_use]
    pub fn label(&self) -> &str {
        if self.made { &self.name } else { "" }
    }

    /// Is this the UNION closure record of a fn field (`@FR-L-CapOwn`): the one record that
    /// every lambda written into that field shares ([`UNION_RECORD`])?
    #[must_use]
    pub fn is_union_record(&self) -> bool {
        self.label().starts_with(UNION_RECORD)
    }

    /// Is this a union record closures of several files share ([`PROGRAM_RECORD`])?
    #[must_use]
    pub fn is_program_record(&self) -> bool {
        self.label().starts_with(PROGRAM_RECORD)
    }

    /// `#native "symbol"` extern symbol, or empty.
    #[must_use]
    pub fn native(&self) -> &str {
        &self.native
    }

    /// The function's `group#right` call-gate link (@PLN86), or empty if unlinked.
    #[must_use]
    pub fn cap(&self) -> &str {
        &self.cap
    }

    /// `#null_safe` (@PLN46 W2): the author asserts nullable params tolerate null.
    #[must_use]
    pub fn null_safe(&self) -> bool {
        self.null_safe
    }

    /// `#builtin` (@PLN165 arc E): a call selecting this declaration lowers through the
    /// special form of its name.
    #[must_use]
    pub fn builtin(&self) -> bool {
        self.builtin
    }

    /// Written `operator` (@PLN182): the method an operator form on its `self` type reaches.
    #[must_use]
    pub fn operator_form(&self) -> bool {
        self.operator_form
    }

    /// `#superseded "Y"` (@PLN102 arc C): the bare successor-symbol name this
    /// callable is superseded by, or empty if not superseded.  Inert in step 1
    /// (parsed + stored only); a later step reads it to steer owned-source callers.
    #[must_use]
    pub fn superseded(&self) -> &str {
        &self.superseded
    }

    /// If this is a method — stored `t_<LEN><Type>_<method>` (LEN = chars in the
    /// receiver type name) — the `t_<LEN><Type>_` prefix (e.g. `t_4text_` for a
    /// `text` method); `None` for a free fn (`n_…`) or operator (`Op…`).
    #[must_use]
    pub fn method_type_prefix(&self) -> Option<&str> {
        let key = Data::split_key(&self.name).filter(|k| k.kind == KeyKind::Method)?;
        Some(&self.name[..self.name.len() - key.rest.len()])
    }

    /// The user-facing name of this definition — the internal `n_` (free fn) or
    /// `t_<LEN><Type>_` (method) prefix stripped, so `t_4text_contains` reads as
    /// `contains`.  Used by diagnostics (the @PLN102 arc-C steer + fold lint).
    #[must_use]
    pub fn display_name(&self) -> &str {
        let mut name = self.name.as_str();
        // An instance displays as its template.
        while let Some(parts) = Data::split_key(name).filter(|k| k.kind == KeyKind::Instance) {
            name = parts.rest;
        }
        name = name.split('@').next().unwrap_or(name);
        if let Some(parts) = Data::split_key(name).filter(|k| k.kind == KeyKind::Method) {
            return Data::form_of_key(parts.rest);
        }
        // A store instance (`n_grow@st1`, @PLN167 C3) displays as the author's `grow`; an
        // operator's key as its form (`@FR-Op-Name`).
        Data::form_of_key(name.strip_prefix("n_").unwrap_or(name))
    }

    /// Source-file id this definition was parsed from.
    #[must_use]
    pub fn source(&self) -> u16 {
        self.source
    }

    /// Source position where this definition is declared.
    #[must_use]
    pub fn position(&self) -> &Position {
        &self.position
    }

    /// The definition's attributes (struct fields / function parameters).
    #[must_use]
    pub fn attributes(&self) -> &[Attribute] {
        &self.attributes
    }

    /// A `#c` binding: the C symbol is the whole function, on every backend that calls C.
    /// A `#c_twin` becomes one in the C backend's view (`Data::with_c_twins_bound`).
    #[must_use]
    pub fn is_c_binding(&self, body: &Body) -> bool {
        !self.c_sig.is_empty() && body.code == Value::Null
    }

    /// A `#c_twin`: a loft body, which the interpreter and the rustc writer run, and a C
    /// routine the C backend calls in its place.
    #[must_use]
    pub fn is_c_twin(&self, body: &Body) -> bool {
        !self.c_sig.is_empty() && body.code != Value::Null
    }

    /// The related/return type.
    #[must_use]
    pub fn returned(&self) -> &Type {
        &self.returned
    }

    /// The index of this function's hidden RETURN BUFFER attribute — the out-parameter a
    /// caller allocates so the callee can build its heap result straight into the
    /// destination — or `None` for a function that has none.
    ///
    /// The first hidden attribute of a heap type IS the buffer: `ref_return` appends it, and
    /// the `&text` work buffers (`Type::RefVar`) are a different ABI with its own count
    /// ([`Self::text_work_buffers`]).  One home for it, because three sites were asking the
    /// question with three hand-written copies of the same `matches!` — the parser's
    /// `return_buffer` and `nrvo_collapse_tail_set`, and the scope pass's
    /// ownership-transition free — and a free that disagreed with the substitution about
    /// WHICH attribute the buffer is would free a store the caller still owns.
    ///
    /// Reads the attribute type BARE, and that is the conservative direction here rather
    /// than an oversight: a nullable heap return is loft#896's synthetic `__nullable<S>`
    /// enum with its own delivery, so admitting an `Optional` wrapper would hand the buffer
    /// machinery a return that does not use one.  A caller that finds nothing takes no
    /// action; a caller that finds the wrong attribute frees the wrong store.
    #[must_use]
    pub fn hidden_return_buffer_attr(&self) -> Option<usize> {
        self.attributes.iter().position(|a| {
            a.hidden
                && !a.work_buffer
                && matches!(
                    &a.typedef,
                    Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
                )
        })
    }

    /// How many hidden `&text` work buffers this function's ABI expects.
    ///
    /// `text_return` promotes a text local the return value depends on into a hidden
    /// `RefVar(Text)` out-parameter, and a body can ask more than once — a text local at
    /// the `return` and a `??` / `?` / `if` accumulator at the block tail each take one.
    /// A DIRECT call site knows the callee and mints exactly this many; a fn-ref call site
    /// cannot know which function the slot holds, so it mints the most any candidate could
    /// want ([`Data::fnref_text_buffers`]) and the excess is popped where the target IS
    /// known (`State::fn_call_ref`).  One home for the count, so the two sides of that ABI
    /// cannot disagree about what a buffer is.
    /// @PLN10 Phase A — a USER function returning text with no hidden work buffer ("nwb"):
    /// through the shared-store bridge it needs the caller's destination
    /// (`Parser::crosses_text_bridge`).
    #[must_use]
    pub fn returns_bufferless_text(&self, body: &Body) -> bool {
        // nwb = a real loft **Block** body that returns text WITHOUT a `RefVar(Text)`
        // work buffer.  The discriminator is the Block body itself, NOT
        // `rust()/native()` emptiness: an auto-native library fn inlined into a
        // consumer build (main's @C71) has a Block body AND `native()` set, yet is
        // still an ordinary user text fn whose buffered-vs-bufferless shape is
        // decided solely by the presence of the work-buffer attribute.  emit.rs only
        // ever runs this on Block bodies, so a non-Block (FFI-direct / `#rust` / Null)
        // body is correctly excluded here and handled by the other owned-String signals.
        // @PLN25 slice (b): peel `Optional` — a `text?` return uses the same owned-text ABI.
        matches!(self.returned().base(), Type::Text(_))
            && matches!(body.code, Value::Block(_))
            && !self.name().starts_with("Op")
            // A user `&text` parameter is not a work buffer: the buffered-vs-bufferless
            // shape reads the HIDDEN buffers only (`text_work_buffers`), else a function
            // with such a parameter is emitted buffered and returns THROUGH it (loft#1338).
            && self.text_work_buffers() == 0
    }

    /// The parameters a fn-ref call of this function passes VISIBLY: every attribute except
    /// the hidden ones (work buffers, result buffers) and the `__closure` the call reads out of
    /// the fn-ref slot.  A `&text` parameter is visible — it is in the fn type the call site
    /// lowers against, so a count that left it out disagreed with the buffers that site
    /// minted, and the trim in `State::fn_call_ref` left a buffer on the frame.
    #[must_use]
    pub fn fnref_visible_params(&self) -> usize {
        self.attributes
            .iter()
            .filter(|a| !a.hidden && a.label() != "__closure")
            .count()
    }

    #[must_use]
    pub fn text_work_buffers(&self) -> usize {
        self.attributes
            .iter()
            .filter(|a| a.is_text_buffer())
            .count()
    }

    /// Cluster-A (return/bind ownership) — THE one return-ownership query,
    /// shared by both backends.  Answers: *does this function's heap return
    /// BORROW a visible parameter's store (caller must copy / must not free
    /// the source), or is it OWNED/fresh (caller adopts; the callee's source
    /// store is freed via the `0x8000` source-free bit)?*
    ///
    /// Reads `returned().depend()` against the parameter list:
    /// - a dep naming a VISIBLE (non-hidden) attribute → borrowed view (the
    ///   return aliases that parameter; freeing the source would corrupt the
    ///   caller's arg).
    /// - an empty dep → not borrowed (owned/fresh → the source-free bit is set
    ///   and the caller adopts).
    /// - a HIDDEN-only dep (a `ref_return`-promoted `__retbuf`/work-ref attr,
    ///   or the `["??"]` one-buffer marker) → NOT a borrow: the callee minted a
    ///   fresh store into its own buffer param, so the source-free bit stays set.
    /// - an OUT-OF-RANGE dep (def-space list contaminated with a frame var — the
    ///   DEPS_INVENTORY corpus probe found zero of these) → conservatively
    ///   borrowed (never free a maybe-borrowed source), with a debug scream.
    ///
    /// One fact for every reader — see
    /// [STABILITY_REDFLAGS](../doc/claude/STABILITY_REDFLAGS.md) Cluster A (A.4) —
    /// so the backends cannot diverge on the out-of-range / hidden-only edge.
    #[must_use]
    pub fn returns_borrowed_view(&self) -> bool {
        if self.returned_ref {
            return true;
        }
        let attrs = self.attributes();
        self.returned().depend().iter().any(|&d| {
            // A `CALLEE_FRAME_BIT`-tagged note is a closure-internal frame var,
            // never a real attr index; such deps live only on `Type::Function`
            // returns, which the heap-return callers gate out before reaching
            // here.  Assert that invariant so a future caller that violates it
            // is caught rather than silently mis-reading the tag as out-of-range.
            debug_assert!(
                d == u16::MAX || d & 0x8000 == 0,
                "returns_borrowed_view: callee-frame-tagged return dep {d} on \
                 '{}' (closure-internal note reached a heap-return ownership read)",
                self.name()
            );
            // Out-of-range (`None`) = a def-space dep list contaminated with a
            // frame var (the DEPS_INVENTORY corpus probe found zero); scream in
            // debug, then answer conservatively borrowed (never free a
            // maybe-borrowed source).  A visible attr → borrows it; a hidden
            // attr → not a borrow.
            debug_assert!(
                attrs.get(d as usize).is_some(),
                "dep-space violation: returned dep {d} outside attr range of '{}'",
                self.name()
            );
            attrs.get(d as usize).is_none_or(|a| !a.hidden)
        })
    }

    /// loft#1066 — does every `return` in this MONOMORPH hand back a store the body
    /// itself owns, rather than one it borrowed from a parameter?
    ///
    /// A generic template declares `-> T`, which carries no dep, so substitution gives
    /// every monomorph the SAME empty return dep whatever its body does. Both
    /// `f<T>(x: T) -> T { x }` (a borrow of the argument) and
    /// `f<T>(x: T) -> T { y: T = x; y }` (a fresh copy) therefore read as "owned" to
    /// [`Self::returns_borrowed_view`] — which is why the caller-side lift could not be
    /// gated on deps and was gated on the `__retbuf` parameter instead. A monomorph is
    /// built by IR substitution and never gets one, so a fresh store it returned was
    /// owned by nobody: one leaked record per call, on both backends.
    ///
    /// This answers the question deps cannot, from the body. It is a POSITIVE proof and
    /// deliberately an UNDER-approximation: a shape it cannot read answers `false`, which
    /// costs the leak that is already there. Answering `true` wrongly would free a store
    /// the caller still names, and a leak is the better of those two.
    ///
    /// Owned: a `return` of a local, or of a place READ out of a local (`o[0]`, `s.f`) —
    /// a place tail is materialised into a fresh `__ret_N` COPY before it leaves, so what
    /// comes back is this body's store either way. Borrowed: a `return` of a parameter or
    /// of a place read out of one. Unknown, hence `false`: a `return` of a CALL, whose
    /// ownership is the callee's fact and not readable here.
    /// The variable a place chain is ROOTED at — `o[0]`, `s.f`, `v[i].g` all answer the
    /// variable they read out of. `None` when the value is not a place (a call, a literal).
    fn root_var(v: &Value) -> Option<u16> {
        match v.unspan() {
            Value::Var(n) => Some(*n),
            Value::Call(_, args) => args.first().and_then(Self::root_var),
            _ => None,
        }
    }

    /// @PLN157 § V — the variable a return-position struct LITERAL delivers into, when
    /// this body was rewritten to build into its caller's buffer.
    ///
    /// It is an ARGUMENT, and every ownership question below reads an argument as *a store
    /// the caller already holds and this body must not hand over*.  That reading is right
    /// for a VISIBLE parameter (`fn id(a: T) -> T { a }`) and wrong for this one: the hidden
    /// buffer exists FOR the return, and the caller's own lowering — an adopt paired with
    /// `OpFreeRefIfDistinct(__ref_N, v)` — settles at run time whether the store it gets
    /// back is that buffer or a fresh one the callee minted from a null slot.
    ///
    /// `None` once the return publishes a dep: that is `ref_return`'s promoted-buffer ABI,
    /// where the caller COPIES out of the buffer and the borrow reading is the correct one.
    fn value_return_buffer_var(&self, body: &Body) -> Option<u16> {
        if !self.returned.depend().is_empty() {
            return None;
        }
        let a = self.hidden_return_buffer_attr()?;
        let v = body.variables.var(self.attributes[a].var_name());
        (v != u16::MAX).then_some(v)
    }

    /// Does ONE return site hand back a store this body owns?  See
    /// [`Self::monomorph_return_is_fresh`] for what the answer is used for and why it
    /// under-approximates.  `buf` is [`Self::value_return_buffer_var`] — the one argument
    /// that answers "owned" rather than "borrowed".
    fn site_is_fresh(
        v: &Value,
        vars: &crate::variables::Function,
        buf: Option<u16>,
        null_ref: u32,
        self_nr: u32,
    ) -> bool {
        match v.unspan() {
            // A call to ITSELF is fresh when every other site is (loft#1881): a terminating run
            // ends at one of those, and the answer is the AND over all of them, so a body whose
            // other sites borrow is refused on those.  Read as "not proven", a recursive generic
            // copying its base case (`if i == 0 { y: T = v[0]; y } else { ev(v, i - 1) }`) left
            // its result unlifted and leaked one record per inline call, where its concrete
            // twin was lifted and freed (@FR-G-Mono).
            Value::Call(nr, _) if *nr == self_nr => true,
            // Null is a value, not a store — it can neither leak nor dangle.  So is the null
            // REFERENCE (`OpNullRefSentinel()`, `null_ref`), which is how a record-typed
            // `null` tail is spelled: read as "not proven", it refused every instance that
            // ends `… null` after minting on another path, which then leaked one record per
            // inline call where its hand-written twin was lifted and freed (@FR-G-Mono).
            Value::Null => true,
            Value::Call(nr, args) if *nr == null_ref && args.is_empty() => true,
            Value::Var(n) => Self::local_owns(*n, vars, buf),
            // A `return x` hands back `x`.  The scope pass writes one INSIDE a value block
            // whose epilogue frees a local — an operator body that built a `??` or `if`
            // default ends `Object { …; free(default); return __retbuf }` — and read as an
            // unknown shape it refused a body that returns its fresh buffer, so a bounded
            // generic reaching that operator (`fn diff<T: Subtractable>(a, b) -> T { a - b }`)
            // left its result unlifted and leaked one record per inline call (loft#1820).
            Value::Return(inner) => Self::site_is_fresh(inner, vars, buf, null_ref, self_nr),
            // A value-yielding `if` / `match` tail: fresh iff EVERY arm is.
            // Held back while an arm-local of a monomorph was built against the type
            // variable's row and answered a wrong number; with that fixed the arms are
            // ordinary owned locals, and leaving them unclassified only kept the leak.
            // Both arms are required, so one borrowing arm still refuses the whole site —
            // the under-approximation composes rather than being widened away.
            Value::If(_, then, els) => {
                Self::site_is_fresh(then, vars, buf, null_ref, self_nr)
                    && Self::site_is_fresh(els, vars, buf, null_ref, self_nr)
            }
            // A block's value is its tail; an empty one yields nothing to own.
            Value::Block(bl) => bl
                .operators
                .last()
                .is_none_or(|tail| Self::site_is_fresh(tail, vars, buf, null_ref, self_nr)),
            // An `Insert` in tail position yields its last element, as a block does.  It is how
            // loft#2179 spells a returned parameter's copy (`Insert([Set(__ret_param, d),
            // Var(__ret_param)])`, `@FR-F-Ret`): read as an unknown shape, a `match` whose arms
            // return the parameter was "not proven fresh" and its inline result was lifted by
            // nobody — one leaked record per call, where the concrete twin is lifted and freed
            // (`@FR-G-Mono`, loft#2206).
            Value::Insert(ops) => ops
                .last()
                .is_none_or(|tail| Self::site_is_fresh(tail, vars, buf, null_ref, self_nr)),
            // A call THROUGH A FN-REF reaches the `_` arm below and answers "not proven",
            // and that is the honest answer HERE: the target is a runtime value, so this
            // body cannot read the callee's fact.  It is readable one frame up, where the
            // caller named the closure it passed —
            // [`Self::monomorph_fnref_return_slots`] reports which argument positions to
            // resolve and `scopes::monomorph_fnref_return_is_fresh` asks this same
            // question of what they resolve to (loft#1176).
            //
            // ⚠ Not by reading the fn-ref's DEPS.  `scopes::inline_struct_return` decides
            // the same question for a `??` subject with *"only a CAPTURING fn-ref can hand
            // back a store the caller's scope owns"* (loft#1114), and that predicate is
            // inert in THIS position: there the fn-ref is a LOCAL whose type was INFERRED
            // at the bind, so its deps name the closure record, and here it is a PARAMETER
            // whose type was DECLARED (`f: fn(T) -> T`), and a declared fn-type carries no
            // deps whatever value is passed.  Measured: a capturing lambda and a minting
            // one both read "capture-free".  The target's own BODY is what tells them
            // apart, which is why the resolution goes to the definition and not the type.
            other => match Self::root_var(other) {
                Some(n) => Self::local_owns(n, vars, buf),
                // No readable root (a call, a literal-built aggregate): not proven fresh.
                None => false,
            },
        }
    }

    /// Does local `n` OWN what it holds — the return buffer, or a non-parameter that does not
    /// VIEW a parameter through its deps (`@FR-O-Proxy`, the fact the scope pass frees by)?
    /// A loop's element (`for x in v { return x; }`) is a local too, but it depends on the
    /// loop's copy of `v`, which depends on `v`: lifting it freed the caller's own record.
    /// That was hidden while a `null` tail beside it refused the whole body; it is not the
    /// tail that makes the site a borrow.  A dep on a store the frame minted (a vector
    /// local's `__vdb_N`) is ownership, not a view.
    fn local_owns(n: u16, vars: &crate::variables::Function, buf: Option<u16>) -> bool {
        fn views_a_parameter(
            n: u16,
            vars: &crate::variables::Function,
            buf: Option<u16>,
            seen: &mut Vec<u16>,
        ) -> bool {
            if seen.contains(&n) {
                return false;
            }
            seen.push(n);
            vars.tp(n).depend().iter().any(|&d| {
                d < vars.count()
                    && buf != Some(d)
                    && (vars.is_argument(d) || views_a_parameter(d, vars, buf, seen))
            })
        }
        n < vars.count()
            && (buf == Some(n)
                || (!vars.is_argument(n) && !views_a_parameter(n, vars, buf, &mut Vec::new())))
    }

    /// Every value this body can hand back: each explicit `return`, PLUS the body's own
    /// tail.
    ///
    /// The tail matters most and is easy to miss: at the moment the caller's lift asks
    /// about a callee, that callee's tail may still be a bare expression — the `Return`
    /// wrapper is put on by the same scope pass, and whether that has run yet depends on
    /// which function it reached first. Reading only `Return` nodes therefore answers
    /// "no return sites" for the exact definition being asked about.
    fn return_sites(body: &Body) -> Vec<Value> {
        let mut sites: Vec<Value> = Vec::new();
        body.code.walk(&mut |v| {
            if let Value::Return(inner) = v {
                sites.push((**inner).clone());
            }
        });
        // The body is a `Block`, or an `Insert` whose last element is one: the scope pass
        // hoists a join's declaration out in front of the body it binds (loft#1872's
        // `___ret_join`).  Read only as a `Block`, such a body had no tail at all, and the
        // proofs that read these sites answered "not proven" for a body ending in a local.
        let last = match &body.code {
            Value::Insert(ops) => ops.last().unwrap_or(&body.code),
            other => other,
        };
        // A `Loop` tail is no value (`(R-TailSelf)`'s frame loop): the function's values are
        // the `return`s inside it, collected above.
        if let Value::Block(bl) = last
            && let Some(tail) = bl.operators.last()
            && !matches!(tail.unspan(), Value::Return(_) | Value::Loop(_))
        {
            sites.push(tail.clone());
        }
        sites
    }

    /// The fn-ref PARAMETER slots this body's return sites call THROUGH, when every site
    /// is either already proven fresh or exactly such a call — loft#1176.
    ///
    /// [`Self::monomorph_return_is_fresh`] answers `false` for a tail like `f(x)` because
    /// the ownership of what comes back is the callee's fact and `f` is a runtime value.
    /// That fact is not unreachable, only unreachable FROM HERE: at the call site the
    /// caller named the closure it passed, so it can resolve the target and ask the same
    /// body-shaped question of it. This reports which argument positions have to be
    /// resolved for that to be possible.
    ///
    /// `None` — nothing to resolve, because a site is neither fresh nor readable. The
    /// slot must be an ARGUMENT: a call through a fn-ref LOCAL is a different question,
    /// answerable inside this body rather than at the call site, and returning its slot
    /// index would make the caller read its own unrelated argument at that position.
    ///
    /// Pair it with [`Self::has_fnref_return_site`], which asks only whether the answer
    /// DEPENDS on a caller's closure. The two are different questions and a caller that
    /// reads `None` as "no closure involved" gets the unsound half: a body with one
    /// readable fn-ref site and one site this cannot read also answers `None`.
    #[must_use]
    pub fn monomorph_fnref_return_slots(&self, body: &Body, null_ref: u32) -> Option<Vec<u16>> {
        let vars = &body.variables;
        let buf = self.value_return_buffer_var(body);
        let sites = Self::return_sites(body);
        if sites.is_empty() {
            return None;
        }
        let mut slots: Vec<u16> = Vec::new();
        for site in &sites {
            if Self::site_is_fresh(site.unspan(), vars, buf, null_ref, u32::MAX) {
                continue;
            }
            if !Self::fnref_param_site(site, vars, &mut slots) {
                return None;
            }
        }
        if slots.is_empty() { None } else { Some(slots) }
    }

    /// Is `site` a call through a fn-ref PARAMETER, or a branch whose every arm ends in one?  Their
    /// slots go into `slots`.
    fn fnref_param_site(
        site: &Value,
        vars: &crate::variables::Function,
        slots: &mut Vec<u16>,
    ) -> bool {
        match site.unspan() {
            Value::CallRef(v_nr, _) => {
                slots.push(*v_nr);
                vars.is_argument(*v_nr) && matches!(vars.tp(*v_nr).base(), Type::Function(..))
            }
            Value::If(_, t, f) => {
                Self::fnref_param_site(t, vars, slots) && Self::fnref_param_site(f, vars, slots)
            }
            Value::Block(bl) => {
                bl.operators.len() == 1 && Self::fnref_param_site(&bl.operators[0], vars, slots)
            }
            _ => false,
        }
    }

    /// The definitions every return site DELEGATES to, when each site is a direct call —
    /// loft#1273.
    ///
    /// [`Self::monomorph_return_is_fresh`] answers `false` for a tail like `a + b`, whose
    /// lowering is `Call(n_OpAdd, …)`: the ownership of what comes back is the CALLEE's
    /// fact, and this body cannot read another definition. It is not unreachable, only
    /// unreachable from here — `Data` has every definition, so the caller's lift can ask the
    /// same body-shaped question of each target. This reports which ones to ask.
    ///
    /// The fn-ref twin above resolves through the CALLER's closure because the target is a
    /// runtime value; here the target is written in the IR, so no argument has to be
    /// resolved and only the callee's own body is consulted.
    ///
    /// `None` where a site is neither already fresh nor exactly such a call, which keeps the
    /// under-approximation composing the way [`Self::site_is_fresh`]'s own arms do: one
    /// unreadable site refuses the whole body, costing the leak that was already there
    /// rather than licensing a free this cannot justify.
    ///
    /// It reports the TARGETS only. Whether each delivers something the caller may adopt is
    /// the caller's question, because answering it needs `returns_borrowed_view` on the
    /// target — a body that hands back its own argument must NOT be lifted, or the free
    /// releases the caller's record while the variable holding it is still live.
    #[must_use]
    pub fn monomorph_direct_call_return_targets(
        &self,
        body: &Body,
        null_ref: u32,
    ) -> Option<Vec<u32>> {
        let vars = &body.variables;
        let buf = self.value_return_buffer_var(body);
        let sites = Self::return_sites(body);
        if sites.is_empty() {
            return None;
        }
        let mut targets: Vec<u32> = Vec::new();
        for site in &sites {
            if Self::site_is_fresh(site.unspan(), vars, buf, null_ref, u32::MAX) {
                continue;
            }
            match site.unspan() {
                Value::Call(d_nr, _) => targets.push(*d_nr),
                _ => return None,
            }
        }
        if targets.is_empty() {
            None
        } else {
            Some(targets)
        }
    }

    /// Does ANY return site hand back what a fn-ref PARAMETER answered — loft#1176?
    ///
    /// That makes the ownership of this body's result the CALLER's closure's fact, which
    /// no signature of this body can carry: `fn once(x: P, f: fn(P) -> P) -> P { f(x) }`
    /// hands back a fresh store, the caller's own argument, or a record the closure
    /// CAPTURED, and its declared `-> P` says the same thing in all three cases.
    ///
    /// So this is the question that must be asked BEFORE the ordinary deps proxy, not
    /// after: `returns_borrowed_view` reads this body's empty return dep as "owned" and
    /// licenses a lift that then frees the capture — measured, on both backends, with the
    /// captured record answering another value on the next read and garbage after the
    /// scope ends. Where this answers `true`, [`Self::monomorph_fnref_return_slots`] plus
    /// the caller's `fnref_target` is the only thing that can settle it.
    #[must_use]
    pub fn has_fnref_return_site(&self, body: &Body) -> bool {
        let vars = &body.variables;
        Self::return_sites(body)
            .iter()
            .any(|site| Self::fnref_param_site(site, vars, &mut Vec::new()))
    }

    #[must_use]
    pub fn monomorph_return_is_fresh(&self, body: &Body, null_ref: u32, self_nr: u32) -> bool {
        self.return_sites_are_fresh(body, null_ref, self_nr, self.value_return_buffer_var(body))
    }

    /// [`Self::monomorph_return_is_fresh`] for this function reached THROUGH A FUNCTION VALUE
    /// (`@FR-O-Opaque`): the call through the value allocates the return buffer it hands the
    /// target, so a body answering that buffer (`-> P["__retbuf"]`, a capture copied into
    /// it) answers a store the call owns.  The promoted-buffer reading that refuses it — the
    /// caller copies out of its OWN buffer — is a direct call's; a call through a value has
    /// no buffer of the caller's to copy out of.
    #[must_use]
    pub fn value_call_return_is_fresh(&self, body: &Body, null_ref: u32, self_nr: u32) -> bool {
        let buf = self.value_return_buffer_var(body).or_else(|| {
            let a = self.hidden_return_buffer_attr()?;
            let v = body.variables.var(self.attributes[a].var_name());
            (v != u16::MAX && self.returned.depend() == [u16::try_from(a).ok()?]).then_some(v)
        });
        self.return_sites_are_fresh(body, null_ref, self_nr, buf)
    }

    fn return_sites_are_fresh(
        &self,
        body: &Body,
        null_ref: u32,
        self_nr: u32,
        buf: Option<u16>,
    ) -> bool {
        if self.returned_ref {
            return false;
        }
        let vars = &body.variables;
        let mut seen_return = false;
        let mut all_fresh = true;
        let sites = Self::return_sites(body);
        for inner in &sites {
            seen_return = true;
            let inner = inner.unspan();
            // A bare `Var` is the shape both the owned and the borrowed monomorph end
            // with after the scope pass, and it is the one the answer turns on.
            if !Self::site_is_fresh(inner, vars, buf, null_ref, self_nr) {
                all_fresh = false;
            }
        }
        // `LOFT_TRACE_RETFRESH` — the verdict per callee, because a wrong one is
        // invisible from either side: a `false` costs a leak the caller never sees, and
        // the shape that produced it is the callee's tail, which the caller does not
        // print. The tail comes along, since "no return sites" and "a tail this cannot
        // read" are different answers with the same verdict.
        let verdict = seen_return && all_fresh;
        if std::env::var_os("LOFT_TRACE_RETFRESH").is_some() {
            let tail = match &body.code {
                Value::Block(bl) => format!("tail={:?}", bl.operators.last()),
                other => format!("{other:?}"),
            };
            eprintln!(
                "[retfresh] {} sites={} fresh={all_fresh} -> {verdict}  {}",
                self.name(),
                sites.len(),
                tail.chars().take(200).collect::<String>()
            );
        }
        verdict
    }

    /// Is this a LOFT-DEFINED function — one written in loft, with a body the
    /// compiler lowered itself?  That is a global (`n_<name>`) or a method /
    /// generic monomorph (`t_<len><Type>_<name>`) that carries loft IR; a native
    /// stub (`#rust` body, a shared-library symbol, an `Op*` lowering helper)
    /// has no `code` and answers `false`.
    ///
    /// **Ask this before reading any of the carried return-ownership facts**
    /// ([`Self::return_adopts_fresh_store`], [`Self::returns_borrowed_view`]):
    /// only a loft-defined callee takes a caller-allocated buffer, so only for
    /// one of those does the adopt-vs-copy question mean anything.
    ///
    /// It lives here because it is the GATE on those facts and had drifted apart
    /// from them.  `scopes.rs` accepted `n_` and `t_` alike — and on that basis
    /// stripped the binding's deps, which is what makes the scope-exit
    /// `OpFreeRef` fire — while the two interpreter sites that decide whether to
    /// deep-COPY accepted only `n_`.  So a `t_` METHOD returning through the
    /// caller's `__ref_N` buffer was adopted (aliasing the buffer) and then
    /// freed as if it were owned: the buffer's store went back to the pool while
    /// the caller still named it, and the next iteration handed that slot to
    /// someone else.  Two owners, one record — a wrong value where the recycled
    /// slot merely overlapped, a SIGSEGV where a record header did (loft#810).
    /// Cluster A collapsed the ANSWERS into one fact each; this collapses the
    /// question that reaches them.
    #[must_use]
    pub fn is_loft_defined(&self, body: &Body) -> bool {
        self.loft_named() && body.code != Value::Null
    }

    /// Is this named as a loft function is — `n_`, `t_`, an instance or a free overload —
    /// whether or not its body has been read?
    #[must_use]
    pub fn loft_named(&self) -> bool {
        self.name.starts_with("n_")
            || self.name.starts_with("t_")
            || self.is_instance()
            || self.is_free_overload()
    }

    /// Is this a FREE member of an overload set — keyed `f_<LEN><τ₁#τ₂…>_<name>` (`Disp-Key`,
    /// @PLN162)?  A free function in every respect but its key.
    #[must_use]
    pub fn is_free_overload(&self) -> bool {
        Data::split_key(&self.name).is_some_and(|k| k.kind == KeyKind::FreeOverload)
    }

    /// Is this a METHOD — keyed `t_<LEN><receiver>_<name>` (`D-Key`)?  Asked of the key's shape:
    /// a declared method, never an instance (those are `i_`).
    #[must_use]
    pub fn is_method(&self) -> bool {
        Data::split_key(&self.name).is_some_and(|k| k.kind == KeyKind::Method)
    }

    /// Is this an INSTANCE of a generic — keyed `i_<LEN><types>_<template>` (`D-Key`)?  Asked
    /// of the key's shape, not of its prefix: the runtime's own `i_parse_*` helpers share the
    /// letter and are no instance.
    #[must_use]
    pub fn is_instance(&self) -> bool {
        Data::split_key(&self.name).is_some_and(|k| k.kind == KeyKind::Instance)
    }

    /// Cluster-A.3 (OWNERSHIP_MODEL row 102) — THE adopt-vs-copy answer for a
    /// heap binding from a struct/Reference-returning call: *may the caller
    /// ADOPT the callee's returned store directly (no deep copy), or must it
    /// COPY into a fresh store the binding owns?*
    ///
    /// ADOPT (returns `true`) iff the return is a genuinely FRESH store the
    /// callee minted with no tie to any passed buffer:
    /// - an **empty** return dep (`fn mk() -> Box { Box { … } }`), or
    /// - the **`["??"]` one-buffer marker** (`Deps::pointer_marker()`, a single
    ///   `u16::MAX`): an NRVO'd by-value return whose hidden `__ref`/`__vdb`
    ///   buffer the caller already frees, so adopting it is safe.
    ///
    /// COPY (returns `false`) iff the return dep names a REAL attribute index —
    /// whether a VISIBLE parameter (`fn idb(b) -> Box { b }`, dep `["b"]` — the
    /// return aliases the arg) OR a HIDDEN `ref_return`-promoted work-ref attr
    /// (`fn render(p) -> Canvas { cv = …; cv }`, dep `["cv"]` — the return IS
    /// the caller-passed `__ref_N` buffer, which the caller REUSES across loop
    /// iterations; adopting it without a copy aliases every iteration onto the
    /// recycled buffer).
    ///
    /// This is a STRICTLY BROADER copy condition than
    /// [`Self::returns_borrowed_view`]: that method answers the *source-free-bit*
    /// question (does the return borrow a VISIBLE param?) and treats both hidden
    /// cases (`["??"]` and `["cv"]`) alike as "not a borrow".  The adopt-vs-copy
    /// decision must split them — `["??"]` adopts, `["cv"]` copies — so it reads
    /// THIS predicate, not `returns_borrowed_view`.
    ///
    /// # Do not "unify" the two hidden spellings — it has been tried and measured
    ///
    /// The hidden-attr dep (`["cv"]`) and the `["??"]` marker look like one fact
    /// written two ways: `RetPromotion::Rename` (`parser/control.rs`) takes the
    /// `__retbuf` attribute, renames it to the author's local, and pushes that
    /// attr index as the return dep — so `{ r = Rec { … }; r }` reports `["r"]`
    /// where `{ Rec { … } }` reports `[]`, differing only in whether the result
    /// was named.  Accepting a lone hidden-attr dep here is a two-line change
    /// that removes a real copy from every function written in the
    /// build-into-a-local style — including the stdlib's `file()`, and therefore
    /// every `exists()` call.
    ///
    /// It is still wrong.  Adopting is safe for a FLAT call, but not when the
    /// adopted store becomes another function's return buffer: in
    /// `render(p) -> Canvas { cv = alloc_canvas(…); cv }` the inner adoption
    /// makes `cv` the outer buffer, which is the caller's recycled `__ref_N`, and
    /// successive loop iterations then read each other's values.
    /// `loft-suite/attic/scripts/143-plan51-cluster3-mixed-lit-call.loft` fails on iteration
    /// 2 with a stale element.  @PLN130 has the measurement (probes 21/22 cover
    /// only flat, single-level calls — which is why they said it was safe).
    #[must_use]
    pub fn return_adopts_fresh_store(&self) -> bool {
        if self.returned_ref {
            return false;
        }
        let deps = self.returned().depend();
        // Empty → owned/fresh → adopt.
        if deps.is_empty() {
            return true;
        }
        // The `["??"]` one-buffer marker (a lone `u16::MAX`, the
        // `Deps::pointer_marker()` shape) is an NRVO'd hidden-buffer return the
        // caller already frees — adopt.  Any OTHER non-empty dep names a real
        // attr (visible param OR hidden work-ref) the return is tied to — copy.
        deps.len() == 1 && deps[0] == u16::MAX
    }

    /// Interpreter operator code.
    #[must_use]
    pub fn op_code(&self) -> u16 {
        self.op_code
    }

    /// Index into the database's known-types schema.
    #[must_use]
    pub fn known_type(&self) -> u16 {
        self.known_type
    }

    /// The kind of definition (function / struct field / enum value / …).
    /// Returned by value (cheap — a unit-variant enum): a store read decodes an
    /// integer discriminant into a fresh `DefType`, never a borrow.
    #[must_use]
    pub fn def_type(&self) -> DefType {
        self.def_type.clone()
    }

    /// Inline Rust body (`#rust "…"`), or empty for a non-native definition.
    #[must_use]
    pub fn rust(&self) -> &str {
        &self.rust
    }

    /// Parent definition (`EnumValue` / `StructPart`), or `u32::MAX` if none.
    #[must_use]
    pub fn parent(&self) -> u32 {
        self.parent
    }

    /// Closure-record def_nr for a capturing lambda, or `u32::MAX`.
    #[must_use]
    pub fn closure_record(&self) -> u32 {
        self.closure_record
    }

    /// The names of captured bindings mutated inside this lambda body.
    #[must_use]
    pub fn mutated_captures(&self) -> &[String] {
        &self.mutated_captures
    }

    /// The local scalar bindings captured-and-mutated by an inner lambda.
    #[must_use]
    pub fn scalars_to_box(&self) -> &[String] {
        &self.scalars_to_box
    }

    /// Synthesis origin tag for compiler-generated defs; `None` for user code.
    #[must_use]
    pub fn synthetic(&self) -> Option<&'static str> {
        self.synthetic
    }

    /// Is this a session's synthetic EVAL function — a REPL line (`replmain_<n>`) or a
    /// debugger evaluation (`__eval_<n>`, `__evalinfer_<n>`)?  Such a function is called
    /// through the frame-reenter path, which reads an OWNED text result back and pushes no
    /// hidden buffer, so a text-return promotion that grows its signature leaves the caller
    /// passing nothing and the callee reading an undefined slot.  Every promotion that
    /// grows a `&text` parameter asks this, and only this.
    #[must_use]
    pub fn is_reentered_eval(&self) -> bool {
        let n = self.original_name();
        n.starts_with("replmain_") || n.starts_with("__eval_") || n.starts_with("__evalinfer_")
    }

    #[must_use]
    pub fn is_operator(&self) -> bool {
        matches!(self.def_type, DefType::Function)
            && self.name.len() > 2
            && self.name.starts_with("Op")
            && self.name[2..3]
                .chars()
                .next()
                .unwrap_or_default()
                .is_uppercase()
    }

    /// Tuple-element field group on this synthetic `__tuple<…>` struct,
    /// or `None` for non-tuple defs.  Reuses the `LinkedFieldGroup`
    /// infrastructure rather than parsing the `__tuple<` name prefix
    /// or scanning attributes named `_0`, `_1`, ….
    #[must_use]
    pub fn tuple_group(&self) -> Option<&LinkedFieldGroup> {
        self.field_groups
            .iter()
            .find(|g| matches!(g.kind, LinkedFieldKind::Tuple))
    }

    /// The name a reader knows definition key `key` by, as a trace, a frame and a symbol
    /// listing show it: a method's `Type.name` — an operator by its form (`@FR-Op-Name`), a
    /// receiver by the type it names, without the marks a key adds to tell two types apart
    /// (`T#7#g2` is `T`) and the types of the other parameters (`D#text`) — and any other key as [`Self::source_name_of_key`] decodes it.
    #[must_use]
    pub fn reader_name_of_key(key: &str) -> String {
        let Some(k) = Data::split_key(key).filter(|k| k.kind == KeyKind::Method) else {
            return Self::source_name_of_key(key).to_string();
        };
        let mut ty = String::with_capacity(k.spelling.len());
        let (mut marks, mut depth, mut before) = (false, 0u32, ' ');
        for (at, c) in k.spelling.char_indices() {
            match c {
                '<' => depth += 1,
                '>' if before != '-' => depth = depth.saturating_sub(1),
                _ => {}
            }
            before = c;
            if c == '#' {
                // The types of the other parameters follow the receiver's (`D#text`).
                let mark = k.spelling[at + 1..].trim_start_matches('g');
                if depth == 0 && !mark.starts_with(|m: char| m.is_ascii_digit()) {
                    break;
                }
                marks = true;
            } else if !(marks && c.is_ascii_alphanumeric()) {
                marks = false;
                ty.push(c);
            }
        }
        let rest = k.rest.split('@').next().unwrap_or(k.rest);
        format!("{ty}.{}", Data::form_of_key(rest))
    }

    /// The name the source wrote for the function keyed `key`: a method's or a free
    /// overload's `rest`, an instance's TEMPLATE's name, a plain `n_<name>`'s `<name>`.
    fn source_name_of_key(key: &str) -> &str {
        // A store instance (`n_grow@st1`, `t_4text_shout@st1`, @PLN167 C3) is the author's
        // function.  The spelling of an instance's types may hold an `@` too (`@FR-G-Key`), so the
        // name is cut behind the decoded part only.
        let unmarked = |name| str::split(name, '@').next().unwrap_or(name);
        if let Some(rest) = key.strip_prefix("n_") {
            return unmarked(rest);
        }
        match Data::split_key(key) {
            Some(parts) if parts.kind == KeyKind::Instance => Self::source_name_of_key(parts.rest),
            Some(parts) => unmarked(parts.rest),
            None => unmarked(key.get(2..).unwrap_or(key)),
        }
    }

    /// `@PLN239` P4 S4 — the parameters this MOVED variant (`<key>@mv<mask>`) owns, as an
    /// attribute mask; 0 for every other definition.  Read off the name, which every image of
    /// the program carries, so a writer run over a decoded image decides as the cold run did.
    #[must_use]
    pub fn moved_params(&self) -> u64 {
        self.name
            .rsplit_once("@mv")
            .and_then(|(_, m)| m.parse::<u64>().ok())
            .unwrap_or(0)
    }

    /// The `&` parameters whose closure this twin (`<key>@rl<mask>`) releases at each write that
    /// replaces it (`scopes::release_written`); 0 for every other definition.
    #[must_use]
    pub fn released_params(&self) -> u64 {
        self.name
            .rsplit_once("@rl")
            .and_then(|(_, m)| m.parse::<u64>().ok())
            .unwrap_or(0)
    }

    /// Does this function release what `&` parameter `i` holds where it writes another closure there?
    #[must_use]
    pub fn releases_param(&self, i: usize) -> bool {
        i < 64 && self.released_params() & (1u64 << i) != 0
    }

    /// Is this a STORE instance of a function (`<key>@st<mask>`, @PLN167 C3)?  Never a function
    /// value: it is reached only through the call or dispatch arm that names the function it
    /// copies, so a candidate walk over function values must pass it by.
    #[must_use]
    pub fn is_store_text_instance(&self) -> bool {
        self.name.starts_with("n_") && self.name.contains("@st")
    }

    /// Is this a version of a function for a member of a linked group (`<key>@of…`,
    /// `parser/group_versions.rs`)?
    #[must_use]
    pub fn is_group_version(&self) -> bool {
        self.def_type == DefType::Function
            && self.name.contains("@of")
            && !self.name.starts_with("n___lambda_")
    }

    /// Is this the form of a function that follows an element of a list it moves (`<key>@pl_…`,
    /// `parser/place_follow/list_forms.rs`)?  Its file declares it beside the function.
    #[must_use]
    pub fn is_list_form(&self) -> bool {
        self.def_type == DefType::Function && self.name.contains("@pl_")
    }

    /// Is this the form of a `-> &T` function that hands out the positions and keys its answer
    /// was found by (`<key>@pl`, `parser/place_links.rs`)?  Its file declares it beside the
    /// function.
    #[must_use]
    pub fn is_link_form(&self) -> bool {
        self.def_type == DefType::Function && self.name.ends_with("@pl")
    }

    /// The closures this function takes, as a mask, where it answers one ([`closures_taken`]).
    #[must_use]
    pub fn closures_taken(&self) -> u64 {
        let shown = (self.attributes().iter()).filter(|a| !a.hidden && a.name != "__closure");
        closures_taken(shown.map(|a| &a.typedef), self.returned())
    }

    /// Is this the owning version of a function, of closures it takes (`variants::by_value`)?
    /// Its file declares it beside the function: a call through a value, in any file, may hand
    /// those closures over.
    #[must_use]
    pub fn is_owning_version(&self) -> bool {
        let mask = self.moved_params();
        mask != 0 && self.name.matches('@').count() == 1 && mask & !self.closures_taken() == 0
    }

    /// Is this the body a function value of another function calls (`Parser::value_body`)?  The
    /// file that takes the value makes it, whichever programs use that file: each finds it there.
    #[must_use]
    pub fn is_value_body(&self) -> bool {
        self.name.starts_with("__vb_") && !self.name.contains('@')
    }

    /// Is this the place a `-> &T` function answers, written with those positions and keys as
    /// parameters (`<key>@At`, `parser/place_links.rs`)?  Its body is that one place, which a
    /// caller writes where it stands: no code is made of it.
    #[must_use]
    pub fn is_link_place(&self) -> bool {
        self.def_type == DefType::Function && self.name.ends_with("@At")
    }

    /// Is this a copy of another function's body, whose calls are those of the function it was
    /// made from?  A group version is read from the text again, and no copy.
    #[must_use]
    pub fn is_copied_body(&self) -> bool {
        self.name
            .rsplit_once('@')
            .is_some_and(|(_, kind)| !kind.starts_with("of"))
    }

    /// Is this made for the calls that need it — a generic's instance, a lambda
    /// of one, a group version, or a store instance of a function?  No one file owns it: in a
    /// per-file build each unit that calls it holds its own copy (@PLN249 B10c).
    #[must_use]
    pub fn is_made_for_calls(&self) -> bool {
        self.is_instance()
            || self.is_store_text_instance()
            || self.is_group_version()
            || self.synthetic == Some("lambda_instance")
    }

    /// The name a trace, a profile or a runtime report shows for this definition: a free
    /// function's key decoded (`n_grow` and its store instance `n_grow@st1` are both `grow`), a
    /// method's as `Type.name` ([`Self::reader_name_of_key`]: `t_5Money_#plus` is
    /// `Money.plus`), an instance's as its template's name, any other key as it is.
    #[must_use]
    pub fn trace_name(&self) -> String {
        if ["n_", "t_", "i_"]
            .iter()
            .any(|kind| self.name.starts_with(kind))
        {
            Self::reader_name_of_key(&self.name)
        } else {
            self.name.clone()
        }
    }

    #[must_use]
    pub fn original_name(&self) -> String {
        self.source_name().to_string()
    }

    /// [`Self::original_name`], read in place.
    #[must_use]
    pub fn source_name(&self) -> &str {
        // A GENERIC is keyed as a function is (`n_<name>`, `t_<LEN><type>_<name>`), and the
        // name its author wrote is decoded the same way.  Answered raw, `n_type_name` never
        // equalled `type_name`: a program's generic of a special form's name was not counted
        // as a declaration, so `type_name(c)` answered the special form's `Cat` in silence
        // where the program's `type_name<T: Named>` should have taken it.
        if matches!(self.def_type, DefType::Function | DefType::Generic) {
            Self::source_name_of_key(&self.name)
        } else {
            &self.name
        }
    }

    #[must_use]
    pub fn header(&self, data: &Data, d_nr: u32) -> String {
        let mut res = "fn ".to_string();
        res += &self.name;
        res += "(";
        for (a_nr, a) in self.attributes.iter().enumerate() {
            if a_nr > 0 {
                res += ", ";
            }
            res += &a.name;
            res += ":";
            res += &a.typedef.argument(data, d_nr);
        }
        res += ")";
        if self.returned != Type::Void {
            res += " -> ";
            res += &self.returned.argument(data, d_nr);
        }
        res
    }
}

impl Display for Definition {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.name, self.def_type)
    }
}
