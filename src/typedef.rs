// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I59 — Type resolver

//! Type resolution and field layout.
//!
//! After the parser's first pass declares all types, this module resolves
//! forward references, computes field sizes and offsets, and initialises
//! database store schemas.  Called between parser pass 1 and pass 2.
//!
//! Key entry points:
//! - [`actual_types`] — resolve forward type references, detect cycles, and settle
//!   each field's TYPE.  It does not assign byte positions: those come later, when
//!   `Stores::finish` runs `finish_type` over the resolved types (@FR-L-Total).
//! - [`fill_all`] — allocate database stores for each struct/enum and
//!   write the type schema into `Stores`.
//! - [`complete_definition`] — finalise a single definition's field layout.

use crate::data::{Data, DefType, Deps, I32, IntegerSpec, Type, Value};
use crate::database::{NumberRange, Parts, Stores, TYPEVAR_ROW_PREFIX};
use crate::diagnostics::Level;
use crate::keys::{Content, Str};
use crate::lexer::Lexer;

/// `@FR-E-Uncomp-NN` — the default of a number whose declared range `tp` excludes zero, where
/// the store cannot tell it from the slot's encoding `content`: the bound nearest zero.  `None`
/// where the store answers it: a range that holds zero, and one whose lowest value is both the
/// default and the encoding's start (`limit(5, 300)`).
fn range_default(tp: &Type, database: &Stores, content: u16) -> Option<Content> {
    // A nullable number's default is null, which its slot says itself.
    if matches!(tp, Type::Optional(_)) {
        return None;
    }
    let Type::Integer(spec) = tp.base() else {
        return None;
    };
    let default = spec.default_value();
    let starts_there = match database.types.get(content as usize)?.parts {
        Parts::Byte(start, _) | Parts::Short(start, _) | Parts::ShortRaw(start, _) => {
            i64::from(start) == default
        }
        _ => false,
    };
    (default != 0 && !starts_there).then_some(Content::Long(default))
}

/// The numbers of the integer type `tp`, or of the elements of the vector `tp`, where the storage
/// `content` codes more than it has (`crate::database::Field::range`).
pub(crate) fn declared_range(tp: &Type, database: &Stores, content: u16) -> Option<NumberRange> {
    match tp.base() {
        Type::Vector(elem, _) => match database.types.get(content as usize)?.parts {
            Parts::Vector(c) => declared_range(elem, database, c),
            _ => None,
        },
        Type::Integer(spec) => {
            let (low, high) =
                spec.range_in_width(u8::try_from(database.size(content)).unwrap_or(8))?;
            Some(NumberRange {
                low,
                high,
                absent: if matches!(tp, Type::Optional(_)) {
                    i64::MIN
                } else {
                    0.clamp(low, high)
                },
            })
        }
        _ => None,
    }
}

/// Which elements of the collection `tp` are declared nullable (`crate::database::Field::elem_null`).
pub(crate) fn nullable_elements(tp: &Type) -> u8 {
    let mut levels = 0;
    let mut at = tp.base();
    for level in 0..u8::BITS {
        let Type::Vector(elem, _) = at else { break };
        levels |= u8::from(matches!(**elem, Type::Optional(_))) << level;
        at = elem.base();
    }
    levels
}

/// Fold a field's declared default (`height: float = 1.5`) to the constant
/// the store schema can carry, or `None` when it is not one.
///
/// A default is an arbitrary expression, and the store layer that answers "what is this
/// field when nobody said" sits below the parser with no evaluator. Rather than give it
/// one, only a default that is already a LITERAL is carried, which is the majority
/// spelling and needs nothing to run.
///
/// The rest keep exactly their previous reach: a default needing a temporary (`= mk()`,
/// `= [1, 2]`, a nested struct literal) is lowered parser-side into a function the
/// CONSTRUCTION site calls, so it still applies to `D {}` and still does not apply to a
/// `text as D` cast. That is the contract — a constant default is part of the type, a
/// computed one is part of construction — and it is stated in LOFT.md rather than left
/// as a hole.
///
/// `Value::Null` is "no default declared". An explicit `= null` is the same answer the
/// absent-value path already writes, so folding it would change nothing.
///
/// `#[inline(never)]` is load-bearing, not a hint. A text default interns its spelling
/// with the same intentional `Box::leak` as `ir_read` / `ir_schema` / `snapshot`, so it
/// needs the same LSan suppression — and a suppression matches by FRAME NAME. Inlined,
/// the allocating frame reads as `typedef::fill_database`, and suppressing that would
/// blind the leak gate to every allocation in the whole type-registration path. Keeping
/// this a real frame lets `.github/lsan_suppressions.txt` name exactly the one deliberate
/// leak and nothing else.
#[inline(never)]
pub(crate) fn fold_declared_default(data: &Data, value: &Value) -> Option<Content> {
    let (constant, negated) = data.constant_default(value)?;
    let folded = match constant.unspan() {
        Value::Int(i) => Content::Long(i64::from(*i)),
        Value::Long(i) => Content::Long(*i),
        // An enum field's `= <variant>` is a constant too: its 1-based discriminant, which the
        // store writes back by the variant's NAME (`Stores::write_declared_default`).  It
        // folded to nothing, so an omitted `tint: Colour = Blue` read null (loft#2079).
        Value::Enum(n, _) => Content::Long(i64::from(*n)),
        // A boolean field is a byte holding 0/1; `Content` has no boolean spelling and
        // the walker reads this back through the field's own content type.
        Value::Boolean(b) => Content::Long(i64::from(*b)),
        // A function that captures nothing is its number, as its slot holds it.
        Value::FnRef(f, u16::MAX, _) => Content::Long(i64::from(*f)),
        Value::Float(f) => Content::Float(*f),
        Value::Single(f) => Content::Single(*f),
        // `Str` is the schema's interned spelling; a declared default outlives the parse
        // exactly like a type name does. `Content::Str` is a raw `{ptr, len}` with no
        // owning variant, so the spelling is interned by an intentional, BOUNDED
        // `Box::leak` — one allocation per field that declares a text default, never one
        // per read — exactly as the IR/schema/snapshot readers do for the same type.
        Value::Text(s) => Content::Str(Str::new(Box::leak(s.clone().into_boxed_str()))),
        _ => return None,
    };
    match folded {
        c if !negated => Some(c),
        Content::Long(n) => n.checked_neg().map(Content::Long),
        Content::Float(f) => Some(Content::Float(-f)),
        Content::Single(f) => Some(Content::Single(-f)),
        Content::Str(_) => None,
    }
}

/// Give the fields whose declared default is known to be constant only now their row's default
/// ([`fold_declared_default`]): a default that names a variant of an enum or a function declared
/// further down has its value in the second pass, after the types were laid out.  What an enum defaults to
/// is read again, since it may rest on such a field.
pub(crate) fn fold_late_defaults(data: &Data, database: &mut Stores) {
    for d in 0..data.definitions() {
        let kt = data.def(d).known_type;
        if kt == u16::MAX || !matches!(data.def_type(d), DefType::Struct | DefType::EnumValue) {
            continue;
        }
        for a in data.def(d).attributes() {
            // (A function named without a call is its number, as an integer is.)
            let late = matches!(a.value.unspan(), Value::Call(..) | Value::FnRef(..))
                || matches!(a.typedef.base(), Type::Function(..));
            if late && let Some(c) = fold_declared_default(data, &a.value) {
                database.set_field_default(kt, &a.name, c);
            }
        }
    }
    record_default_variants(data, database);
}

/// The files whose parse stopped short of their end, taken BEFORE the unresolved stubs are
/// reported.  A stub named in one is the echo of the syntax error that stopped it: the
/// declaration may sit below the point the parse gave up, and "Undefined type" — with a cure
/// aimed at the imports — sends the reader the wrong way.  The error above is the one to read;
/// a type still undefined once it is fixed is reported then.  An error that did NOT stop the
/// parse (a type cycle, a mismatch) hides nothing below it, so it silences no report.  Both
/// the direct and the deferred report ask it.
pub(crate) fn files_stopped_early(lexer: &Lexer) -> std::collections::HashSet<String> {
    lexer.stopped_files().clone()
}

/// Set the correct type and initial size in definitions.
/// This will not factor in the space for attributes for records
/// as we still need to analyze the actual use of records.
pub fn complete_definition(_lexer: &mut Lexer, data: &mut Data, d_nr: u32) {
    match data.def(d_nr).name.as_str() {
        "vector" => {
            data.set_returned(d_nr, Type::Vector(Box::new(Type::Unknown(0)), Deps::none()));
            data.definitions[d_nr as usize].known_type = 7;
        }
        "integer" => {
            data.set_returned(d_nr, I32.clone());
            data.definitions[d_nr as usize].known_type = 0;
        }
        "float" => {
            data.set_returned(d_nr, Type::Float);
            data.definitions[d_nr as usize].known_type = 3;
        }
        "single" => {
            data.set_returned(d_nr, Type::Single);
            data.definitions[d_nr as usize].known_type = 2;
        }
        "text" => {
            data.set_returned(d_nr, Type::Text(Deps::none()));
            data.definitions[d_nr as usize].known_type = 5;
        }
        "boolean" => {
            data.set_returned(d_nr, Type::Boolean);
            data.definitions[d_nr as usize].known_type = 4;
        }
        "enumerate" => {
            data.set_returned(d_nr, Type::Enum(0, false, Deps::none()));
        }
        "function" => {
            data.set_returned(d_nr, Type::Routine(d_nr));
        }
        "character" => {
            data.set_returned(d_nr, Type::Character);
            data.definitions[d_nr as usize].known_type = 6;
        }
        "radix" | "hash" | "reference" | "index" | "sorted" | "spatial" | "trie" => {
            data.set_returned(d_nr, Type::Reference(d_nr, Deps::none()));
        }
        // A generator handle (loft#1585): the element type a `vector<iterator<T>>` stores.
        "iterator" => {
            data.set_returned(
                d_nr,
                Type::Iterator(
                    Box::new(Type::Unknown(0)),
                    Box::new(Type::Null),
                    crate::data::CursorKeeps::NONE,
                ),
            );
        }
        "keys_definition" => {
            data.set_returned(d_nr, Type::Keys);
            data.definitions[d_nr as usize].known_type = 8;
        }
        _ => {}
    }
}

fn copy_unknown_fields(data: &mut Data, d: u32) {
    // An instance of a generic struct takes its fields from its template, closed per instance
    // (`Data::refresh_instances`, @PLN165 D7): a forward stub resolved here would name the
    // bare TEMPLATE (`b: B` for `b: B<integer>`), which then reached layout.
    if data.def(d).instance_of != u32::MAX {
        return;
    }
    for nr in 0..data.attributes(d) {
        // `Unknown(was)` names the forward-referenced type's STUB def — except for
        // `Unknown(0)`, which is the codebase-wide "no type known" sentinel and names
        // nothing (`Type::Unknown(0)` is what every unresolved expression carries).
        // Resolving THAT against definition #0 hands the field whatever the first
        // definition in the program happens to return — `text`, in practice — so a
        // field with no type silently acquires a plausible wrong one instead of staying
        // visibly unresolved (#686).  The `Vector` arm below already guarded it; this is
        // the same guard on the bare case.
        //
        // A `?` on the field is transparent here: `S?` and `S` name the same
        // forward reference, so peel the marker, resolve, and put it back.  Without
        // that, a `Roofs?` field kept `Optional(Unknown(stub))` after every other
        // spelling had resolved, and the first read of it reported the internal type
        // name (`optional(unknown(700))`) at the CALLER (loft#797).
        let (attr_type, optional) = match data.attr_type(d, nr) {
            Type::Optional(inner) => (*inner, true),
            other => (other, false),
        };
        // A stub adopted by a GENERIC struct is not its type: the field names an instance whose
        // arguments pass 1 set aside (`skip_forward_type_args`), retyped on pass 2 (@PLN165 D7).
        let is_template = |w: u32| data.def_type(w) == DefType::TypeTemplate;
        if let Type::Unknown(was) = attr_type
            && was != 0
            && !is_template(was)
        {
            let resolved = data.named_type(was);
            set_attr_type_keeping_optional(data, d, nr, resolved, optional);
        } else if let Type::Vector(content, dep) = &attr_type
            && let Type::Unknown(was) = **content
            && was != 0
            && !is_template(was)
        {
            let dep = dep.clone();
            // Forward-ref element resolves DENSE — the dense-default invariant
            // ("`vector<τ>` is dense for every τ unless an explicit `τ?`").  A
            // `vector<S?>` carries its `?` from parse as a synth `__nullable<S>`
            // enum element (`e2_nullable_elem` registers it eagerly even when S is
            // a forward ref), so only the dense `vector<S>` ever reaches here as a
            // bare `Unknown`.  Wrapping it here (the pre-dense behaviour) is what
            // made a forward-referenced element's FIELD nullable while its
            // construction stayed dense → element-stride mismatch → corrupted
            // enum-discriminant reads / over-free on both backends (@PLN25 #465).
            let resolved = data.def(was).returned.clone();
            set_attr_type_keeping_optional(
                data,
                d,
                nr,
                Type::Vector(Box::new(resolved), dep),
                optional,
            );
        }
    }
}

/// Write a freshly resolved type onto attribute `nr`, restoring the `?` the caller peeled.
///
/// `set_attr_type` guards against overwriting a type that is already settled, and it reads
/// "settled" as `is_unknown() == false` — which an `Optional(…)` wrapper always is, whatever
/// it wraps.  Re-wrapping before the call would therefore trip the guard on exactly the
/// resolution it exists to allow, so the optional case writes the field directly, the same
/// escape [`Data::rewrite_unknown_refs`] takes for `Vector<Unknown>` and friends.
///
/// The re-wrap goes through [`Type::optional`], the idempotent former, rather than a bare
/// `Type::Optional(Box::new(…))`: the `?` comes off a forward reference whose resolved
/// target can itself be nullable (`type Maybe = integer?` declared after
/// `struct S { f: Maybe? }`), and `@FR-N-Idem` forbids `integer??`.
fn set_attr_type_keeping_optional(
    data: &mut Data,
    d: u32,
    nr: usize,
    resolved: Type,
    optional: bool,
) {
    if optional {
        data.definitions[d as usize].attributes[nr].typedef = Type::optional(resolved);
    } else {
        data.set_attr_type(d, nr, resolved);
    }
}

/// Resolve forward type references accumulated during parsing.  When
/// `defer_unknown` is `Some`, every `DefType::Unknown` stub is recorded
/// as `(source, def_nr, position)` in the passed-in vec instead of being
/// emitted as a diagnostic — the caller is then responsible for either
/// patching the stub (via `Data::rewrite_unknown_refs`) or surfacing the
/// final "Undefined type" error later.
///
/// The package-mode driver uses this: cyclic intra-package `use`
/// declarations legitimately produce Unknown stubs for cross-file types
/// that will be resolved by `resolve_deferred_unknowns` after both sides
/// of the cycle have registered their definitions.
pub fn actual_types_deferred(
    data: &mut Data,
    database: &mut Stores,
    lexer: &mut Lexer,
    start_def: u32,
    mut defer_unknown: Option<&mut Vec<(u16, u32, crate::data::Position)>>,
) {
    // Determine the actual type of structs regarding their use
    for d in start_def..data.definitions() {
        if matches!(data.def_type(d), DefType::Struct) {
            data.definitions[d as usize].returned = Type::Reference(d, Deps::none());
        }
    }
    let echoed = files_stopped_early(lexer);
    for d in start_def..data.definitions() {
        match data.def_type(d) {
            DefType::Unknown => {
                if let Some(buf) = defer_unknown.as_deref_mut() {
                    let def = data.def(d);
                    buf.push((def.source, d, def.position));
                    continue;
                }
                if echoed.contains(data.def(d).position.file.as_str()) {
                    continue;
                }
                let name = &data.def(d).name;
                // `suggest_type_name` consults the cross-language alias table (including `string`).
                let msg = if let Some(msg) =
                    data.import_cure("Undefined type", name, data.def(d).source)
                {
                    msg
                } else if let Some(msg) = crate::parser::registry_type_hint(
                    "Undefined type",
                    name,
                    &data.resolved_libraries(),
                ) {
                    msg
                } else if let Some(s) = data.suggest_type_name(name) {
                    format!("Undefined type {name} — did you mean '{s}'?")
                } else {
                    format!("Undefined type {name}")
                };
                lexer.pos_diagnostic(Level::Error, &data.def(d).position, &msg);
            }
            DefType::Function => {
                copy_unknown_fields(data, d);
                // A return naming a generic struct declared below is not the bare template:
                // `between_passes` makes it the instance its arguments name (@PLN165 D7).
                // A `?` on the return is transparent, as on a field above: `S?` names the
                // same forward reference as `S`, so it is peeled, resolved and put back —
                // left as `Optional(Unknown(stub))`, every `-> S?` of a type declared below
                // refused its own body (`expected unknown?, got S?`).
                let (ret, optional) = match data.def(d).returned.clone() {
                    Type::Optional(inner) => (*inner, true),
                    other => (other, false),
                };
                if let Type::Unknown(was) = ret
                    && (!optional || was != 0)
                    && data.def_type(was) != DefType::TypeTemplate
                {
                    let resolved = data.named_type(was);
                    if optional {
                        // Only the stub inside the `?` is replaced: `set_returned`'s
                        // "still unknown" check reads the wrapper as already set.
                        data.definitions[d as usize].returned = Type::optional(resolved);
                    } else {
                        data.set_returned(d, resolved);
                    }
                }
            }
            DefType::Struct => {
                copy_unknown_fields(data, d);
            }
            DefType::Enum => {
                // @PLN25 — a synthetic `__nullable<S>` enum's `Some` variant carries
                // S's fields, so its DB layout depends on S already being resolved.
                // Registering it HERE (before the struct layout loop) `enumerate`s
                // it at an index whose size is computed before S, so in a multi-type
                // program the enum's inline size is wrong (disc-only, 8 B) and
                // `vector<__nullable<S>>` construction/reads use the wrong stride.
                // Leave these to `synth_nullable_struct_fields` in `fill_all`, which
                // runs AFTER the struct-resolution order is established.
                if !(data.def(d).synthetic.is_some() && data.def(d).name.starts_with("__nullable<"))
                {
                    register_enum_db(data, database, d);
                }
            }
            DefType::EnumValue if data.attributes(d) > 0 => {
                copy_unknown_fields(data, d);
            }
            _ => {}
        }
    }
}

/// #682 — carry the post-`scopes::check` capture-ownership verdict into the
/// already-registered schema, so `free_named`'s cascade frees exactly the
/// captures the closure record adopted.
///
/// The interpreter's schema is laid out during parse, but which captures a record
/// owns is only settled by scope analysis (`scopes::mark_borrowed_captures`) —
/// hence this second, layout-preserving pass rather than a decision inside
/// `fill_database`.  `--native` needs no equivalent: its schema is emitted from
/// these same attribute types AFTER scope analysis has run.
///
/// Idempotent, and safe to run before scope analysis has marked anything (it then
/// finds no borrowed attribute and changes nothing).
pub fn sync_capture_ownership(data: &Data, database: &mut Stores) {
    for d in 0..data.definitions() {
        if !data.def(d).label().starts_with("__closure_") {
            continue;
        }
        let known = data.def(d).known_type();
        if known == u16::MAX {
            continue;
        }
        for a in 0..data.attributes(d) {
            if matches!(data.attr_type(d, a), Type::Reference(_, ref deps) if deps.is_borrowed_share())
            {
                database.borrow_dbref_field(known, &data.attr_name(d, a));
            }
        }
    }
}

/// Whether `d`'s layout has to wait, because a field's type is not known yet.
///
/// Laying a struct out anyway is what makes the failure a CORRUPTION rather than a
/// refusal: the field loop in [`fill_database`] silently skips an attribute it cannot
/// size, but the type is still registered and `finish` still sizes it — so the field
/// keeps `position == u16::MAX` forever, and `finish_type` will not revisit an
/// already-sized type.  The declaration and the layout then disagree for the rest of
/// the run: #686's closure body read and wrote its capture at offset 65535, and #797's
/// package field did the same to its record's neighbours.
///
/// Deferring costs nothing.  The registration loop in [`fill_all`] is keyed on
/// `known_type == u16::MAX`, so the next `fill_all` — the next file's, or the one after
/// `resolve_deferred_unknowns` — picks the struct up as soon as the type arrives.  A
/// field that never resolves leaves the struct unregistered, which is harmless: the
/// parser has already reported the undefined type, and `field_position` names the field
/// if anything still reaches for it.
///
/// Two kinds of "not known yet" reach here, and both must block:
///
///  * `Unknown(0)` names nothing.  It is what a field typed from an EXPRESSION carries,
///    and the only producer is the closure record — a capture's type is the type of
///    `w.chunks[1]`, not of a written-down name.  `resolve_forward_captures` repairs it.
///  * `Unknown(stub)` names a forward-referenced type whose declaration has not parsed
///    yet.  Within one file `copy_unknown_fields` resolves it before the layout loop, but
///    it only sweeps the file being finished — a struct in a module the package loaded
///    EARLIER keeps its stub, because the type it names is declared by a module still
///    suspended further up the `use` chain (loft#797).  The sweep at the top of
///    `fill_all` re-resolves those; whatever is still `Unknown` here is genuinely unknown.
///
/// The answer is transitive.  An inline struct field stores its content's bytes, so a
/// host whose field type is itself waiting cannot be laid out either — laying it out
/// would register the field with content id `u16::MAX`.
/// Lay out a concrete struct whose layout waited for pass 2 — a field naming a generic struct
/// declared below is only an instance once pass 2 re-reads it (@PLN165 D7) — as soon as its
/// declaration is complete there, before code that writes its fields is parsed.  Nothing for
/// a struct already laid out, one still blocked, or one containing itself (`fill_all` reports
/// that).
pub(crate) fn lay_out_late(data: &mut Data, database: &mut Stores, d: u32) {
    if data.def(d).known_type != u16::MAX
        || data.def_type(d) != DefType::Struct
        || layout_blocked(data, d, &mut Vec::new())
        || data.has_value_cycle(d, &mut std::collections::HashSet::new())
    {
        return;
    }
    fill_database(data, database, d);
    database.lay_out_record(data.def(d).known_type);
}

fn layout_blocked(data: &Data, d: u32, seen: &mut Vec<u32>) -> bool {
    if d == u32::MAX {
        return true;
    }
    if matches!(data.def_type(d), DefType::Unknown) {
        return true;
    }
    if data.def(d).known_type != u16::MAX {
        return false; // already laid out — its fields were known then
    }
    if !matches!(data.def_type(d), DefType::Struct | DefType::EnumValue) {
        return false;
    }
    if seen.contains(&d) {
        // A value cycle is rejected by `fill_all`'s own check; stopping here just
        // keeps this walk finite.
        return false;
    }
    seen.push(d);
    let blocked = (0..data.attributes(d)).any(|a| {
        !data.def(d).attributes[a].constant && type_blocked(data, &data.attr_type(d, a), seen)
    });
    seen.pop();
    blocked
}

/// The [`layout_blocked`] question asked of a TYPE rather than a definition: does laying
/// this out need a size nobody can supply yet?
///
/// The set of forms mirrors what [`fill_database`] actually asks of a field's content, so
/// that the two agree on which fields have a dependency at all.  A keyed collection needs
/// its content's type ID; a `Reference` with EMPTY deps stores the content's bytes inline
/// and so needs its size — but one with deps is a fixed-width `DbRef`, sized whatever the
/// content turns out to be, which is why that case does not wait (the same split the
/// native generator's field-hoist makes).
fn type_blocked(data: &Data, tp: &Type, seen: &mut Vec<u32>) -> bool {
    match tp.base() {
        Type::Unknown(_) => true,
        Type::Vector(c, _) | Type::RefVar(c) => type_blocked(data, c, seen),
        Type::Tuple(elms) => elms.iter().any(|e| type_blocked(data, e, seen)),
        Type::Hash(c, _, _)
        | Type::Index(c, _, _)
        | Type::Sorted(c, _, _)
        | Type::Radix(c, _, _)
        | Type::Trie(c, _, _) => layout_blocked(data, *c, seen),
        Type::Reference(c, deps) if deps.is_empty() => layout_blocked(data, *c, seen),
        _ => false,
    }
}

/// Is `tp` a keyed collection of records — the database types a function's local makes
/// ([`register_keyed`])?
#[must_use]
pub fn is_keyed(tp: &Type) -> bool {
    matches!(
        tp.base(),
        Type::Hash(..) | Type::Index(..) | Type::Sorted(..) | Type::Radix(..) | Type::Trie(..)
    )
}

/// The database type of the keyed collection `tp` a function's local holds, registered once its
/// record is laid out.
fn register_keyed(data: &Data, database: &mut Stores, tp: &Type) {
    let content = |c: u32| Some(data.def(c).known_type).filter(|&t| t != u16::MAX);
    match tp.base() {
        Type::Hash(c, key, _) => {
            if let Some(c_tp) = content(*c) {
                database.hash(c_tp, key);
            }
        }
        Type::Index(c, key, _) => {
            if let Some(c_tp) = content(*c) {
                database.index(c_tp, key);
            }
        }
        Type::Sorted(c, key, _) => {
            if let Some(c_tp) = content(*c) {
                database.sorted(c_tp, key);
            }
        }
        Type::Radix(c, key, _) => {
            if let Some(c_tp) = content(*c) {
                database.spatial(c_tp, key);
            }
        }
        Type::Trie(c, key, _) => {
            if let Some(c_tp) = content(*c) {
                database.trie(c_tp, key);
            }
        }
        _ => {}
    }
}

/// Resolve every pending layout, report the type cycles, and lay the records out.
///
/// Answers **true when a type CYCLE was reported**, which the caller needs before it lets
/// anything else look at these types: a type that contains itself has no finite size, so
/// `Stores::finish` recurses into the cycle and its `u16` offset accumulator wraps.  That
/// panic reaches the user as an internal compiler error and takes the buffered diagnostics
/// with it — including the one naming the cure — so a cyclic program reported nothing at all.
#[expect(clippy::too_many_lines, reason = "inherited")]
pub fn fill_all(data: &mut Data, database: &mut Stores, lexer: &mut Lexer, start_def: u32) -> bool {
    // Re-resolve the forward references of everything still waiting for a layout.
    //
    // `actual_types_deferred` sweeps only the file it is finishing, so a struct that
    // named a not-yet-declared type keeps `Unknown(stub)` on the attribute after its own
    // file is done.  The stub def is upgraded IN PLACE the moment its real declaration
    // parses (`parse_struct` reuses the stub's def_nr), which makes the attribute
    // resolvable from here on — but nothing was asking again.  That is loft#797: the
    // declaration ended up correct and the layout kept the hole.
    //
    // Ask again for every def whose layout is still pending, so each `fill_all` picks up
    // whatever the files parsed since have declared.  Resolving against a def that is
    // still a stub is a no-op (a stub's `returned` is its own `Unknown`), so this
    // converges without needing to know which pass finally supplies the type.
    for d_nr in 0..data.definitions() {
        if data.def(d_nr).known_type == u16::MAX
            && matches!(data.def_type(d_nr), DefType::Struct | DefType::EnumValue)
        {
            copy_unknown_fields(data, d_nr);
        }
    }
    // Detect type cycles before computing sizes.
    //
    // An ENUM is asked as well as a struct, because a struct-enum variant's payload is stored
    // INLINE in the host's bytes exactly as an embedded field is — so `enum E { Branch { n: E } }`
    // has no finite size either, and with no struct anywhere in it nothing else would ask.
    let mut found_cycle = false;
    for d_nr in start_def..data.definitions() {
        // An open instance (@PLN165 D5) is never laid out, so it has no size to be infinite.
        if matches!(data.def_type(d_nr), DefType::Struct | DefType::Enum)
            && !data.is_open_instance(d_nr)
            && !data.is_template_part(d_nr)
        {
            let mut visiting = std::collections::HashSet::new();
            if data.has_value_cycle(d_nr, &mut visiting) {
                // Whether or not this def is one to REPORT, its layout is now unreachable —
                // so the flag is set before the reporting question is asked.  Getting that
                // order wrong lets `Stores::finish` run on a cyclic type after all.
                found_cycle = true;
                // A GENERATED def — `__tuple<integer,Node>`, `__nullable<S>` — lies on the
                // cycle exactly when the field that built it does, so reporting it says the
                // same thing twice and the second time names a type nobody wrote.  The walk
                // still travels THROUGH these defs; only the diagnostic stops at the author's
                // own types.
                if !data.def_is_authored(d_nr) {
                    continue;
                }
                let noun = if matches!(data.def_type(d_nr), DefType::Enum) {
                    "Enum"
                } else {
                    "Struct"
                };
                // An instance of a generic struct is named as the reader writes it
                // (`Node<integer>`, not its key), which is what its twin's report names.
                let shown = Type::Reference(d_nr, Deps::none()).source_name(data);
                lexer.pos_diagnostic(
                    Level::Error,
                    &data.def(d_nr).position,
                    &format!(
                        "{noun} '{shown}' contains itself (directly or indirectly) — use reference<{shown}> to break the cycle",
                    ),
                );
            }
        }
    }
    // `@FR-T-Recursive` — a STRUCT whose recursion runs through a non-null out-of-line field
    // has no finite value: every one contains another.  An enum's other variants end its
    // recursion, so only a struct host is asked.
    for d_nr in start_def..data.definitions() {
        if data.def_type(d_nr) != DefType::Struct
            || data.is_open_instance(d_nr)
            || data.is_template_part(d_nr)
            || !data.def_is_authored(d_nr)
        {
            continue;
        }
        for a_nr in 0..data.attributes(d_nr) {
            let tp = data.attr_type(d_nr, a_nr);
            // A NULLABLE field ends the recursion: only a present one can make it endless.
            if !data.field_is_out_of_line(d_nr, a_nr) || matches!(tp, Type::Optional(_)) {
                continue;
            }
            let Type::Reference(target, _) = *tp.base() else {
                continue;
            };
            if !data.reaches_through_present_fields(target, d_nr) {
                continue;
            }
            found_cycle = true;
            let host = Type::Reference(d_nr, Deps::none()).source_name(data);
            let field_tp = data.attr_type(d_nr, a_nr).source_name(data);
            lexer.pos_diagnostic(
                Level::Error,
                &data.def(d_nr).position,
                &format!(
                    "`{host}.{}: {field_tp}` makes every {host} contain another {host} — make it `{field_tp}?`",
                    data.attr_name(d_nr, a_nr),
                ),
            );
        }
    }
    if found_cycle {
        // Every step below lays records out, and a cyclic type has no layout to reach.  The
        // report is already made and it names the cure; going on can only replace it with a
        // panic from inside the record builder.
        return true;
    }
    // @PLN25 E2 — register the synthetic `__nullable<T>` enums + (gated) rewrite
    // embedded struct fields, BEFORE the unit-variant discriminant pass + the
    // layout loop below, so each synthetic enum is registered and laid out like
    // any hand-written enum.  Called unconditionally: the registration sweep
    // inside is a no-op when no `__nullable<>` enum exists (gate off), and the
    // field-rewrite arm is gated internally.
    data.note_stored_ref_targets();
    synth_nullable_struct_fields(data, database, lexer);
    // Start from 0 (not start_def) so struct-enum variants defined in earlier
    // default library files are processed when later files trigger fill_all.
    // The has_type guard prevents double-processing.
    // Before laying out records, ensure every unit variant of a mixed
    // struct-enum carries a discriminant "enum" field.  `parse_enum_values`
    // only adds this field inside the `has_token("{")` branch (struct variants),
    // so sibling unit variants have 0 attributes and would otherwise produce a
    // size-0 structure that panics `Incomplete record` in `Store::claim(size=0)`.
    // Check the parent's `returned` (set to `Type::Enum(_, true, _)` when any
    // variant has braces) rather than the unit-variant child's (`Type::Enum(_, false, _)`).
    let enumerate_d_nr = data.def_nr("enumerate");
    if enumerate_d_nr != u32::MAX {
        for d_nr in 0..data.definitions() {
            if matches!(data.def_type(d_nr), DefType::EnumValue) && data.attributes(d_nr) == 0 {
                let parent = data.def(d_nr).parent;
                if parent != u32::MAX && matches!(data.def(parent).returned, Type::Enum(_, true, _))
                {
                    let discriminant = {
                        let mut v: u8 = 0;
                        for (a_nr, a) in data.def(parent).attributes.iter().enumerate() {
                            if a.name == data.def(d_nr).name {
                                v = a_nr as u8 + 1;
                                break;
                            }
                        }
                        v
                    };
                    data.add_attribute(
                        lexer,
                        d_nr,
                        "enum",
                        Type::Enum(enumerate_d_nr, false, Deps::none()),
                    );
                    let attr_nr = data.def(d_nr).attr_names["enum"];
                    data.set_attr_value(d_nr, attr_nr, Value::Enum(discriminant, u16::MAX));
                }
            }
        }
    }
    // Register `main_vector<T>` wrapper structs for every
    // `vector<T>` field found on a struct or enum-value.  Parser paths
    // that assign or construct a `vector<T>` already call
    // `data.vector_def(...)`, but **struct-enum variant fields** (e.g.
    // `Node { kids: vector<Tree> }` inside `enum Tree`) go through
    // `parse_enum_values` / `fill_all` without ever hitting a vector
    // assignment site.  Without the wrapper, `gen_set_first_vector_null`'s
    // `data.name_type("main_vector<Tree>")` lookup returns `u16::MAX`
    // and the interpreter emits `OpDatabase(var, db_tp=u16::MAX)` that
    // panics in `Store::claim` as "Incomplete record".  Register the
    // wrappers here, BEFORE the main `fill_database` loop, so the loop
    // then picks them up and assigns a real `known_type`.
    let mut pending: Vec<Type> = Vec::new();
    for d_nr in 0..data.definitions() {
        if !(matches!(data.def_type(d_nr), DefType::Struct)
            || matches!(data.def_type(d_nr), DefType::EnumValue))
        {
            continue;
        }
        for a_nr in 0..data.attributes(d_nr) {
            // A `vector<T>?` field is the same vector behind a null sentinel, and needs the
            // same wrapper.
            if let Type::Vector(content, _) = data.attr_type(d_nr, a_nr).base() {
                let content_tp = (**content).clone();
                let wrapper_name = data.vector_wrapper_name(&content_tp);
                if data.def_nr(&wrapper_name) == u32::MAX {
                    pending.push(content_tp);
                }
            }
        }
    }
    for tp in pending {
        data.vector_def(lexer, &tp);
    }
    for d_nr in 0..data.definitions() {
        // @PLN22 Phase 2 — register every not-yet-registered struct / struct-enum
        // variant.  The guard is PER-DEF (`known_type == u16::MAX`), not
        // per-bare-name: a second def with a name the stdlib/another source
        // already registered (a shadowing `struct File`, or P379's two-library
        // same-name structs) must still be filled — fill_database registers it
        // under a source-qualified name.  A bare-name guard skipped it, leaving
        // `known_type = u16::MAX` and a runtime out-of-bounds on `self.types`.
        if ((matches!(data.def_type(d_nr), DefType::EnumValue) && data.attributes(d_nr) > 0)
            || matches!(data.def_type(d_nr), DefType::Struct))
            && data.def(d_nr).known_type == u16::MAX
            && !data.is_template_part(d_nr)
            && !layout_blocked(data, d_nr, &mut Vec::new())
        {
            fill_database(data, database, d_nr);
            // @PLN25 E2 — right after building a struct `S`, build its synthetic
            // `__nullable<S>` enum's `Null` + `Some` variant STRUCTURES (if that
            // enum exists), so they take type-ids that follow `S` (and its field
            // types) but PRECEDE any later struct that holds a `hash<__nullable<S>>`
            // field.  Native codegen creates a keyed-collection struct field INLINE
            // and relies on its tid being reachable when the struct emits; building
            // the variants lazily (during that struct's hash field) gives `Some` a
            // tid AFTER the struct, so native interns hash<->Some swapped and a
            // baked `OpGetRecord(hash_tid)` resolves to `Some` → `find called on
            // non-collection type` at runtime.  Building them here (after `S`, not
            // up-front) keeps `S`'s field types created first (no native forward-
            // ref) yet still ahead of consumers.  Gate-inert: `__nullable<>` enums
            // exist only gate-on.
            if matches!(data.def_type(d_nr), DefType::Struct) {
                let syn_name = format!("__nullable<{}>", data.def(d_nr).name());
                let syn = data.def_nr_seen_by(d_nr, &syn_name);
                if syn != u32::MAX && data.def(syn).known_type != u16::MAX {
                    for variant in ["Null", "Some"] {
                        let v = data.variant_of(syn, variant);
                        if v != u32::MAX && data.def(v).known_type == u16::MAX {
                            fill_database(data, database, v);
                        }
                    }
                }
            }
        }
    }
    // P191 — pre-register database types for local-var keyed
    // collections (index/hash/spatial) so their bookkeeping fields
    // get appended to the content struct BEFORE database.finish()
    // runs finish_type to assign positions.
    //
    // Only Index appends bookkeeping fields (#left/#right/#color)
    // to the content struct; Hash/Radix just create an entry in
    // self.types without struct mutation.  But registering all three
    // here keeps the codepath uniform with what gen_set_first_keyed_null
    // would do later — and is idempotent (database.{index,hash,spatial}
    // dedup on name).
    //
    // Sorted is NOT in this loop — sorted doesn't append bookkeeping
    // fields, and P190's on-demand registration in get_type already
    // handles it.  Adding Sorted here would be a no-op anyway.
    //
    // **Critical timing**: this runs at the end of fill_all, which
    // runs at the end of EACH parse_file call.  At end of first-pass
    // parse_file, function variables are populated by parse_code (line
    // 804 of definitions.rs, called in both passes).  So the registration
    // happens BEFORE second-pass body parsing, which means
    // database.position() lookups during second-pass IR construction
    // see the post-bookkeeping struct layout.  Without this timing,
    // bookkeeping fields appended later (by gen_set_first_keyed_null
    // at codegen) stay at position 0 because finish_type only runs
    // for types with size == u16::MAX.
    for d_nr in start_def..data.definitions() {
        if !matches!(data.def_type(d_nr), DefType::Function) {
            continue;
        }
        let var_count = data.body(d_nr).variables.count();
        for v in 0..var_count {
            // @FR-L-Null: layout(τ) = layout(τ?).  A nullable keyed local holds the same
            // handle its dense twin does, so it has to reach this pre-registration the same
            // way — a registration that adds fields to the content struct must land before
            // `finish()` sizes it, or the added fields keep `position: 0` on top of each
            // other and the first real field, and the nullable form lays out differently from
            // its dense twin — a layout the `?` changed, which is exactly what @FR-L-Null
            // forbids.  Invisible whenever the same index type also
            // has a DENSE local somewhere in the program: that one registers it in time and
            // the nullable one inherits a correct layout.
            let tp = data.body(d_nr).variables.tp(v).base().clone();
            if !matches!(tp, Type::Sorted(..)) {
                register_keyed(data, database, &tp);
            }
        }
    }
    // A placed file's functions hold keyed collections no body parsed here registered: the
    // file's unit names their types (`headers::Header::keyed`).
    for tp in data.placed_keyed.clone() {
        register_keyed(data, database, &tp);
    }
    record_reference_targets(data, database);
    record_default_variants(data, database);
    report_unknown_key_fields(data, lexer);
    false
}

/// `@FR-D-Enum` — give every enum's type the tag of the variant it defaults to
/// ([`crate::database::Type::default_tag`]), which the run time writes wherever a value that may
/// not be null is given none.  Done once every type of the parse has its row, because a variant
/// may hold a type declared after it.
fn record_default_variants(data: &Data, database: &mut Stores) {
    for d in 0..data.definitions() {
        let kt = data.def(d).known_type;
        if kt != u16::MAX
            && data.def_type(d) == DefType::Enum
            && !data.def(d).name.starts_with("__")
        {
            database.types[kt as usize].default_tag =
                data.stored_default_variant(d).map_or(0, |v| v as u8 + 1);
        }
    }
}

/// `@FR-E-Eq`, @C91 — give every stored `reference<T>` field its target's known type
/// ([`crate::database::Field::target`]).  Done once every type of the parse has its row,
/// because a field may name a record type declared after it; the 12-byte row the field is
/// stored as is shared by every reference, so this is how content `==` can follow one.
fn record_reference_targets(data: &Data, database: &mut Stores) {
    for d in 0..data.definitions() {
        let kt = data.def(d).known_type;
        if kt == u16::MAX || !matches!(data.def_type(d), DefType::Struct | DefType::EnumValue) {
            continue;
        }
        // Read in place: this runs over every definition on every `fill_all`, and a cloned
        // type or name per attribute is what the front end's allocation pin measures.
        for at in data.def(d).attributes() {
            if let Type::Reference(t, deps) = at.typedef.base()
                && !deps.is_empty()
                && data.def(*t).known_type != u16::MAX
            {
                database.set_field_target(kt, &at.name, data.def(*t).known_type);
            }
        }
    }
}

/// loft#874 — report the key fields a keyed collection named that its ELEMENT type
/// does not have.
///
/// `set_mutable` records them because `fill_database` has no lexer; this is the
/// reporting half. The caret lands on the FIELD that declared the collection, which
/// is where the user wrote the name — the panic it replaces pointed at whatever line
/// the layout happened to be reached from, and that line is correct as written.
///
/// The message names the element type, because the most common way in (`hash<K, V>`,
/// the spelling nearly every other language uses) leaves a name that looks like a
/// perfectly good type and is being read as a FIELD — saying only "unknown field"
/// would confirm the user's wrong model instead of correcting it.
fn report_unknown_key_fields(data: &mut Data, lexer: &mut Lexer) {
    for (decl_d, decl_a, elem_d, name) in data.take_unknown_key_fields() {
        let field = data.attr_name(decl_d, decl_a);
        let elem = data.def(elem_d).name().to_string();
        // Only a struct-shaped element HAS fields.  A base type reached here because
        // the element slot itself is wrong — `hash<integer, At>` puts the key where
        // the element goes — and listing what `integer` answers to would offer its
        // METHODS as candidate keys, which is a worse answer than none.
        let structured = matches!(
            data.def_type(elem_d),
            DefType::Struct | DefType::EnumValue | DefType::Enum
        );
        let candidates = if structured {
            data.attr_names_of(elem_d)
        } else {
            Vec::new()
        };
        // The hint carries its own terminator: a did-you-mean ends in a question
        // mark, and appending a full stop to that reads as a typo in the compiler.
        let hint = match crate::diagnostics::suggest_similar_capped(&name, &candidates) {
            Some(s) => format!(" — did you mean `{s}`?"),
            None if !structured => format!(" — `{elem}` is not a struct, so it has no fields."),
            None if candidates.is_empty() => ".".to_string(),
            None => format!(" — the fields of `{elem}` are: {}.", candidates.join(", ")),
        };
        let msg = format!(
            "Field `{field}`: `{name}` is not a field of `{elem}`, so it cannot be a key{hint} \
             A keyed collection names its keys as FIELDS OF ITS ELEMENT — write \
             `hash<Element[key_field]>`, not `hash<key, Element>`"
        );
        let position = data.def(decl_d).position;
        lexer.pos_diagnostic(Level::Error, &position, &msg);
    }
}

/// @PLN25 E2a.2 — rewrite each nullable struct-typed field to the synthetic
/// `__nullable<T>` enum (`Null | Some<fields>`), so an absent value is
/// representable inline (discriminant `0`) instead of crashing the
/// `OpCopyRecord`-of-a-null-source path.  Runs at the very start of `fill_all`
/// (before the unit-variant discriminant pass + the layout loop) so the
/// synthetic enum is registered (`register_enum_db`) and laid out like any
/// hand-written enum.
///
/// Two arms:
/// - **Embedded-field rewrite** (`item: Row?` → `__nullable<Row>`).  Selects on the `?` the
///   author wrote — a field with no `?` cannot be absent and stays dense, so it needs no
///   discriminant and pays for none.
/// - **Registration sweep** — lays out every `__nullable<S>` enum the VECTOR-element path
///   (`e2_nullable_elem`, gated on `LOFT_E2_SYNTH`) created at parse time.  A no-op when
///   none exist (gate off).
fn synth_nullable_struct_fields(data: &mut Data, database: &mut Stores, lexer: &mut Lexer) {
    // An embedded struct-typed field written `item: Row?` becomes the
    // synthetic `__nullable<Row>` enum so "absent" is discriminant `0`.  A field
    // typed `item: Row` stays dense: it cannot be absent and carries no discriminant.
    //
    // The `?` reaches here as `Optional(Reference(Row))`; bare `Reference(Row)` fields
    // are non-nullable and stay dense.
    //
    // A field vector `items: vector<Row?>` is rewritten at the vector-type chokepoint
    // (`sub_type`'s `vector` arm), so its content is already the enum here and falls
    // through.  Keyed collections, primitives, and fn-refs are out of scope: only a
    // heap-typed field stores its payload inline with no room for absence.
    {
        for host in 0..data.definitions() {
            // ⚠ Skips only the enum dispatcher (`Definition::synthetic` is set only at
            // `ir_schema.rs` as `Some("enum_dispatcher")`).  Generated types built via
            // `add_def` (`__tuple<…>`, `__fn_ref`, `__nullable<T>`) leave `synthetic` as
            // `None`, which is what inline positions want (`formal/layout.md`, `@FR-L-Null-Tag`:
            // a `Node?` tuple member takes the tagged form like any embedded field).
            if data.def(host).synthetic.is_some() {
                continue;
            }
            // An open instance (@PLN165 D5) is never laid out, so its fields need no wrapper —
            // one over it would embed a fieldless row, which has no layout either.  Nor is a
            // generic enum's own variant (D8).
            if data.is_open_instance(host) || data.is_template_part(host) {
                continue;
            }
            if !(matches!(data.def_type(host), DefType::Struct)
                || (matches!(data.def_type(host), DefType::EnumValue) && data.attributes(host) > 0))
            {
                continue;
            }
            for a_nr in 0..data.attributes(host) {
                // Skip the per-variant `constant` markers.
                if data.def(host).attributes[a_nr].constant {
                    continue;
                }
                // `@FR-L-OutOfLine`, `@C182` — an out-of-line field spells absence as record 0,
                // in its own four bytes: the link word is the slot, with no tag.
                if data.field_is_out_of_line(host, a_nr) {
                    continue;
                }
                let Type::Optional(inner) = data.attr_type(host, a_nr) else {
                    continue;
                };
                let Type::Reference(struct_d, ref deps) = *inner else {
                    continue;
                };
                // `Type::Reference` is one IR spelling for two source notions, and only
                // one of them wants a tag.  An EMBEDDED struct field (`item: Row`) stores
                // its payload inline and has no bit pattern to spare, so `Row?` takes the
                // tagged `__nullable<Row>` — `@FR-L-Null-Tag`.  A `reference<Row>` field
                // is a 12-byte pointer that already reserves `nullref`, so `@FR-L-Null`
                // governs it instead: `layout(τ?) = layout(τ)` and absence is the
                // sentinel in those same bytes.  The FIELD's own share-marker dep
                // (`u16::MAX`, #328) is what tells the two apart — the same bit
                // `Data::has_value_cycle` reads to skip these edges, so the walks and
                // this rewrite cannot disagree about which edge is which.  This site is
                // `@FR-L-Null-Which`'s one home: it is the only place the choice between
                // the two representations is made for a field.
                //
                // Tagging a reference field is what erased the pointer: `reference<Leaf>?`
                // and `Leaf?` laid out byte-identically, so `?` silently turned a shared
                // pointer into an inline copy, and on a type whose reference graph returns
                // to itself the inline form has no finite size at all — the reader got
                // `field 'next' has no position (u16::MAX)` for a linked list's terminator.
                if deps.contains(&u16::MAX) {
                    continue;
                }
                // The same eligibility question the vector-element path asks, read from
                // the one home.  This site had its own spelling and was missing the
                // type-variable case, which is how a tuple built from a template's `T?`
                // got a `__nullable<T>` over an attribute-less placeholder.
                if !data.synth_nullable_target(struct_d) {
                    continue;
                }
                // `@FR-L-OutOfLine` — whether this field is out of line rather than tagged is
                // a question about the whole inline graph, and a graph that still names a
                // forward stub cannot answer it yet (`P<T> { q: Q<T>? }` before `Q` is
                // declared).  Such a host's layout waits too (`layout_blocked`); the rewrite
                // waits with it, for a later `fill_all`.
                if data.inline_graph_unresolved(struct_d) {
                    continue;
                }
                let syn = data.nullable_enum_for(lexer, struct_d);
                if data.def(syn).known_type == u16::MAX {
                    register_enum_db(data, database, syn);
                }
                data.definitions[host as usize].attributes[a_nr].typedef =
                    Type::Enum(syn, true, Deps::none());
            }
        }
    }
    // E2a.5b — register any synthetic `__nullable<>` enum the LOCAL/param
    // parse-time rewrite (expressions.rs `e2_nullable_vec_local`) created but the
    // field loop above did not reach (no struct field references it).  Doing the
    // `register_enum_db` HERE — in `fill_all`, before the layout loop — instead of
    // mid-body-parse is what keeps the discriminant db-type laid out correctly;
    // registering it during parsing corrupts every read of the shared enum.
    // loft#803 — and any HAND-WRITTEN enum the range-scoped registration missed.
    //
    // `actual_types_deferred` registers enums over `start_def..`, which reads as
    // "everything this file just added". An ADOPTED stub breaks that: a module
    // that names `Colour` before the importer declares it leaves a stub, the
    // importer's own `enum Colour` upgrades that stub IN PLACE, and the stub's
    // def number is BELOW the resuming importer's `start_def`. So the one def
    // that IS the enum sits outside every range that would have registered it,
    // `known_type` stays `u16::MAX`, and `enum_val` answers `unknown` for every
    // variant — a wrong value, not an error.
    //
    // Scanning from 0 is the fix rather than widening the range, because the
    // condition is a fact about the DEF (it has no db type yet), not about where
    // its number happens to fall. Registration is idempotent, so a def the
    // in-order pass already handled is re-stamped and not re-minted.
    for d in 0..data.definitions() {
        if matches!(data.def_type(d), DefType::Enum) && data.def(d).known_type == u16::MAX {
            register_enum_db(data, database, d);
        }
    }
}

/// Register an enum's database type and its variant entries, and stamp each
/// parent variant attribute's discriminant value with the database enum id.
/// Shared by `actual_types_deferred` (hand-written enums) and `fill_all`'s
/// @PLN25 nullable-struct-field synthesis (synthetic `__nullable<T>` enums),
/// so both register identically.
fn register_enum_db(data: &mut Data, database: &mut Stores, d: u32) {
    // ALREADY MINTED — re-stamp only. `parse_enum` rebuilds this def's attributes
    // on every pass, so pass 2's variants carry no discriminant unless the stamp
    // runs again; but `enumerate` PUSHES a type, so running the whole of this
    // twice mints a second `Colour` and renumbers every type id after it — which
    // is what made the generated `init()` reference a `t189` it had not declared
    // (loft#803, attempt 3). The two halves have different idempotence, so they
    // are separated here rather than guarded together at the call site.
    //
    // The name computation below is skipped as well, deliberately: its
    // `__nullable<` disambiguation keys on "the bare name is already a db type",
    // which is true of THIS def's own second visit and would rename it.
    if data.def(d).known_type != u16::MAX {
        stamp_enum_variants(data, database, d, data.def(d).known_type);
        return;
    }
    let mut name = data.def(d).name.clone();
    // @PLN22 (p379 `two_libs_same_struct_name`): two libraries may each define a struct
    // of the same name `S`.  `nullable_enum_for` already gives each `S` its own synth
    // `__nullable<S>` DEF (keyed on the struct's source), but both DEFS share the bare db
    // name `__nullable<S>`, so their `Null`/`Some` variant structures collide in the flat
    // db type table ("Double structure type __nullable<S>::Null") and field access binds
    // to the wrong payload struct.  When the bare name is already a db type (the second
    // definer), disambiguate by the PAYLOAD struct's QUALIFIED def name — keeping the
    // `__nullable<` prefix so `nullable_some_variant` still resolves it (a `lib::`-prefixed
    // `qualified_type_name` would not).  The struct's db name is not laid out yet at this
    // point (register runs before the struct layout loop), so use the def name, not the db
    // name.  The first definer keeps the bare name, so non-colliding programs are unchanged.
    if data.def(d).synthetic.is_some()
        && name.starts_with("__nullable<")
        && database.has_type(&name)
    {
        let some_v = data.variant_of(d, "Some");
        let payload_attr = data.attr(some_v, "payload");
        if payload_attr != usize::MAX
            && let Type::Reference(sd, _) = data.attr_type(some_v, payload_attr)
        {
            name = format!("__nullable<{}>", data.qualified_type_name(sd));
        }
    }
    // Two sources may each define an enum of one name (two libraries' `Sh`).  The store's
    // layout dump and hash name a type by its db name (`Stores::layout_dump`), so the second
    // definer takes its source-qualified name, as a second structure does
    // (`database.structure` above): two types under one name are one identity there, and a
    // dump naming `Sh` twice does not read back.  `LOFT_NO_ENUM_QUALIFY=1` keeps the bare name.
    if !name.starts_with("__nullable<")
        && database.has_type(&name)
        && !crate::env_once!(std::env::var_os("LOFT_NO_ENUM_QUALIFY").is_some())
    {
        let qualified = data.qualified_type_name(d);
        if !database.has_type(&qualified) {
            name = qualified;
        }
    }
    // MINT, always — idempotence is keyed on the DEF above, never on the name.
    //
    // A db name is NOT unique across defs. The stdlib declares `enum Format`
    // (`02_files.loft`) and a program may declare its own, which is the same
    // collision the `__nullable<` disambiguation right above exists for. Reusing a
    // same-named db type here made the user's `Format` adopt the STDLIB one, so
    // its second variant read back `LittleEndian` — a silent wrong value, and
    // precisely the failure this whole fix is about. `enumerate` shadows the name,
    // and that shadowing is what keeps two same-named enums apart.
    //
    // Adoption needs nothing from here: it upgrades a stub IN PLACE, so there is
    // one def and one `known_type`, and the early return above is the only guard a
    // second visit needs.
    let e_nr = database.enumerate(&name);
    stamp_enum_variants(data, database, d, e_nr);
    data.definitions[d as usize].known_type = e_nr;
}

/// Give each of this enum's variants its discriminant, in both places that hold
/// one: the database's variant list and the def's own attribute values.
///
/// Runs on EVERY registration, including a repeat — `parse_enum` rebuilds the
/// def's attributes each pass, so a stamp that ran only when the type was first
/// minted leaves pass 2 (the pass that generates code) with variants that carry
/// no discriminant, and every one of them renders as `unknown`.
///
/// The database half is add-if-absent because `Stores::value` appends blindly:
/// a second pass over an already-populated enum would give it `Red, Green, Red,
/// Green` and shift what each discriminant names.
///
/// Only a VARIANT is stamped (`Data::is_variant`).  A method whose receiver is the enum hangs
/// its dispatcher on the same attribute list, and stamped as a variant it became one of the
/// enum's values: `"label" as E` parsed to a value named `label`, and adding a method
/// changed the layout identity, so `store_load` refused every stored `E` (loft#2100).  A
/// variant's discriminant is its position in the database list, plus one.
fn stamp_enum_variants(data: &mut Data, database: &mut Stores, d: u32, e_nr: u16) {
    for a in 0..data.attributes(d) {
        if !data.is_variant(d, a) {
            continue;
        }
        let v_name = data.attr_name(d, a);
        let at = match &database.types[e_nr as usize].parts {
            crate::database::Parts::Enum(values) => values.iter().position(|(_, n)| *n == v_name),
            _ => None,
        };
        let at = match at {
            Some(i) => i as u16,
            None => database.value(e_nr, &v_name, u16::MAX),
        };
        data.set_attr_value(d, a, Value::Enum(at as u8 + 1, e_nr));
    }
}

/// @PLN25 — register + lay out a synth `__nullable<S>` enum ON DEMAND, for a FORWARD-referenced `S`
/// whose synth enum is first created during pass-2 body parse — AFTER `fill_all`'s in-order
/// registration ran.  Without it the enum keeps `known_type == u16::MAX`, the `Some` payload byte
/// position + the element size both read 0/MAX, and `v[0].field` reads garbage (371).  `S` is fully
/// laid out by pass 2, so this sizes the enum + `Some` immediately.  No-op once registered.
///
/// CRITICAL: do NOT `fill_database` the ENUM def itself — that runs `structure()` and re-registers it
/// (under a qualified name), OVERWRITING `known_type` away from the enum, so the variant link below
/// targets a struct and the `Some` size never reaches `Parts::Enum`.  Only the VARIANT structs go
/// through `fill_database` (its `EnumValue` arm calls `enum_value` to link each into the enum).
// @PLN25 dense flip — superseded for the paths that exist today by
// `nullable_vector_elem` + `copy_unknown_fields` (e2_nullable_elem), which handle the
// forward-referenced synth layout. Kept (allow dead) for the Phase-0 EXPAND residual:
// when `?` parsing extends to return/param type positions, a forward-ref `vector<S?>`
// synth created there may need this on-demand layout again.
#[allow(dead_code)]
pub(crate) fn register_and_lay_out_synth(data: &mut Data, database: &mut Stores, synth_d: u32) {
    if synth_d == u32::MAX || data.def(synth_d).known_type() != u16::MAX {
        return;
    }
    register_enum_db(data, database, synth_d);
    let variants: Vec<u32> = data.children_of(synth_d).collect();
    for v in &variants {
        fill_database(data, database, *v);
    }
    let enum_kt = data.def(synth_d).known_type();
    let some_d = data.variant_of(synth_d, "Some");
    let some_kt = if some_d == u32::MAX {
        u16::MAX
    } else {
        data.def(some_d).known_type()
    };
    database.lay_out_synth(enum_kt, some_kt);
}

/// Register and lay out an ENUM first minted on pass 2 — an instance of a generic enum
/// declared below its first use (loft#2547) — the enum twin of [`lay_out_late`]: the in-order
/// registration (`actual_types_deferred`) and layout (`fill_all`) ran before it existed, and
/// code that reads its variants' fields is parsed right after.  The enum row first, then each
/// variant with fields (whose `fill_database` links it into that row), then their sizes.
/// Nothing for an enum already registered.
pub(crate) fn lay_out_late_enum(data: &mut Data, database: &mut Stores, d: u32) {
    if data.def(d).known_type != u16::MAX || data.def_type(d) != DefType::Enum {
        return;
    }
    register_enum_db(data, database, d);
    let variants: Vec<u32> = data.children_of(d).collect();
    for &v in &variants {
        if data.def_type(v) == DefType::EnumValue
            && data.attributes(v) > 0
            && data.def(v).known_type == u16::MAX
            && !layout_blocked(data, v, &mut Vec::new())
        {
            fill_database(data, database, v);
        }
    }
    for &v in &variants {
        database.lay_out_record(data.def(v).known_type);
    }
    database.lay_out_record(data.def(d).known_type);
}

/// A free DB structure name for an enum VARIANT whose bare and source-qualified
/// names are both taken — `<parent enum's DB name>::<variant>`.
///
/// The parent enum is itself a registered structure, so its DB name is already
/// unique and the variant name below it cannot collide. `None` when the def is not
/// a variant, when the parent has no registered type yet, or (defensively) when
/// even that name is taken — the caller then keeps the source-qualified name and
/// the registration aborts with its own diagnostic rather than a silent alias.
fn variant_parent_qualified_name(data: &Data, database: &Stores, d_nr: u32) -> Option<String> {
    if data.def_type(d_nr) != DefType::EnumValue {
        return None;
    }
    let parent = data.def(d_nr).parent;
    let parent_name = database.type_name(data.def(parent).known_type);
    if parent_name.is_empty() {
        return None;
    }
    let name = format!("{parent_name}::{}", data.def(d_nr).name);
    (!database.has_type(&name)).then_some(name)
}

#[expect(clippy::too_many_lines, reason = "inherited")]
pub(crate) fn fill_database(data: &mut Data, database: &mut Stores, d_nr: u32) {
    // A generator handle is stored as the 12-byte `DbRef` it is (loft#1585): the stdlib's
    // `type iterator` has that row, whichever layout asks for it first.
    if data.def(d_nr).known_type == u16::MAX
        && data.def_type(d_nr) == DefType::Type
        && data.def(d_nr).name == "iterator"
    {
        data.definitions[d_nr as usize].known_type = database.dbref();
        return;
    }
    // @PLN165 D5 — an OPEN instance (`Box<T>` inside a template) gets a ROW and no layout:
    // its fields are typed by a variable, and laying them out is loft#1536's class (a
    // zero-width `__typevar_T` field).  The row is what the type variable's placeholder has —
    // an internal, fieldless entry a template's record ops can name — and each monomorph
    // retargets it to its concrete instance's (`retarget_parametric_type_rows`), which
    // refuses a monomorph still naming one.  Its fields are never read through it: every
    // field access of an open instance is deferred to the instance (`Parser::TV_FIELD`).
    if data.is_open_instance(d_nr) {
        if data.def(d_nr).known_type == u16::MAX {
            // A variant is named by its instance: every instance's `Full` is `Full`.
            let d = data.def(d_nr);
            let reg_name = if d.def_type == DefType::EnumValue {
                format!(
                    "{TYPEVAR_ROW_PREFIX}{}::{}",
                    data.def(d.parent).name,
                    d.name
                )
            } else {
                format!("{TYPEVAR_ROW_PREFIX}{}", d.name)
            };
            let s_type = database.structure(&reg_name, 0);
            data.definitions[d_nr as usize].known_type = s_type;
        }
        return;
    }
    if data.def(d_nr).name == "Unknown(0)" {
        return;
    }
    // The generic type-var marker (`<T>`) is a single shared def referenced by every
    // `vector<T>` param across the stdlib generics; fill it ONCE.  A second fill for
    // another such param must be a no-op or `database.structure` would panic on the
    // mangled name below.
    if data.is_type_var_placeholder(d_nr) && data.def(d_nr).known_type != u16::MAX {
        return;
    }
    // The record a captured function value's closure half is typed with is made by each source
    // that captures one (`Parser::fn_record_def`), so a program of several files holds several
    // definitions of it.  It is one internal, fieldless record: they share its row.
    if data.def(d_nr).made && data.def(d_nr).name == crate::parser::vectors::FN_RECORD {
        let row = database.name(&format!("{TYPEVAR_ROW_PREFIX}{}", data.def(d_nr).name));
        if row != u16::MAX {
            data.definitions[d_nr as usize].known_type = row;
            return;
        }
    }
    let mut enum_value = 0;
    if let Type::Enum(nr, true, _) = data.def(d_nr).returned {
        for (a_nr, a) in data.def(nr).attributes.iter().enumerate() {
            if a.name == data.def(d_nr).name {
                enum_value = a_nr as i32 + 1;
                break;
            }
        }
    }
    // Struct-type registration uses a flat table keyed by name.  When two
    // libraries each define a struct with the same bare name, register the
    // second under a library-qualified name (`moros_map::Chunk`) rather than
    // panicking `Double structure type`; the first definer keeps the bare name.
    // The parser resolves each usage to its per-library `d_nr` (`known_type`).
    // Synthetic `__nullable<S>` enums all name their variants `Null` and `Some`,
    // with a distinct `Some` payload per `S`.  Key each variant structure on its
    // parent enum's disambiguated DB name (`__nullable<S>::Some` for the first
    // definer, `__nullable<lib::S>::Some` for a second library's `S`) rather than
    // the parent's bare def name, keeping variant structure keys collision-free
    // while `database.enum_value` still resolves on bare variant name + parent enum.
    let synth_variant_name = if data.def_type(d_nr) == DefType::EnumValue {
        let parent = data.def(d_nr).parent;
        (data.def(parent).synthetic.is_some() && data.def(parent).name.starts_with("__nullable<"))
            .then(|| {
                format!(
                    "{}::{}",
                    database.type_name(data.def(parent).known_type),
                    data.def(d_nr).name
                )
            })
    } else {
        None
    };
    let reg_name = if data.is_type_var_placeholder(d_nr) {
        // The generic type-var marker (`<T>`) is an INTERNAL compile-time construct.
        // Register its runtime type under a name a user type can never share, so
        // nothing it derives (`vector<T>`) collides in the name-keyed type table with
        // a user type of the same name (`enum T`) — which made the user's `vector<T>`
        // reuse the marker's size-0 entry and divide by zero.  The DEF name stays `T`
        // for stdlib `<T>` resolution; only the runtime type name is mangled.
        format!("{TYPEVAR_ROW_PREFIX}{}", data.def(d_nr).name)
    } else if let Some(name) = synth_variant_name {
        name
    } else if database.has_type(&data.def(d_nr).name) {
        // The source qualifier separates two LIBRARIES that define the same name.  It
        // cannot separate two definitions in ONE source, so a third same-named
        // structure aborted the compiler — `enum A { Nil, … } enum B { Nil, … }
        // enum C { Nil, … }` in one file is enough, and the abort read as an internal
        // error on legal code.  A variant's parent enum is itself a registered type,
        // so qualifying with the parent's DB name is unique by construction; it is the
        // same escape the synthetic `__nullable<S>` variants take above.  Reached only
        // once the source-qualified name is ALSO taken, so every program that compiles
        // today keeps the name it has.
        let qualified = data.qualified_type_name(d_nr);
        if database.has_type(&qualified) {
            variant_parent_qualified_name(data, database, d_nr).unwrap_or(qualified)
        } else {
            qualified
        }
    } else {
        data.def(d_nr).name.clone()
    };
    // `LOFT_TRACE_SCHEMA` — see `database::types::schema_trace`.  Logging the DEF
    // behind each registration is what makes a duplicate attributable: the abort
    // names only the colliding type, while the fault is one def being filled
    // twice (a rolled-back parse re-creating it), which shows up here as the same
    // `d_nr` registering a bare name and then a `src0::`-qualified one (#618).
    if crate::env_once!(std::env::var_os("LOFT_TRACE_SCHEMA").is_some()) {
        eprintln!(
            "[schema] fill d_nr={d_nr} src={} name={:?} -> reg={reg_name:?}",
            data.def(d_nr).source,
            data.def(d_nr).name,
        );
    }
    let s_type = database.structure(&reg_name, enum_value);
    data.definitions[d_nr as usize].known_type = s_type;
    if data.def_type(d_nr) == DefType::EnumValue {
        let e_tp = data.def(d_nr).parent;
        let enum_tp = data.def(e_tp).known_type;
        database.enum_value(enum_tp, &data.def(d_nr).name, data.def(d_nr).known_type);
    }
    for a_nr in 0..data.attributes(d_nr) {
        // Computed fields are not stored — skip them in the database layout.
        if data.def(d_nr).attributes[a_nr].constant {
            continue;
        }
        let a_type = data.attr_type(d_nr, a_nr);
        // @PLN25 slice (b): an `Optional(τ)` field lays out exactly like `τ` (same sentinel
        // storage) — peel the marker here so the whole DB-layout path (the `db_type` match +
        // `size`) is transparent to it. Nullability is read separately via `attr_nullable`.
        let a_type = a_type.base().clone();
        let t_nr = data.type_elm(&a_type);
        let nullable = data.attr_nullable(d_nr, a_nr);
        if t_nr < u32::MAX {
            // `@FR-L-OutOfLine` — a field whose type contains its host holds the record number
            // of a child record in the host's store, typed by the content it holds so every
            // walker follows the number and then runs the content's own routine.
            let tp = if data.field_is_out_of_line(d_nr, a_nr) {
                let mut kt = data.def(t_nr).known_type;
                if kt == u16::MAX {
                    fill_database(data, database, t_nr);
                    kt = data.def(t_nr).known_type;
                }
                database.child_rec(kt)
            } else {
                match a_type {
                    Type::Vector(c_type, _) => {
                        let c_nr = data.type_elm(&c_type);
                        // unresolved vector content — parser already emitted
                        // a diagnostic (constant-shadow, undefined type, etc.).
                        // Skip this attribute rather than panicking so the user
                        // sees the proper error instead of an interpreter crash.
                        if c_nr == u32::MAX {
                            continue;
                        }
                        // route through the shared resolver so struct fields, locals,
                        // parameters, return types and literals all derive the element
                        // id the same way (narrow leaf, nested vector, plain
                        // `known_type`).  `None` = the leaf has no id yet, which is
                        // the one case this site can fix itself: fill it, then retry.
                        let c_tp = if let Some(elem) = data.vector_element_type(&c_type, database) {
                            elem
                        } else {
                            fill_database(data, database, c_nr);
                            data.vector_element_type(&c_type, database)
                                .unwrap_or(data.def(c_nr).known_type)
                        };
                        let tp = database.vector(c_tp);
                        data.check_vector(c_nr, &c_type, tp, &data.def(d_nr).position.clone());
                        tp
                    }
                    Type::Integer(int_spec) => {
                        let IntegerSpec {
                            not_null,
                            forced_size: spec_forced,
                            ..
                        } = int_spec;
                        let field_nullable = nullable && !not_null;
                        // Post-2c: if the field's alias has a forced size(N)
                        // annotation, prefer it over the limit()-based heuristic.
                        // The alias def_nr was captured in parse_field because
                        // Type::Integer collapses alias names.
                        let alias = data.def(d_nr).attributes[a_nr].alias_d_nr;
                        // @PLN114 — fall back to the width the TYPE carries when the
                        // attribute has no alias to consult.  `parse_field` captures
                        // `alias_d_nr` for a declared struct field, but the synthetic
                        // `__tuple<…>` struct's attributes are built by `tuple_def` from
                        // element Types alone, so `forced_size(alias)` finds nothing and
                        // the range heuristic silently widens: `u8` became a 2-byte
                        // `short` and `u16` an 8-byte `integer`, which is why a tuple
                        // packed to 16 bytes where the identical record packs to 3.
                        // `IntegerSpec.forced_size` is already stamped by `parse_type`
                        // (definitions.rs:1869), so the fact is present — it just was
                        // not being read on this path.
                        let s = data
                            .forced_size(alias)
                            .or_else(|| spec_forced.map(std::num::NonZeroU8::get))
                            .unwrap_or_else(|| a_type.size(field_nullable));
                        // The Part carries the offset the field's READ and WRITE ops encode
                        // against (`part_min`), which is not the declared `min` for a nullable
                        // SIGNED narrow field: it sacrifices its bottom edge to the null
                        // sentinel, so a present `i16?` rendered one too low through the schema
                        // while reading the same field answered correctly.
                        let m = int_spec.part_min(s, field_nullable);
                        // The schema Part MUST match the op the codegen chose via the ONE
                        // width→op home, so both are taken from the SAME `NarrowIntKind`
                        // rather than re-derived here from the width.  What the schema Part
                        // decides is the READ (`ShowDb` / `to_json` / the store round-trip /
                        // every keyed lookup); a slot whose Part names a different encoding
                        // than its ops answers those routes wrong while a direct field access
                        // stays correct, which is the shape both loft#812 (2-byte, the `+1`
                        // shift a direct write never did) and loft#1437 (4-byte, a sign-extended
                        // `u32`) took.  A struct field is not a narrow-vector element, so
                        // `narrow_vec` is false; a width with no narrow Part keeps the wide
                        // 8-byte `integer`.
                        crate::data::NarrowIntKind::of(
                            s,
                            field_nullable,
                            false,
                            int_spec.unsigned_wide(),
                        )
                        .part(database, m, field_nullable)
                        .unwrap_or_else(|| database.name("integer"))
                    }
                    Type::Hash(c_nr, key_fields, _) => {
                        let mut c_tp = data.def(c_nr).known_type;
                        if c_tp == u16::MAX {
                            fill_database(data, database, c_nr);
                            c_tp = data.def(c_nr).known_type;
                        }
                        let kd = key_bearing_def(data, c_nr);
                        // @PLN25 E2 — for a synth `__nullable<S>` element the keys live
                        // in the `Some` variant, which is built up-front by the
                        // eager-variant pass in `fill_all` (so `database.hash` resolves
                        // the key fields through it AND the hash's tid lands after
                        // `Some` for native codegen).  Safety net: if a hash is reached
                        // before that pass has run, build `Some` now so key resolution
                        // still succeeds (idempotent — a no-op once the pass has run).
                        if data.def(kd).known_type == u16::MAX {
                            fill_database(data, database, kd);
                        }
                        set_mutable(data, kd, &key_fields, (d_nr, a_nr));
                        database.hash(c_tp, &key_fields)
                    }
                    Type::Index(c_nr, key_fields, _) => {
                        let mut c_tp = data.def(c_nr).known_type;
                        if c_tp == u16::MAX {
                            fill_database(data, database, c_nr);
                            c_tp = data.def(c_nr).known_type;
                        }
                        // @PLN25 E2 — for a synth `__nullable<S>` element the key fields live in the
                        // `Some` payload, so resolve the key-bearing def (mirror the hash arm) before
                        // marking them immutable; `c_nr` (the enum) has no direct key attribute.
                        let kd = key_bearing_def(data, c_nr);
                        if data.def(kd).known_type == u16::MAX {
                            fill_database(data, database, kd);
                        }
                        set_mutable_directed(data, kd, &key_fields, (d_nr, a_nr));
                        database.index(c_tp, &key_fields)
                    }
                    Type::Sorted(c_nr, key_fields, _) => {
                        let mut c_tp = data.def(c_nr).known_type;
                        if c_tp == u16::MAX {
                            fill_database(data, database, c_nr);
                            c_tp = data.def(c_nr).known_type;
                        }
                        let kd = key_bearing_def(data, c_nr);
                        if data.def(kd).known_type == u16::MAX {
                            fill_database(data, database, kd);
                        }
                        set_mutable_directed(data, kd, &key_fields, (d_nr, a_nr));
                        database.sorted(c_tp, &key_fields)
                    }
                    Type::Radix(c_nr, key_fields, _) => {
                        let mut c_tp = data.def(c_nr).known_type;
                        if c_tp == u16::MAX {
                            fill_database(data, database, c_nr);
                            c_tp = data.def(c_nr).known_type;
                        }
                        // @PLN25 E2 — for a synth `__nullable<S>` element the key fields live in
                        // the `Some` payload, so resolve the key-bearing def (mirror the hash arm).
                        let kd = key_bearing_def(data, c_nr);
                        if data.def(kd).known_type == u16::MAX {
                            fill_database(data, database, kd);
                        }
                        set_mutable(data, kd, &key_fields, (d_nr, a_nr));
                        database.spatial(c_tp, &key_fields)
                    }
                    Type::Trie(c_nr, key, _) => {
                        let mut c_tp = data.def(c_nr).known_type;
                        if c_tp == u16::MAX {
                            fill_database(data, database, c_nr);
                            c_tp = data.def(c_nr).known_type;
                        }
                        let kd = key_bearing_def(data, c_nr);
                        if data.def(kd).known_type == u16::MAX {
                            fill_database(data, database, kd);
                        }
                        set_mutable(data, kd, std::slice::from_ref(&key), (d_nr, a_nr));
                        database.trie(c_tp, &key)
                    }
                    Type::Enum(t, _, _) if data.def(t).name == "enumerate" => {
                        database.byte(0, false)
                    }
                    Type::Function(..) => {
                        // When a capturing-lambda assignment is recorded at this
                        // attribute (`assigned_lambda_d_nr` set during first-pass
                        // parsing of `set_field_check`), split into two database
                        // fields:
                        //   `<attr>`              : 4B int, lambda d_nr
                        //   `<attr>__closure_rec` : `Parts::ChildRec(closure_kt)`,
                        //                           4B u32 rec-id of the
                        //                           co-located closure record
                        // Attributes without a capturing assignment (non-capturing
                        // fn-ref struct fields, tuple elements of fn-ref type, or
                        // default-init only) use a single 4B int field so containers
                        // such as tuples keep 4B per fn-ref slot.
                        let attr_name = data.def(d_nr).attributes[a_nr].name.clone();
                        let signature = data.function_slot_name(a_type.base());
                        let lambda_d = data.def(d_nr).attributes[a_nr].assigned_lambda_d_nr;
                        let closure_rec_d = if lambda_d == u32::MAX {
                            u32::MAX
                        } else {
                            data.def(lambda_d).closure_record
                        };
                        if closure_rec_d == u32::MAX {
                            // Single 4B int layout (non-capturing / tuple-element / default-init).
                            let fn_tp = database.function(&signature);
                            database.field(s_type, &attr_name, fn_tp);
                        } else {
                            let mut c_tp = data.def(closure_rec_d).known_type;
                            if c_tp == u16::MAX {
                                fill_database(data, database, closure_rec_d);
                                c_tp = data.def(closure_rec_d).known_type;
                            }
                            let fn_tp = database.function(&signature);
                            let crec_tp = database.child_rec(c_tp);
                            database.field(s_type, &attr_name, fn_tp);
                            database.field(s_type, &format!("{attr_name}__closure_rec"), crec_tp);
                        }
                        let value = &data.def(d_nr).attributes[a_nr].value;
                        if let Some(c) = fold_declared_default(data, value) {
                            database.set_field_default(s_type, &attr_name, c);
                        }
                        continue;
                    }
                    Type::Tuple(_) => {
                        // Tuple struct fields inline the synthetic `__tuple<…>`
                        // struct's bytes.  `parse_type_full` registers the synthetic
                        // struct eagerly, while `fill_database` builds its database
                        // layout — recurse first so its `known_type` is populated
                        // before registering the host struct's tuple field, matching
                        // the vector and keyed-collection recursion above.
                        let mut c_tp = data.def(t_nr).known_type;
                        if c_tp == u16::MAX {
                            fill_database(data, database, t_nr);
                            c_tp = data.def(t_nr).known_type;
                        }
                        c_tp
                    }
                    Type::Reference(_, ref deps) if !deps.is_empty() => {
                        // Non-empty deps on a closure-record attribute mark shared
                        // capture storage: a 12-byte `DbRef` pointing at the source
                        // record rather than inline bytes (user struct fields have
                        // empty deps and take the inline layout below).
                        //
                        // #682: `is_borrowed_share` distinguishes a borrowed capture
                        // (freed by its owner) from an adopted one (cascade-freed
                        // with the closure record); both use the same 12-byte slot,
                        // matching `--native` in `generation`.
                        if deps.is_borrowed_share() {
                            database.dbref_borrow()
                        } else {
                            database.dbref()
                        }
                    }
                    _ => {
                        // Inline struct/enum-reference field (`inner: Cell`, empty
                        // deps): its bytes live inside the host record, so the host
                        // layout requires the content type's size immediately.  When
                        // the host precedes the content (forward or cross-package
                        // reference), `known_type` is still `u16::MAX`; lay it out
                        // first so `finish_type` can position the field instead of
                        // leaving offset `u16::MAX`.  Primitive fields already carry
                        // a `known_type`, and unresolved `Unknown(0)` stubs
                        // short-circuit in `fill_database`.
                        let mut kt = data.def(t_nr).known_type;
                        if kt == u16::MAX {
                            fill_database(data, database, t_nr);
                            kt = data.def(t_nr).known_type;
                        }
                        kt
                    }
                }
            };
            database.field(s_type, &data.attr_name(d_nr, a_nr), tp);
            // Record field nullability here before `a_type`'s peeled `Optional(τ)`
            // wrapper is lost (`Optional(τ)` lays out identically to `τ`).
            if nullable {
                database.set_field_nullable(s_type, &data.attr_name(d_nr, a_nr), true);
            }
            if let Some(range) = declared_range(&data.attr_type(d_nr, a_nr), database, tp) {
                database.set_field_range(s_type, &data.attr_name(d_nr, a_nr), range);
            }
            let levels = nullable_elements(&data.attr_type(d_nr, a_nr));
            if levels != 0 {
                database.set_field_elem_null(s_type, &data.attr_name(d_nr, a_nr), levels);
            }
            // The same "ONE parse-time site that knows" for the field's
            // DECLARED default.  It lives here as an IR node and the store layer has no
            // evaluator, so a cast could not consult it and wrote the type's zero.
            let declared = fold_declared_default(data, &data.def(d_nr).attributes[a_nr].value);
            // `synth_upgrade_fills` makes the function that computes it.
            if declared.is_none()
                && crate::parser::Parser::has_upgrade_fills(data, d_nr)
                && !data.def(d_nr).attributes[a_nr].constant
                && !matches!(data.def(d_nr).attributes[a_nr].value.unspan(), Value::Null)
            {
                database.set_field_computed(s_type, &data.attr_name(d_nr, a_nr));
            }
            let of_range = || {
                (!nullable)
                    .then(|| range_default(&data.attr_type(d_nr, a_nr), database, tp))
                    .flatten()
            };
            if let Some(c) = declared.or_else(of_range) {
                database.set_field_default(s_type, &data.attr_name(d_nr, a_nr), c);
            }
        }
    }
    // Propagate Data-side LinkedFieldGroups (currently: tuple element
    // groups registered by `tuple_def`) to the Database-side Type so
    // `Stores::finish_type` can place them atomically via
    // `calculate_positions_with_groups`.  Index bookkeeping groups
    // are added directly on the Database side by `Stores::index`, so
    // they don't need this copy.
    let groups = data.def(d_nr).field_groups.clone();
    if !groups.is_empty() {
        database.types[s_type as usize].field_groups.extend(groups);
    }
}

/// @PLN25 E2 — the key-bearing struct for a keyed collection.  When the element
/// was rewritten to the synthetic `__nullable<S>` enum (E2), its key field(s) live
/// inside the `Some` variant, not at the enum's top level, so key-field name lookups
/// must resolve against `Some` (whose payload offsets match the Some-wrapped records
/// the collection shares with its sibling vector).  A non-synthetic content def is
/// returned unchanged — gate-inert.
pub(crate) fn key_bearing_def(data: &Data, c_nr: u32) -> u32 {
    if data.def_type(c_nr) == DefType::Enum && data.def(c_nr).name.starts_with("__nullable<") {
        let some = data.variant_of(c_nr, "Some");
        if some != u32::MAX {
            // Single-payload: the key fields live inside the `Some` variant's inline
            // `payload` field (a dense `S`), so the key-bearing def is the payload's
            // struct, not the `Some` variant (whose direct fields are {enum, payload}).
            let payload_attr = data.attr(some, "payload");
            if payload_attr != usize::MAX
                && let Type::Reference(struct_d, _) =
                    data.def(some).attributes()[payload_attr].typedef
            {
                return struct_d;
            }
        }
    }
    c_nr
}

/// Mark a keyed collection's key fields immutable on the element definition —
/// and record, rather than index with, a key field the element does not have.
///
/// [`Data::attr`] answers `usize::MAX` for a name it cannot find, and that is
/// reachable from ordinary source: a typo (`hash<At[nosuch]>`) and the
/// `hash<K, V>` spelling every other language uses (loft#874) both land here
/// with a name that is not an attribute. Indexing with the sentinel panicked
/// with a Rust location and a caret pointing at a line that was correct as
/// written, which is the one response a user cannot act on.
///
/// The name is deferred to [`Data::take_unknown_key_fields`] rather than
/// reported here because `fill_database` has no lexer — the same
/// record-here / report-there shape as `defer_unknown` above. `decl` is the
/// FIELD that declared the collection, not the element type, so the caret can
/// land on the declaration the user wrote.
fn set_mutable(data: &mut Data, on_d: u32, fields: &[String], decl: (u32, usize)) {
    for f in fields {
        let a_nr = data.attr(on_d, f);
        if a_nr == usize::MAX {
            data.record_unknown_key_field(decl, on_d, f);
            continue;
        }
        data.definitions[on_d as usize].attributes[a_nr].mutable = false;
    }
}

fn set_mutable_directed(data: &mut Data, on_d: u32, fields: &[(String, bool)], decl: (u32, usize)) {
    for f in fields {
        let a_nr = data.attr(on_d, &f.0);
        if a_nr == usize::MAX {
            data.record_unknown_key_field(decl, on_d, &f.0);
            continue;
        }
        data.definitions[on_d as usize].attributes[a_nr].mutable = false;
    }
}

/// Can a value of type `t` hold a record of definition `target`, at any depth — through a
/// reference, an enum's payload, a collection's elements, a tuple?  A type this walk does not
/// know answers YES: a miss here would let a loop hold a header something can still move.
pub(crate) fn type_reaches(
    data: &Data,
    t: &Type,
    target: u32,
    seen: &mut std::collections::HashSet<u32>,
) -> bool {
    match t {
        Type::Integer(_)
        | Type::Boolean
        | Type::Float
        | Type::Single
        | Type::Character
        | Type::Text(_)
        | Type::Null
        | Type::Void
        | Type::Never
        | Type::Enum(_, false, _) => false,
        Type::Reference(d, _)
        | Type::Enum(d, true, _)
        | Type::Sorted(d, _, _)
        | Type::Index(d, _, _)
        | Type::Radix(d, _, _)
        | Type::Trie(d, _, _)
        | Type::Hash(d, _, _) => def_reaches(data, *d, target, seen),
        Type::Vector(elm, _) | Type::Optional(elm) | Type::RefVar(elm) | Type::Rewritten(elm) => {
            type_reaches(data, elm, target, seen)
        }
        Type::Tuple(elms) => elms.iter().any(|e| type_reaches(data, e, target, seen)),
        _ => true,
    }
}

fn def_reaches(
    data: &Data,
    d: u32,
    target: u32,
    seen: &mut std::collections::HashSet<u32>,
) -> bool {
    if d == target {
        return true;
    }
    if d as usize >= data.definitions.len() {
        return true;
    }
    if !seen.insert(d) {
        return false;
    }
    data.def(d)
        .attributes()
        .iter()
        // A type's methods stand among its attributes; a value of it holds none of them.
        .any(|a| {
            !matches!(a.typedef.base(), Type::Routine(_))
                && type_reaches(data, &a.typedef, target, seen)
        })
        || data
            .children_of(d)
            .into_iter()
            .any(|c| data.def_type(c) == DefType::EnumValue && def_reaches(data, c, target, seen))
}

/// Can a value of type `t` name a part of a record of definition `whole`, at any depth: a record
/// in it, a list in it, or through a `&` link one of its fields?  The other direction of
/// [`type_reaches`], and as careful: what the walk does not know is a part.
pub(crate) fn names_a_part(data: &Data, t: &Type, whole: u32) -> bool {
    if whole as usize >= data.definitions.len() {
        return false;
    }
    // A record holds a tuple as its members, whatever a name of the tuple itself is typed as.
    let holds = |d: u32| {
        def_reaches(data, whole, d, &mut std::collections::HashSet::new())
            || data
                .boxed_tuple(d)
                .is_some_and(|t| place_is_a_part(data, &t, whole, false))
    };
    match t {
        Type::Reference(d, _)
        | Type::Enum(d, true, _)
        | Type::Sorted(d, _, _)
        | Type::Index(d, _, _)
        | Type::Radix(d, _, _)
        | Type::Trie(d, _, _)
        | Type::Hash(d, _, _) => {
            holds(*d)
                || data
                    .children_of(*d)
                    .into_iter()
                    .any(|c| data.def_type(c) == DefType::EnumValue && holds(c))
        }
        Type::Optional(inner) | Type::Rewritten(inner) => names_a_part(data, inner, whole),
        Type::Vector(elm, _) => place_is_a_part(data, elm, whole, true),
        Type::RefVar(field) => place_is_a_part(data, field, whole, false),
        Type::Tuple(elms) => elms.iter().any(|e| names_a_part(data, e, whole)),
        _ => false,
    }
}

/// [`names_a_part`] of a place of type `t`: an element (`listed`), or what a `&` link names.
fn place_is_a_part(data: &Data, t: &Type, whole: u32, listed: bool) -> bool {
    match t.base() {
        Type::Tuple(elms) => elms.iter().any(|e| place_is_a_part(data, e, whole, false)),
        _ if is_held_by_value(t) => def_has_plain(data, whole, t, listed, &mut Vec::new()),
        _ => names_a_part(data, t, whole),
    }
}

/// A type whose value lies in the slot that holds it, with no record of its own.
fn is_held_by_value(t: &Type) -> bool {
    matches!(
        t.base(),
        Type::Integer(_)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Text(_)
            | Type::Enum(_, false, _)
    )
}

/// Does a record of definition `d` hold, at any depth, a field or an element of the kind of
/// `plain` (`listed`: an element only)?
fn def_has_plain(data: &Data, d: u32, plain: &Type, listed: bool, seen: &mut Vec<u32>) -> bool {
    if d as usize >= data.definitions.len() {
        return true;
    }
    if seen.contains(&d) {
        return false;
    }
    seen.push(d);
    data.def(d).attributes().iter().any(|a| {
        !matches!(a.typedef.base(), Type::Routine(_))
            && type_has_plain(data, &a.typedef, plain, listed, seen)
    }) || data.children_of(d).into_iter().any(|c| {
        data.def_type(c) == DefType::EnumValue && def_has_plain(data, c, plain, listed, seen)
    })
}

fn type_has_plain(data: &Data, t: &Type, plain: &Type, listed: bool, seen: &mut Vec<u32>) -> bool {
    if is_held_by_value(t) {
        return !listed && std::mem::discriminant(t.base()) == std::mem::discriminant(plain.base());
    }
    match t {
        Type::Reference(d, _)
        | Type::Enum(d, true, _)
        | Type::Sorted(d, _, _)
        | Type::Index(d, _, _)
        | Type::Radix(d, _, _)
        | Type::Trie(d, _, _)
        | Type::Hash(d, _, _) => def_has_plain(data, *d, plain, listed, seen),
        Type::Vector(elm, _) => {
            let element = listed && !is_held_by_value(elm);
            type_has_plain(data, elm, plain, element, seen)
        }
        Type::Optional(inner) | Type::RefVar(inner) | Type::Rewritten(inner) => {
            type_has_plain(data, inner, plain, listed, seen)
        }
        Type::Tuple(elms) => elms
            .iter()
            .any(|e| type_has_plain(data, e, plain, listed, seen)),
        Type::Null | Type::Void | Type::Never => false,
        _ => true,
    }
}
