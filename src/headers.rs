// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent): a used file placed from its header
//! @PLN249 B2 — a used file's header: its declarations as an image `Data`, every number in
//! it local to the header, and the one mapping that takes it back into a program.
//!
//! A header holds the file's own definitions first, numbered from zero, with their bodies
//! left out ([`declaration`]); then one STUB per outside definition they name, whose `name`
//! is that definition's key ([`Keys::def`]), so an outside name is a definition number like any
//! other.  A database type number past the base types is an index into the header's
//! `type_keys` ([`crate::lib_ids::TypeNames::key`]).  A variable number (a type's deps) is the
//! function's own and is kept.
//!
//! Every number a declaration holds is reached by ONE walk ([`map_definition`]), given one
//! function per kind of number: the writer and the reader are that walk with different
//! functions.  A field the walk misses keeps the WRITING program's number, so only a header
//! read by a program that numbers differently can show it: [`check_all`] writes headers in
//! one run (`LOFT_WRITE_HEADERS=<dir>`) and compares them in another (`LOFT_CHECK_HEADERS`).

use crate::data::{Body, Data, Definition, Deps, Type, Value};
use crate::database::{BASE_TYPES, Stores};
use crate::lib_ids::TypeNames;
use std::collections::{HashMap, HashSet};

/// The source number a header gives its own definitions.
const HEADER_SOURCE: u16 = 2;

/// What a number in a declaration numbers, and so how a header carries it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberKind {
    /// A definition: mapped by [`Numbers::def`].
    Definition,
    /// A database type: mapped by [`Numbers::db_type`].
    DbType,
    /// A variable of the definition itself (a parameter, a `dep`): the same in every program.
    Variable,
    /// A source file: the header's own, set where the header is placed.
    Source,
    /// A count, a size, an ordinal, a flag set: the same in every program.
    Plain,
    /// Held by a body or the variable table, which a header leaves out.
    Body,
}

/// Every integer field of the image schema (`lib/loft_ir/src/ir.loft`) in the records a
/// declaration holds, with what it numbers.  [`map_definition`] maps the `Definition` and
/// `DbType` ones; a field the table does not name is one nobody decided for, and a header
/// written by one program would carry it into another unmapped
/// (`tests/ir_schema_roundtrip.rs` fails on it).
pub const NUMBERED_FIELDS: &[(&str, NumberKind)] = &[
    ("Position.line", NumberKind::Plain),
    ("Position.pos", NumberKind::Plain),
    ("IntegerSpec.min", NumberKind::Plain),
    ("IntegerSpec.max", NumberKind::Plain),
    ("IntegerSpec.forced_size", NumberKind::Plain),
    ("TypeT.TyUnknown.n", NumberKind::Definition),
    ("TypeT.TyText.dep", NumberKind::Variable),
    ("TypeT.TyEnum.n", NumberKind::Definition),
    ("TypeT.TyEnum.dep", NumberKind::Variable),
    ("TypeT.TyReference.n", NumberKind::Definition),
    ("TypeT.TyReference.dep", NumberKind::Variable),
    ("TypeT.TyVector.dep", NumberKind::Variable),
    ("TypeT.TyRoutine.n", NumberKind::Definition),
    ("TypeT.TyIterator.keeps", NumberKind::Plain),
    ("TypeT.TySorted.n", NumberKind::Definition),
    ("TypeT.TySorted.dep", NumberKind::Variable),
    ("TypeT.TyIndex.n", NumberKind::Definition),
    ("TypeT.TyIndex.dep", NumberKind::Variable),
    ("TypeT.TyRadix.n", NumberKind::Definition),
    ("TypeT.TyRadix.dep", NumberKind::Variable),
    ("TypeT.TyHash.n", NumberKind::Definition),
    ("TypeT.TyHash.dep", NumberKind::Variable),
    ("TypeT.TyFunction.dep", NumberKind::Variable),
    ("TypeT.TyFunction.consts", NumberKind::Plain),
    ("TypeT.TyTrie.n", NumberKind::Definition),
    ("TypeT.TyTrie.dep", NumberKind::Variable),
    // A default's or a check's expression.
    ("Node.NdLine.n", NumberKind::Plain),
    ("Node.NdInt.n", NumberKind::Plain),
    ("Node.NdLong.n", NumberKind::Plain),
    ("Node.NdEnum.ord", NumberKind::Plain),
    ("Node.NdEnum.tp", NumberKind::DbType),
    ("Node.NdCall.def_nr", NumberKind::Definition),
    ("Node.NdCallRef.var", NumberKind::Variable),
    ("Node.NdVar.n", NumberKind::Variable),
    ("Node.NdSet.var", NumberKind::Variable),
    ("Node.NdBreak.n", NumberKind::Plain),
    ("Node.NdContinue.n", NumberKind::Plain),
    ("Node.NdIter.var", NumberKind::Variable),
    ("Node.NdTupleGet.var", NumberKind::Variable),
    ("Node.NdTupleGet.idx", NumberKind::Plain),
    ("Node.NdTuplePut.var", NumberKind::Variable),
    ("Node.NdTuplePut.idx", NumberKind::Plain),
    ("Node.NdFnRef.def_nr", NumberKind::Definition),
    ("Node.NdFnRef.var", NumberKind::Variable),
    ("Node.NdFnRefDnr.n", NumberKind::Variable),
    ("Block.scope", NumberKind::Plain),
    ("Block.var_size", NumberKind::Plain),
    ("Attribute.alias_d_nr", NumberKind::Definition),
    ("Attribute.assigned_lambda_d_nr", NumberKind::Definition),
    ("LinkedFieldGroup.kind", NumberKind::Plain),
    ("LinkedFieldGroup.instance", NumberKind::DbType),
    ("LinkedFieldGroup.field_indices", NumberKind::Plain),
    ("LinkedFieldGroup.alignment", NumberKind::Plain),
    ("LinkedFieldGroup.size", NumberKind::Plain),
    ("Definition.source", NumberKind::Source),
    ("Definition.def_type", NumberKind::Plain),
    ("Definition.parent", NumberKind::Definition),
    ("Definition.op_code", NumberKind::Plain),
    ("Definition.known_type", NumberKind::DbType),
    ("Definition.closure_record", NumberKind::Definition),
    ("Definition.bounds", NumberKind::Definition),
    ("Definition.forced_size", NumberKind::Plain),
    ("Definition.purity", NumberKind::Plain),
    ("Definition.type_params", NumberKind::Definition),
    ("Definition.instance_of", NumberKind::Definition),
    ("Definition.native_answer_tp", NumberKind::DbType),
    ("Definition.ref_evacuations", NumberKind::Body),
    ("Definition.returned_ref_param", NumberKind::Plain),
];

/// The two kinds of number a declaration holds that move between programs.
pub(crate) struct Numbers<'a> {
    /// A definition number: a type's definition, a call's target, a parent.
    pub def: &'a mut dyn FnMut(u32) -> u32,
    /// A database type number: a definition's `known_type`, an enum value's type.
    pub db_type: &'a mut dyn FnMut(u16) -> u16,
    /// The operator arguments that are type rows (a field default's `OpDatabase`), when this
    /// mapping moves type numbers between a header and a program.
    pub rows: Option<&'a Rows>,
}

/// Which arguments of each operator carry a database type row ([`Data::type_row_args`]),
/// keyed by the PROGRAM's definition number: `program_after` when the mapping takes header
/// numbers to the program's (the key is the number after it), else before.
pub(crate) struct Rows {
    of: std::collections::HashMap<u32, Vec<usize>>,
    /// Each operator's operands that are a definition's number written as an integer
    /// ([`crate::data::Data::def_number_args`]).
    defs: std::collections::HashMap<u32, usize>,
    /// The operators a pending marker is written on (`Parser::pending_holder`), by name.
    pending: std::collections::HashMap<u32, &'static str>,
    copy_record: u32,
    program_after: bool,
}

impl Rows {
    pub(crate) fn of(data: &Data, program_after: bool) -> Self {
        Rows {
            of: data.type_row_args(),
            defs: data.def_number_args(),
            pending: ["OpNot", "OpSizeofRef"]
                .into_iter()
                .map(|n| (data.def_nr(n), n))
                .collect(),
            copy_record: data.def_nr("OpCopyRecord"),
            program_after,
        }
    }
}

impl<'a> Numbers<'a> {
    /// A mapping between numbers of one program, where a type row stays as it is.
    pub(crate) fn plain(
        def: &'a mut dyn FnMut(u32) -> u32,
        db_type: &'a mut dyn FnMut(u16) -> u16,
    ) -> Self {
        Numbers {
            def,
            db_type,
            rows: None,
        }
    }
}

impl Numbers<'_> {
    /// `u32::MAX` names no definition and stays as it is.
    fn def_nr(&mut self, n: &mut u32) {
        if *n != u32::MAX {
            *n = (self.def)(*n);
        }
    }

    /// A base type and `u16::MAX` (no type) are the same number in every program.
    fn type_nr(&mut self, t: &mut u16) {
        if *t >= BASE_TYPES && *t != u16::MAX {
            *t = (self.db_type)(*t);
        }
    }
}

/// Every definition number inside type `tp`.  `Unknown(0)` names nothing; a scalar, text,
/// `keys`, null, void and never hold no number.
pub(crate) fn map_type(tp: &mut Type, m: &mut Numbers) {
    match tp {
        Type::Unknown(n) => {
            if *n != 0 {
                m.def_nr(n);
            }
        }
        Type::Routine(n)
        | Type::Enum(n, _, _)
        | Type::Reference(n, _)
        | Type::Sorted(n, _, _)
        | Type::Index(n, _, _)
        | Type::Radix(n, _, _)
        | Type::Trie(n, _, _)
        | Type::Hash(n, _, _) => m.def_nr(n),
        Type::RefVar(t) | Type::Rewritten(t) | Type::Optional(t) | Type::Vector(t, _) => {
            map_type(t, m);
        }
        Type::Iterator(a, b, _) => {
            map_type(a, m);
            map_type(b, m);
        }
        Type::Function(args, result, _, _) => {
            for a in args {
                map_type(a, m);
            }
            map_type(result, m);
        }
        Type::Tuple(elems) => {
            for e in elems {
                map_type(e, m);
            }
        }
        _ => {}
    }
}

/// Definition number `d`, held in an expression as an integer; one that is negative names none.
fn map_number(d: &mut i32, m: &mut Numbers) {
    if let Ok(mut n) = u32::try_from(*d) {
        m.def_nr(&mut n);
        *d = i32::try_from(n).unwrap_or(-1);
    }
}

/// Every definition and database type number inside expression `v`: a call's target, a
/// function reference's, an enum value's type, and the types a block, a function reference
/// and a nested node carry.  A variable number is the function's own and stays.
pub(crate) fn map_value(v: &mut Value, m: &mut Numbers) {
    match v {
        Value::Call(d, args) => {
            let program = *d;
            m.def_nr(d);
            if let Some(rows) = m.rows {
                let op = if rows.program_after { *d } else { program };
                let named = rows.defs.get(&op).copied().or_else(|| {
                    let name = rows.pending.get(&op).copied().unwrap_or_default();
                    crate::parser::Parser::pending_holder(name, args)
                });
                if let Some(Value::Int(d)) = named.and_then(|k| args.get_mut(k)) {
                    map_number(d, m);
                }
                for &k in rows.of.get(&op).map_or(&[][..], Vec::as_slice) {
                    if let Some(Value::Int(row)) = args.get_mut(k) {
                        // Flag bits stay beside the row: two of `OpCopyRecord`'s
                        // (`keys::COPY_TP_MASK`), and the top bit of any other operator's (a
                        // source given away, a linked group's view).  `u16::MAX` is no type.
                        let mask = if op == rows.copy_record {
                            i32::from(crate::keys::COPY_TP_MASK)
                        } else if *row == i32::from(u16::MAX) {
                            -1
                        } else {
                            0x7FFF
                        };
                        if let Ok(mut t) = u16::try_from(*row & mask) {
                            m.type_nr(&mut t);
                            *row = i32::from(t) | (*row & !mask);
                        }
                    }
                }
            }
        }
        Value::Enum(_, t) => m.type_nr(t),
        Value::FnRef(d, _, tp) => {
            if let Ok(mut n) = u32::try_from(*d) {
                m.def_nr(&mut n);
                *d = i32::try_from(n).unwrap_or(-1);
            }
            map_type(tp, m);
        }
        Value::Block(bl) | Value::Loop(bl) => {
            map_type(&mut bl.result, m);
            // A deferred read, write or literal of an OPEN generic instance names the instance
            // by its definition number, the block's first operand (`Parser::TV_FIELD`); a
            // deferred overload call names its two files each by a definition of it.
            let numbers = match bl.name {
                crate::parser::Parser::TV_FIELD
                | crate::parser::Parser::TV_FIELD_SET
                | crate::parser::Parser::TV_OBJECT => 1,
                crate::parser::Parser::TV_SELECT => 2,
                _ => 0,
            };
            for op in bl.operators.iter_mut().take(numbers) {
                if let Value::Int(d) = op {
                    map_number(d, m);
                }
            }
        }
        // The node a span wraps is its child, mapped with the others below.
        Value::Span(..) => {}
        _ => {}
    }
    v.for_each_child_mut(&mut |c| map_value(c, m));
}

/// Every number definition `def` holds as a declaration ([`declaration`]).
pub(crate) fn map_definition(def: &mut Definition, def_body: &mut Body, m: &mut Numbers) {
    m.def_nr(&mut def.parent);
    m.def_nr(&mut def.closure_record);
    m.def_nr(&mut def.instance_of);
    // A function's constant twin (`__const_<name>`), one of the file's own declarations: the
    // store reads it back by place among them (`ir_read`).
    m.def_nr(&mut def.literal_const);
    m.type_nr(&mut def.known_type);
    m.type_nr(&mut def.native_answer_tp);
    map_type(&mut def.returned, m);
    for t in &mut def.instance_args {
        map_type(t, m);
    }
    for d in def.type_params.iter_mut().chain(def.bounds.iter_mut()) {
        m.def_nr(d);
    }
    for g in &mut def.field_groups {
        m.type_nr(&mut g.instance);
    }
    // A constant's value and a generic template's body (`declaration_of`); every other header
    // definition's is `Null`, and its variable table empty.
    map_value(&mut def_body.code, m);
    def_body.variables.for_each_type_mut(|t| map_type(t, m));
    for a in &mut def.attributes {
        map_type(&mut a.typedef, m);
        map_value(&mut a.value, m);
        map_value(&mut a.check, m);
        map_value(&mut a.check_message, m);
        m.def_nr(&mut a.alias_d_nr);
        m.def_nr(&mut a.assigned_lambda_d_nr);
    }
}

/// What a header holds of definition `def`: everything but its body and its variable table.
/// A constant's value is no body: it is what the constant declares, read where it is used.
///
/// A hidden parameter (a work or result buffer, `__ref_<n>`) is named by its position: its
/// name is the body's local it was promoted from, which depends on the order the body was
/// built in — two programs reaching a callee before or after its caller number the caller's
/// buffers differently — while a caller fills it by position and no call can name it.
#[must_use]
pub fn declaration(def: &Definition, def_body: &Body) -> Declared {
    let mut d = def.clone();
    let mut d_body = Body {
        code: if d.def_type == crate::data::DefType::Constant {
            def_body.code.clone()
        } else {
            Value::Null
        },
        variables: def_body.variables.clone(),
    };
    // The parameters' variables are the signature's: a caller reads its callee's parameter
    // slots.  Up to the trailing work buffers, whose order follows the build ([`comparable`]).
    let kept = def
        .attributes
        .iter()
        .rposition(|a| !a.work_buffer)
        .map_or(0, |i| i + 1);
    d_body.variables = def_body.variables.leading_arguments(kept);
    let vars = usize::from(d_body.variables.count());
    for (i, a) in d.attributes.iter_mut().enumerate() {
        if a.hidden && a.name.starts_with("__ref_") {
            d.attr_names.remove(&a.name);
            // Numbered by its place, not by the order the body minted it; still a `__ref`
            // name, which says a caller's buffer (`use_analysis::is_synth_buffer`).
            a.name = format!("__ref_at_{i}");
            d.attr_names.insert(a.name.clone(), i);
            if i < vars {
                let name =
                    crate::variables::VarName::new(&a.name, crate::variables::NameKind::Made);
                d_body.variables.rename_binding(i as u16, name);
            }
        }
    }
    (d, d_body)
}

/// `d` as two whole-program builds can be compared: its trailing work buffers in an order of
/// their own.  A build appends a function's work buffers in the order its body numbers their
/// locals, and that order follows which file the program reached first (a caller parsed
/// before its callee's declaration takes the buffer on pass 2 rather than pass 1).  Every
/// caller in one build reads that build's order, and a per-file build has one order: the
/// header keeps it, and only a comparison between two programs reads them as a set.
fn comparable(mut d: Definition) -> Definition {
    let first = d
        .attributes
        .iter()
        .rposition(|a| !a.work_buffer)
        .map_or(0, |i| i + 1);
    d.attributes[first..].sort_by_cached_key(|a| format!("{:?}", a.typedef));
    for i in first..d.attributes.len() {
        let a = &mut d.attributes[i];
        d.attr_names.remove(&a.name);
        a.name = format!("__hidden_{i}");
        d.attr_names.insert(a.name.clone(), i);
    }
    d
}

/// @PLN249 B1 — each file's name in a key: the package's name and the path inside it, so one
/// file has one key whether a program reached it through its package (`loft_opt::opt_writes`)
/// or through a `--lib` directory (`opt_writes`).  The program's own file is `main` and the
/// standard library `std`; a file with no `loft.toml` above it keeps the program's label.
pub struct FileKeys {
    keys: HashMap<u16, String>,
}

impl FileKeys {
    #[must_use]
    pub fn new(data: &Data) -> Self {
        let mut keys = HashMap::new();
        for (source, label) in files_of(data) {
            let key = file_of(data, source)
                .and_then(crate::manifest::package_key)
                .unwrap_or(label);
            keys.insert(source, key);
        }
        FileKeys { keys }
    }

    /// The key of file `source`.
    #[must_use]
    pub fn of(&self, data: &Data, source: u16) -> String {
        self.keys
            .get(&source)
            .cloned()
            .unwrap_or_else(|| data.source_label(source))
    }
}

/// The names a header keys types by: [`crate::lib_ids::TypeNames`] with each file labelled by
/// its [`FileKeys`] key, so a type has one name whether its file was parsed or placed, and
/// whichever other files the program loads (@PLN249 B10b).
#[must_use]
pub fn type_names<'a>(data: &'a Data, stores: &'a Stores) -> TypeNames<'a> {
    TypeNames::with_labels(data, stores, FileKeys::new(data).keys)
}

/// The program's files that have a header: its libraries and the program's own file — whose
/// signatures a build placing the libraries from their headers must reproduce.
pub(crate) fn files_of(data: &Data) -> Vec<(u16, String)> {
    let mut files = data.source_label_pairs();
    files.push((crate::data::MAIN_SOURCE, "main".to_string()));
    files
}

/// The file source `source` was read from ([`file_of`]), for the per-file build's driver.
#[must_use]
pub fn source_path(data: &Data, source: u16) -> Option<&str> {
    file_of(data, source)
}

/// The file source `source` was read from: the one the parser recorded, else where its first
/// definition stands (the parser records a file only for some imports).
fn file_of(data: &Data, source: u16) -> Option<&str> {
    data.source_file(source).or_else(|| {
        (0..data.definitions())
            .find(|&d| data.def(d).source == source)
            .map(|d| data.def(d).position.file.as_str())
            .filter(|f| !f.is_empty())
    })
}

/// Where in directory `dir` the header of source file `file`, used as `id`, is: its file key
/// ([`FileKeys`]) with `::` as `.`, then `.hdr` — the name [`check_all`] writes it under.
#[must_use]
pub fn header_path(dir: &str, file: &str, id: &str) -> String {
    let key = crate::manifest::package_key(file).unwrap_or_else(|| id.to_string());
    format!("{dir}/{}.hdr", key.replace("::", "."))
}

/// A definition spelled from other types (`vector<Layout>`, `__nullable<LoopVar>`): minted by
/// whichever file names it first, so it belongs to no file.
fn spelled(def: &Definition) -> bool {
    def.name.contains('<')
}

/// A header stub [`place`] makes the definition of, as the parser makes it wherever it meets
/// the type, so the reader finds the program's own or makes the one it would: a tuple's record
/// (`Data::tuple_def`) from the fields its stub keeps, a struct's `__nullable<S>`
/// (`Data::nullable_enum_for`) from the struct its stub returns, a vector's store wrapper
/// (`main_vector<T>`, `Data::vector_def`) from the vector its stub returns.  Every other stub
/// has no fields and returns nothing.  A stub's return is written plain, so `base` changes nothing
/// here; it keeps the test seeing through `τ?` (`@FR-N-Shape`).
fn made_by_reader(stub: &Definition) -> bool {
    !stub.attributes.is_empty()
        || matches!(stub.returned.base(), Type::Reference(..) | Type::Vector(..))
}

/// The key prefix of a generic's instance ([`Keys::def`]).
const INSTANCE: &str = "instance:";

/// A header stub of a generic's instance: it keeps the instance's parameter types and names
/// its template as its `parent`, and a program that has no such instance makes it with
/// `Parser::instantiate_template` (`Placement::pending`).
fn instance_stub(stub: &Definition) -> bool {
    stub.name.starts_with(INSTANCE)
}

/// The template generic instance `d` was made from (`i_<LEN><bindings>_<template>`, a
/// library's template with `@<library>` in its bindings, a program's of a standard library's name
/// with `@` alone), or `u32::MAX`.
fn instance_template(data: &Data, d: u32) -> u32 {
    let Some(k) = Data::split_key(data.def(d).name()) else {
        return u32::MAX;
    };
    let label = k.spelling.rsplit_once('@').map(|(_, l)| l);
    (0..data.definitions())
        .find(|&t| {
            let def = data.def(t);
            def.name == k.rest
                && def.def_type() == crate::data::DefType::Generic
                && label.map_or(
                    matches!(
                        def.source,
                        crate::data::STD_SOURCE | crate::data::MAIN_SOURCE
                    ),
                    |l| {
                        if def.source == crate::data::MAIN_SOURCE {
                            l.is_empty()
                        } else {
                            data.source_label(def.source) == l
                        }
                    },
                )
        })
        .unwrap_or(u32::MAX)
}

/// Marks a header's made stub in a placed declaration until [`place`] has made it.
const TUPLE_MARK: u32 = 0xF000_0000;

/// @PLN249 B18 — marks a placed declaration's reference to a function of a file the job builds
/// alone (`Data::lone_sources`), placed before that file declared it: the header's own number
/// for the key, bound by [`bind_late`] once the file's header sweep has declared it.
const LATE_MARK: u32 = 0xE000_0000;

/// A definition the program makes from what its own calls need — a spelled type, a generic's
/// instance (`i_4text_t_6vector_contains`), a function's copy for one call shape
/// (`rewrite@cp4`), a function's version for a member of a linked group, and what such a definition
/// holds: another program makes others, so no file's header holds it.
fn per_program(data: &Data, d: u32) -> bool {
    let def = data.def(d);
    spelled(def)
        || def.is_instance()
        || def.is_group_version()
        || data.is_cascade_of_spelled_type(d)
        || def.is_program_record()
        || data.is_cascade_of_program_record(d)
        || (data.twins.origin_of(d) != d
            && !(def.is_list_form()
                || def.is_link_form()
                || def.is_link_place()
                || def.is_owning_version()
                || def.is_value_body()))
        // A variant of such an enum (`Null` of `__nullable<LoopVar>`) is made with it.
        || (def.parent < data.definitions() && def.parent != d && per_program(data, def.parent))
}

/// The definitions file `source` declares, in the program's order: what its header holds.
#[must_use]
pub fn own_of(data: &Data, source: u16) -> Vec<u32> {
    (0..data.definitions())
        .filter(|&d| {
            data.def(d).source == source
                && !per_program(data, d)
                // A stub the first pass made for a name not yet declared, which no
                // declaration adopted: a construction it guessed a type from, not a declaration.
                && data.def(d).def_type != crate::data::DefType::Unknown
        })
        .collect()
}

/// The key header definition `i` has as the file's own: the file's key, its parent's name
/// where it has one, and its name — [`Keys::def`] read off the header.
fn header_key(header: &Header, i: u32) -> String {
    let def = header.data.def(i);
    let label = header.data.source_label(HEADER_SOURCE);
    if def.parent < header.own {
        format!(
            "{label}::{}::{}",
            header.data.def(def.parent).name,
            def.name
        )
    } else {
        format!("{label}::{}", def.name)
    }
}

/// The keys of one program's definitions and types.
pub struct Keys<'a> {
    data: &'a Data,
    files: FileKeys,
    names: TypeNames<'a>,
}

impl<'a> Keys<'a> {
    #[must_use]
    pub fn new(data: &'a Data, stores: &'a Stores) -> Self {
        let files = FileKeys::new(data);
        let names = TypeNames::with_labels(data, stores, files.keys.clone());
        Keys { data, files, names }
    }

    /// The key of definition `d`: its file's key ([`FileKeys`]), its parent's name where it
    /// has one (two enums of one file may each have a variant `Dot`), and its name.  A
    /// definition spelled from other types is its type's key, the same whichever file made it.
    #[must_use]
    pub fn def(&self, d: u32) -> String {
        let def = self.data.def(d);
        if spelled(def) && def.known_type != u16::MAX {
            return format!("type:{}", self.names.key(def.known_type));
        }
        function_key(self.data, &self.files, d)
    }

    /// The key of database type `t` ([`TypeNames::key`] over the file keys).
    #[must_use]
    pub fn ty(&self, t: u16) -> String {
        self.names.key(t)
    }
}

/// The key of definition `d` that no type spells ([`Keys::def`]), which needs no type names:
/// what a placed function's callees are resolved by ([`placed_calls`]).
fn function_key(data: &Data, files: &FileKeys, d: u32) -> String {
    let def = data.def(d);
    // A generic's instance is named by its template and bindings (`D-Key`, @FR-G-Key), the
    // same in every program, whichever file's call first made it.
    if def.is_instance() {
        return format!("{INSTANCE}{}", def.name);
    }
    let label = files.of(data, def.source);
    if def.parent != u32::MAX && def.parent < data.definitions() {
        format!("{label}::{}::{}", data.def(def.parent).name, def.name)
    } else {
        format!("{label}::{}", def.name)
    }
}

/// @PLN249 B18 — the functions each placed function calls (`Data::calls_elsewhere`), in this
/// program's numbering: the edges its body gave the call graph (`work_buffer::static_calls`).
/// A key no definition here has yet names a function not declared so far, and gives no edge.
#[must_use]
pub fn placed_calls(data: &Data) -> HashMap<u32, Vec<u32>> {
    if data.calls_elsewhere.is_empty() {
        return HashMap::new();
    }
    let files = FileKeys::new(data);
    let mut by_key: HashMap<String, Vec<u32>> = HashMap::new();
    for d in 0..data.definitions() {
        let def = data.def(d);
        if spelled(def) && def.known_type != u16::MAX {
            continue;
        }
        by_key
            .entry(function_key(data, &files, d))
            .or_default()
            .push(d);
    }
    data.calls_elsewhere
        .iter()
        .map(|(&d, keys)| {
            let mut to: Vec<u32> = Vec::new();
            for c in keys.iter().filter_map(|k| by_key.get(k)).flatten() {
                if !to.contains(c) {
                    to.push(*c);
                }
            }
            (d, to)
        })
        .collect()
}

/// A file's header in memory.
pub struct Header {
    /// The file's declarations, then a stub per outside definition named.
    pub data: Data,
    /// How many of `data`'s definitions are the file's own.
    pub own: u32,
    /// The key of each database type past the base types the declarations name, in the
    /// order a header number `BASE_TYPES + i` names them.
    pub type_keys: Vec<String>,
    /// The length of the source the header was written from: a header is fresh only for a
    /// source of this length (and older than the header).
    pub source_len: u64,
    /// The content hash of that source (`lexer::content_stamp`).
    pub source_hash: u64,
    /// The file's name (`source_name::name`) when it was compiled: its functions' C names hold
    /// it, so a state whose files are named otherwise by now is not linked with new code.
    pub file_name: String,
    /// The compiler build that wrote it (`cache::build_signature`): another build may lay
    /// the same declarations out differently.
    pub build: String,
    /// The components the file's package binds ([`components_of_file`]): its unit holds what
    /// the component search found, so another install state builds the file again.
    pub components: u64,
    /// The libraries the file uses, each as the label it had and the file it was read from:
    /// a reader loads them before the file.
    pub uses: Vec<(String, String)>,
    /// The files the file reaches without using them, each as its label and file: a method
    /// another file of the package declares, reached by `(Disp-Trigger)`, and an importer whose
    /// type the file names (`@FR-F-Surface`).  A build of the file alone needs them parsed beside
    /// it; they are no part of its namespace.
    pub reaches: Vec<(String, String)>,
    /// The imports applied into the file: a used library's label, the name and the name it
    /// is bound as (`None` for `::*`), and whether it passes on (`pub use`).
    pub imports: Vec<(String, Option<(String, String)>, bool)>,
    /// The qualifier each bare `use` in the file binds, with the label of the library it
    /// names, where the two differ (a package's own module is labelled `<pkg>::<module>`).
    pub aliases: Vec<(String, String)>,
    /// The file says `#package` (`@FR-F-Package`).
    pub package: bool,
    /// The file says `#width 32` (@PLN204).
    pub width32: bool,
    /// What the file shows other files ([`api_stamp`]): a file that uses it is compiled
    /// again only when this moves.
    pub api: u64,
    /// The file's own functions (by their place among its declarations) whose body is loft
    /// code: a declaration carries no code, and a caller asks (`Data::has_loft_body`).
    pub bodied: Vec<u32>,
    /// The file's own structs (by their place among its declarations) declared `value struct`:
    /// a value is copied, compared and stored inline, and `Data::is_value_struct` is a set
    /// beside the declarations, not a field of one, so a placed struct carries it here.
    pub value_structs: Vec<u32>,
    /// The file's own bound HOLDERS (by place): its interfaces' associated types and its
    /// generics' type variables (`Definition::bound_holder`).  A method on one is keyed with
    /// the holder's spelling (`Data::key_type_name`), so a placed holder must still be one for
    /// a caller to find the stubs its bounds made; the image carries no such flag.
    pub holders: Vec<u32>,
    /// The parameters each of those functions writes through, where it writes any
    /// (`use_analysis::callee_written_params`): a caller's view of what it handed over is
    /// copied when the callee may write it, and a declaration has no body to ask.
    pub writes: Vec<(u32, Vec<u16>)>,
    /// @PLN249 B18 — the functions each of those functions calls (`Value::Call`), by key, in
    /// the order its body first calls them, beside the function's own key: a placed function's
    /// edges in the call graph, and the per-file driver's (`per_file_build::in_call_cycles`).
    pub calls: Vec<(u32, String, Vec<String>)>,
    /// @PLN249 B18 — each of those functions the body sweep walked: where its item starts
    /// (line, column) and the names its body mentions (`Data::walk_marks`).  A lone job adds a
    /// placed partner's functions to its walk with them, so its member's bodies are read in the
    /// order of the whole program (`walk_order::walk_rank`).
    pub mentions: Vec<(u32, u32, u32, Vec<String>)>,
    /// What each of those functions answers, its body's return class
    /// (`use_analysis::return_ownership`, encoded by `use_analysis::own_code`) and how it
    /// delivers a heap answer (`use_analysis::heap_return_delivery`, encoded by
    /// `use_analysis::delivery_code`): a caller's lowering of the call reads them, and a
    /// declaration has no body to ask.
    pub returns: Vec<(u32, u8, u16, u8)>,
    /// Each loft function whose body adds parameters, with how many it has before the body
    /// is read (`Data::declared_attrs`): a lone job's caller read before the whole program
    /// reads the body hands only those.
    pub declared: Vec<(u32, u16)>,
    /// @PLN253 — each loft function whose return borrows other parameters after the body sweep
    /// than in the end, with those of the sweep (`Data::swept_borrows`).
    pub swept: Vec<(u32, Vec<u16>)>,
    /// Each loft function's parameter facts by kind (`data::PARAMS_REASSIGNS`, …):
    /// `(place, kind, parameters)`, where it has any.
    pub params: Vec<(u32, u8, Vec<u16>)>,
    /// Each loft function that never mints the store it answers (`use_analysis::never_mints`).
    pub never_mints: Vec<u32>,
    /// Each loft function's other body facts (`scopes::placed_facts`): `(place, name, answer)`.
    pub facts: Vec<(u32, String, String)>,
    /// One of the file's own bodies calls a store loader (`upgrade_names::is_loader`): a program
    /// that places the file makes the upgrade drain that call is wrapped in, and the fill
    /// functions the drain calls (`Parser::synth_upgrade_drain`).
    pub loads: bool,
    /// Each of the file's closure records' attributes that shares a captured vector, by the
    /// record's place among the declarations, with the vector's type
    /// (`Data::closure_shared_vectors`): the record's drop walks the vector, and only the
    /// body that made the record knows it is one.
    pub shared: Vec<(u32, String, Type)>,
    /// `@FR-L-Escape` — each closure the file writes into a function field: the closure, its own
    /// record and the function it is written in, by place, then the key of the type that declares
    /// the field (`program_fills::host_key`) and the field.
    pub fills: Vec<(u32, u32, u32, String, String)>,
    /// The element type of each vector the file's bodies hold (`Data::vector_def` keeps the
    /// asking file's source on the `vector<T>` definition).  A program that places the file
    /// makes their store wrappers (`main_vector<T>`) again: the file's unit names their type
    /// numbers, which the link unit defines, and no declaration of the file names them.
    pub vectors: Vec<Type>,
    /// Each keyed collection type a local of the file's functions holds (`hash`, `index`,
    /// `sorted`, `spatial`, `trie` of a record): a program that places the file registers their
    /// database types as it registers a parsed function's (`typedef::register_keyed`) — the
    /// file's unit names their type numbers, which the link unit defines, and no declaration of
    /// the file names them.
    pub keyed: Vec<Type>,
    /// What each own loft function's fn-carrying parameters' bodies do with them, by
    /// `(place, parameter, bits)` (`scopes::closure_keep::closure_param_facts`): a caller's
    /// closure handed to one is released with the call's statement only where the callee
    /// stores it nowhere, and a declaration has no body to ask.
    pub closure_params: Vec<(u32, u16, u8)>,
    /// What each own loft function that takes a hidden return buffer answers, by `(place,
    /// bits)` ([`BUFFER_LIVE`], [`BUFFER_LIVE_OR_NULL`]): a caller drops the
    /// guard on, or rebinds to, a buffer the callee always answers, and a declaration has no
    /// body to ask.
    pub buffers: Vec<(u32, u8)>,
}

/// The header of file `source` of a compiled program.
#[must_use]
pub fn write(data: &Data, stores: &Stores, source: u16, hooks: crate::scopes::FactHooks) -> Header {
    write_with(&mut crate::scopes::FactCx::new(data, stores, hooks), source)
}

/// [`write`] with the whole-program summaries of `cx`, computed once for every file a run
/// writes.
#[expect(
    clippy::too_many_lines,
    reason = "one walk over the file's declarations and the stubs they name; every part of the header shares its numbering closures"
)]
pub(crate) fn write_with(cx: &mut crate::scopes::FactCx, source: u16) -> Header {
    let (data, stores) = (cx.data, cx.stores);
    let own = own_of(data, source);
    let local: HashMap<u32, u32> = own
        .iter()
        .enumerate()
        .map(|(i, &d)| (d, i as u32))
        .collect();
    let keys = Keys::new(data, stores);
    let rows = Rows::of(data, false);
    let mut stubs: Vec<u32> = Vec::new();
    let mut stub_of: HashMap<u32, u32> = HashMap::new();
    let mut type_keys: Vec<String> = Vec::new();
    let mut type_of: HashMap<u16, u16> = HashMap::new();
    let mut defs: Vec<Definition> = Vec::new();
    let mut def_bodies = crate::data::Bodies::default();
    let mut shared_of = shared_by_place(data, &local);
    let mut shared: Vec<(u32, String, Type)> = Vec::new();
    let mut vectors: Vec<Type> = Vec::new();
    let mut keyed: Vec<Type> = Vec::new();
    // The file's declarations, then the stubs they name — a tuple stub's fields name more.
    let mut at = 0;
    while at < own.len() + stubs.len() {
        let (mut decl, mut decl_body) = if at < own.len() {
            declaration_of(data, own[at])
        } else {
            header_stub(data, &keys, stubs[at - own.len()])
        };
        let of = own.get(at).copied().unwrap_or(u32::MAX);
        if of != u32::MAX {
            fills_apart(data, of, &mut decl);
        }
        at += 1;
        let mut def_fn = |n: u32| {
            let program = n < data.definitions() && data.def(n).is_program_record();
            let n = if program {
                own_record(data, source, of, n).unwrap_or(n)
            } else {
                n
            };
            if let Some(&l) = local.get(&n) {
                return l;
            }
            let next = (own.len() + stubs.len()) as u32;
            *stub_of.entry(n).or_insert_with(|| {
                stubs.push(n);
                next
            })
        };
        let mut type_fn = |t: u16| {
            *type_of.entry(t).or_insert_with(|| {
                type_keys.push(keys.ty(t));
                BASE_TYPES + (type_keys.len() - 1) as u16
            })
        };
        map_definition(
            &mut decl,
            &mut decl_body,
            &mut Numbers {
                def: &mut def_fn,
                db_type: &mut type_fn,
                rows: Some(&rows),
            },
        );
        // With the first declaration: a file that declares nothing has no body to hold one.
        if at == 1 && !own.is_empty() {
            for d in 0..data.definitions() {
                let def = data.def(d);
                let def_body = data.body(d);
                if def.source == source
                    && def.def_type() == crate::data::DefType::Vector
                    && let Type::Vector(elm, _) = def.returned().base()
                {
                    let mut tp = (**elm).clone();
                    map_type(
                        &mut tp,
                        &mut Numbers {
                            def: &mut def_fn,
                            db_type: &mut type_fn,
                            rows: None,
                        },
                    );
                    if !vectors.contains(&tp) {
                        vectors.push(tp);
                    }
                }
                // A template's body travels, and its rows are looked up where it is placed; one
                // typed by a variable gets its row with the instance.
                if def.source == source
                    && matches!(
                        def.def_type(),
                        crate::data::DefType::Function | crate::data::DefType::Generic
                    )
                {
                    for v in 0..def_body.variables.count() {
                        let mut tp = def_body.variables.tp(v).base().clone();
                        if !crate::typedef::is_keyed(&tp) || data.mentions_type_var(&tp) {
                            continue;
                        }
                        map_type(
                            &mut tp,
                            &mut Numbers {
                                def: &mut def_fn,
                                db_type: &mut type_fn,
                                rows: None,
                            },
                        );
                        if !keyed.contains(&tp) {
                            keyed.push(tp);
                        }
                    }
                }
            }
        }
        if at <= own.len() {
            decl.source = HEADER_SOURCE;
            let mut mine = shared_of.remove(&(at as u32 - 1)).unwrap_or_default();
            mine.sort_by(|a, b| a.0.cmp(b.0));
            for (attr, tp) in mine {
                let mut tp = tp.clone();
                map_type(
                    &mut tp,
                    &mut Numbers {
                        def: &mut def_fn,
                        db_type: &mut type_fn,
                        rows: None,
                    },
                );
                shared.push((at as u32 - 1, attr.clone(), tp));
            }
        }
        defs.push(decl);
        def_bodies.push(decl_body);
    }
    let (source_len, source_hash) = file_of(data, source)
        .and_then(|f| {
            data.read_files
                .get(f)
                .copied()
                .or_else(|| crate::lexer::file_stamp(f))
        })
        .unwrap_or_default();
    let mut header = Data::new();
    header.definitions = defs;
    header.bodies = def_bodies;
    header.set_source_labels([(HEADER_SOURCE, keys.files.of(data, source))]);
    Header {
        data: header,
        own: own.len() as u32,
        type_keys,
        source_len,
        source_hash,
        file_name: file_of(data, source).map_or_else(String::new, |f| {
            let roots =
                crate::source_name::program_roots().unwrap_or_else(|| data.source_roots(None));
            crate::source_name::name(f, &roots)
        }),
        build: crate::cache::header_signature(),
        components: file_of(data, source).map_or(0, components_of_file),
        uses: uses_of(data, source),
        reaches: reaches_of(data, source),
        imports: imports_of(data, source),
        aliases: aliases_of(data, source),
        package: file_of(data, source).is_some_and(|f| data.file_shares_package(f)),
        width32: data.width32_source(source),
        api: api_stamp(cx, &keys, source),
        bodied: bodied_of(data, &own),
        value_structs: value_structs_of(data, &own),
        holders: holders_of(data, &own),
        writes: written_params(data, &own),
        calls: calls_of(data, &own, &keys),
        mentions: mentions_of(data, &own),
        returns: return_classes(data, &own),
        declared: declared_of(data, &own),
        swept: swept_of(data, &own),
        params: param_facts(cx, &own),
        facts: facts_of_file(cx, &own, &local),
        never_mints: never_mints_of(data, &own),
        loads: own.iter().any(|&d| calls_a_store_load(data, d)),
        shared,
        fills: fills_of(data, source, &local),
        vectors,
        keyed,
        closure_params: closure_params_of(data, &own),
        buffers: buffers_of(data, &own),
    }
}

/// The carried body facts of the file's functions (`scopes::placed_facts`), each `#<def>` in
/// an answer renumbered to the header's own numbering; an answer naming a definition the
/// header does not hold is dropped, which is the absent answer.
fn facts_of_file(
    cx: &mut crate::scopes::FactCx,
    own: &[u32],
    local: &HashMap<u32, u32>,
) -> Vec<(u32, String, String)> {
    let mut out = Vec::new();
    for (i, &d) in own.iter().enumerate() {
        if !cx.data.has_loft_body(d) {
            continue;
        }
        for (n, a) in crate::scopes::facts_of(cx, d) {
            if let Some(a) = renumber_defs(&a, |d| local.get(&d).copied()) {
                out.push((i as u32, n, a));
            }
        }
    }
    out
}

/// The file's functions that mint no store (`use_analysis::never_mints`), by header number.
fn never_mints_of(data: &Data, own: &[u32]) -> Vec<u32> {
    own.iter()
        .enumerate()
        .filter(|&(_, &d)| data.has_loft_body(d) && crate::use_analysis::never_mints(data, d))
        .map(|(i, _)| i as u32)
        .collect()
}

/// The stub a header holds for outside definition `d`: its key, and what makes a tuple or a
/// nullable record the reader mints again (its fields, its record).
fn header_stub(data: &Data, keys: &Keys, d: u32) -> Declared {
    let (mut s, s_body) = stub(data, keys, d);
    let def = data.def(d);
    if def.is_instance() {
        let template = instance_template(data, d);
        if template != u32::MAX {
            s.parent = template;
            for a in def.attributes.iter().filter(|a| !a.hidden) {
                s.attr_names.insert(a.name.clone(), s.attributes.len());
                s.attributes.push(a.clone());
            }
        }
    } else if def.name.starts_with("__tuple<") {
        s.attributes.clone_from(&def.attributes);
        s.attr_names.clone_from(&def.attr_names);
    } else if let Some(inner) = def
        .name
        .strip_prefix("__nullable<")
        .and_then(|n| n.strip_suffix('>'))
    {
        let st = data.source_nr(def.source, inner);
        if st != u32::MAX {
            s.returned = Type::Reference(st, crate::data::Deps::none());
        }
    } else if let [field] = &def.attributes[..]
        && let Type::Vector(elm, _) = field.typedef.base()
        && def.name == data.vector_wrapper_name(elm)
    {
        // A body that travels (`Data::body_travels`) names the wrapper of each vector it
        // holds; a reader that places the file has parsed none of them.
        s.returned = field.typedef.clone();
    }
    (s, s_body)
}

/// [`Header::shared`] before its types are mapped: each shared vector capture of a closure
/// record of the file, by the record's place among the file's declarations (`local`).
fn shared_by_place<'a>(
    data: &'a Data,
    local: &HashMap<u32, u32>,
) -> HashMap<u32, Vec<(&'a String, &'a Type)>> {
    let mut out: HashMap<u32, Vec<(&String, &Type)>> = HashMap::new();
    for ((rec, attr), tp) in &data.closure_shared_vectors {
        if let Some(&l) = local.get(rec) {
            out.entry(l).or_default().push((attr, tp));
        }
    }
    out
}

/// [`Header::fills`]: the closures of file `source` among the program's (`Data::field_fills`).
fn fills_of(
    data: &Data,
    source: u16,
    local: &HashMap<u32, u32>,
) -> Vec<(u32, u32, u32, String, String)> {
    (data.field_fills.iter())
        .filter(|f| data.def(f.lambda).source == source)
        .filter_map(|f| {
            let (lambda, own) = (*local.get(&f.lambda)?, *local.get(&f.own)?);
            let frame = local.get(&f.frame).copied().unwrap_or(u32::MAX);
            Some((lambda, own, frame, f.host.clone(), f.field.clone()))
        })
        .collect()
}

/// Closure `d` of file `source` has a record of its own, and is built as `record`, a record of
/// the program: a header names the closure's own.
fn own_record(data: &Data, source: u16, d: u32, record: u32) -> Option<u32> {
    (data.field_fills.iter())
        .filter(|f| f.record == record && data.def(f.lambda).source == source)
        .max_by_key(|f| f.lambda == d)
        .map(|f| f.own)
}

/// What a header says of definition `d` where a closure written into a function field is part of
/// it: the field of a record of the program holds no closure yet, since each program that places
/// the file adds them up (`Parser::settle_field_fills`), and a slot of a closure's own record is
/// owned or borrowed as the scope pass marked the slot it is built as.
fn fills_apart(data: &Data, d: u32, decl: &mut Definition) {
    for a in &mut decl.attributes {
        let lambda = a.assigned_lambda_d_nr;
        if lambda < data.definitions() && data.def(lambda).is_program_record() {
            a.assigned_lambda_d_nr = u32::MAX;
        }
    }
    for f in data
        .field_fills
        .iter()
        .filter(|f| f.own == d && f.record != d)
    {
        for (slot, at) in &f.slots {
            let (Some(&i), at) = (decl.attr_names.get(slot), data.attr(f.record, at)) else {
                continue;
            };
            if at != usize::MAX
                && (data.attr_type(f.record, at).deps_ref()).is_some_and(Deps::is_borrowed_share)
            {
                let slot = &mut decl.attributes[i].typedef;
                *slot = slot.with_deps(&Deps::borrowed_share_sentinel());
            }
        }
    }
}

/// Does `d`'s body call a store loader?  A placed function answers from its header.
fn calls_a_store_load(data: &Data, d: u32) -> bool {
    data.body(d).code.any_node(
        &mut |v| matches!(v, Value::Call(c, _) if crate::upgrade_names::is_loader(data.def(*c))),
    )
}

/// A fact's answer with every definition it names (`#<nr>`, `scopes::placed_facts`) renumbered
/// by `to`: the program's numbers to the header's own on writing, and back on placing.  `None`
/// when one names a definition `to` has no number for — a fact that names another file's
/// definition is not carried, and its absent answer holds.
fn renumber_defs(answer: &str, to: impl Fn(u32) -> Option<u32>) -> Option<String> {
    if !answer.contains('#') {
        return Some(answer.to_string());
    }
    let mut out = String::with_capacity(answer.len());
    let mut rest = answer;
    while let Some(at) = rest.find('#') {
        out.push_str(&rest[..=at]);
        rest = &rest[at + 1..];
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        let d: u32 = rest[..end].parse().ok()?;
        out.push_str(&to(d)?.to_string());
        rest = &rest[end..];
    }
    out.push_str(rest);
    Some(out)
}

/// A method is a member of its receiver's type (`Data::add_fn`): a struct of the file's own
/// carries its members in the header, but a method on a type of another file — a built-in
/// (`fn fi(self: integer)`) or another file's struct — adds its member to a definition the
/// header names only by key.  Each placed method whose receiver lacks the member gets it here
/// — a generic one included, whose template is the member (`g.take(2)` on an `iterator<T>`) —
/// the dense receiver's method taking the slot where both nullabilities are declared, as the
/// parse gives it.
#[cfg(feature = "mmap")]
fn adopt_methods(data: &mut Data, lexer: &mut crate::lexer::Lexer, placed: &[u32]) {
    for &d in placed {
        let def = data.def(d);
        if !matches!(
            def.def_type,
            crate::data::DefType::Function | crate::data::DefType::Generic
        ) || def.attributes.first().is_none_or(|a| a.name != "self")
        {
            continue;
        }
        let Some(name) = Data::split_key(def.name()).map(|k| k.rest.to_string()) else {
            continue;
        };
        // `@FR-G-Gen-Scope` — what a bound asks of a type variable is a stub, no member of it: a
        // variable is the record without fields (`Data::is_type_var_placeholder`), also where a
        // second file's functions share it.
        if Data::is_bound_stub_name(def.name()) {
            continue;
        }
        // A method of a lone job's member type is adopted once [`bind_late`] has bound it.
        if holds_late(&def.attributes[0].typedef) {
            continue;
        }
        let type_nr = data.referent_def_nr(&def.attributes[0].typedef);
        if type_nr == u32::MAX || data.def(type_nr).source == def.source {
            continue;
        }
        let dense = !def.attributes[0].typedef.link_nullable();
        let at = data.attr(type_nr, &name);
        if at == usize::MAX {
            let a_nr = data.add_attribute(lexer, type_nr, &name, Type::Routine(d));
            data.definitions[type_nr as usize].attributes[a_nr].mutable = false;
            data.definitions[type_nr as usize].attributes[a_nr].constant = true;
        } else if dense
            && matches!(data.def(type_nr).attributes[at].typedef.base(), Type::Routine(o)
                if data.def(*o).attributes.first().is_some_and(|a| a.typedef.link_nullable()))
        {
            data.definitions[type_nr as usize].attributes[at].typedef = Type::Routine(d);
        }
    }
}

/// What a placed file's bodies do, which a caller asks and a declaration cannot answer: which
/// functions have loft code (`Data::has_loft_body`) and which parameters each writes through
/// (`use_analysis::callee_written_params`).  `placed` maps a header's place to its definition.
#[cfg(feature = "mmap")]
fn note_bodies(data: &mut Data, header: &Header, placed: &[u32]) {
    let finals: Vec<u32> = placed
        .iter()
        .copied()
        .filter(|&d| data.is_generic_template(d) && *data.body(d).code() != Value::Null)
        .collect();
    data.final_templates.extend(finals);
    // Any other travelling body is compiled in its own unit: it leaves the declaration, so this
    // program sees a declaration only, and waits for the caller that copies it.  It is the
    // parse's body (`declaration_of`): the copy still needs the scope pass, which a decoded
    // table says has run.  `read_values_again` reads it with every number bound.
    for &d in placed {
        if (data.body_travels(d) || data.is_plain_default_fn(d) || data.def(d).is_link_place())
            && !data.is_generic_template(d)
            && *data.body(d).code() != Value::Null
        {
            let def = &mut data.definitions[d as usize];
            let def_body = &mut data.bodies[d as usize];
            let code = std::mem::replace(&mut def_body.code, Value::Null);
            let mut vars = std::mem::replace(
                &mut def_body.variables,
                crate::variables::Function::new(&def.name, ""),
            );
            vars.done = false;
            data.bodies_elsewhere.insert(d, (code, vars));
        }
    }
    // A lambda's instance stays a function of this program, its scope pass still to run.
    for &d in placed {
        if lambda_instance(data, d) {
            data.bodies[d as usize].variables.done = false;
        }
    }
    data.bodied_elsewhere
        .extend(header.bodied.iter().map(|&i| placed[i as usize]));
    data.value_structs
        .extend(header.value_structs.iter().map(|&i| placed[i as usize]));
    for (lambda, own, frame, host, field) in &header.fills {
        data.placed_fills.push(crate::data::FieldFill {
            host: host.clone(),
            field: field.clone(),
            lambda: placed[*lambda as usize],
            own: placed[*own as usize],
            record: u32::MAX,
            frame: placed.get(*frame as usize).copied().unwrap_or(u32::MAX),
            slots: Vec::new(),
        });
    }
    for &i in &header.holders {
        data.mark_bound_holder(placed[i as usize]);
    }
    for &d in placed {
        let source = data.def(d).source;
        data.placed_sources.insert(source);
    }
    for (i, w) in &header.writes {
        data.written_elsewhere
            .insert(placed[*i as usize], w.iter().copied().collect());
    }
    for (i, _, c) in &header.calls {
        data.calls_elsewhere.insert(placed[*i as usize], c.clone());
    }
    for &(i, k, b, dl) in &header.returns {
        data.returns_elsewhere
            .insert(placed[i as usize], (k, b, dl));
    }
    for &(i, n) in &header.declared {
        data.declared_attrs.insert(placed[i as usize], n);
    }
    for (i, borrows) in &header.swept {
        data.swept_borrows
            .insert(placed[*i as usize], borrows.clone());
    }
    for (i, kind, ps) in &header.params {
        data.params_elsewhere
            .insert((placed[*i as usize], *kind), ps.iter().copied().collect());
    }
    data.never_mints_elsewhere
        .extend(header.never_mints.iter().map(|&i| placed[i as usize]));
    for (i, name, answer) in &header.facts {
        if let Some(answer) = renumber_defs(answer, |d| placed.get(d as usize).copied()) {
            let late = (name == crate::scopes::FACT_LATE_TEXT)
                .then(|| crate::data::LateText::decode(&answer))
                .flatten();
            put_fact(data, placed[*i as usize], name, answer);
            if let Some(late) = late {
                data.withhold_late_text(placed[*i as usize], late);
            }
        }
    }
    for &(i, p, bits) in &header.closure_params {
        data.closure_params_elsewhere
            .insert((placed[i as usize], p), bits);
    }
    for &(i, bits) in &header.buffers {
        data.buffers_elsewhere.insert(placed[i as usize], bits);
    }
}

/// [`Header::buffers`]: the function answers the live store its caller hands as its hidden
/// buffer on every exit (`live_buffer::answers_live_buffer`).
pub const BUFFER_LIVE: u8 = 1;
/// [`Header::buffers`]: the function answers its live buffer or null on every exit.
pub const BUFFER_LIVE_OR_NULL: u8 = 2;

/// What function `d`, placed from its header, answers its caller, as the one number the IR image
/// holds for it (`own::pack_answer` of `lib/loft_ir`): [`Header::returns`],
/// [`Header::never_mints`] and [`Header::buffers`].  0 for a function that is not placed.
#[must_use]
pub fn pack_answer(data: &Data, d: u32) -> i64 {
    let Some(&(kind, base, delivery)) = data.returns_elsewhere.get(&d) else {
        return 0;
    };
    let mints = i64::from(data.never_mints_elsewhere.contains(&d));
    let buffers = data.buffers_elsewhere.get(&d).copied().unwrap_or(0);
    1 + i64::from(kind)
        + 4 * i64::from(delivery)
        + 16 * mints
        + 32 * i64::from(buffers)
        + 128 * i64::from(base)
}

/// Every [`Header::params`] fact of the functions placed from a header as the IR image holds
/// them (`param_walk::pack_param` of the port): one number per parameter and kind, sorted.
#[must_use]
pub fn pack_params(data: &Data) -> Vec<i64> {
    let mut out: Vec<i64> = data
        .params_elsewhere
        .iter()
        .flat_map(|(&(d, kind), ps)| {
            ps.iter()
                .map(move |&p| (i64::from(d) * 4 + i64::from(kind)) * 65536 + i64::from(p))
        })
        .collect();
    out.sort_unstable();
    out
}

/// The name [`pack_facts`] gives the parameters a function writes (`Data::written_elsewhere`).
const WRITES: &str = "writes";

/// The name [`pack_facts`] gives what a function's body does with its closure parameters
/// (`Data::closure_params_elsewhere`), `<parameter>:<bits>` for each that has any.
const CLOSURE_PARAMS: &str = "closure_params";

/// Every [`Header::facts`] answer of the functions placed from a header as the IR image holds
/// them (`own::placed_fact` of the port): by definition number, one `<name> <answer>` line per
/// fact in the order of the names, an answer of the body as parsed under its `@p` name, the
/// parameters it writes ([`Header::writes`]) under [`WRITES`] and those that can carry a closure
/// ([`Header::closure_params`]) under [`CLOSURE_PARAMS`].
#[must_use]
pub fn pack_facts(data: &Data) -> Vec<String> {
    let mut lines: Vec<(u32, String)> = data
        .facts_elsewhere
        .iter()
        .map(|((d, name), answer)| (*d, format!("{name} {answer}\n")))
        .chain(
            data.parsed_facts_elsewhere
                .iter()
                .map(|((d, name), answer)| {
                    let answer = answer
                        .as_ref()
                        .map_or_else(|| "-".to_string(), |a| format!("={a}"));
                    (*d, format!("{name}{} {answer}\n", crate::scopes::PARSED))
                }),
        )
        .collect();
    lines.extend(data.written_elsewhere.iter().map(|(d, ps)| {
        let mut ps: Vec<u16> = ps.iter().copied().collect();
        ps.sort_unstable();
        let ps: Vec<String> = ps.iter().map(u16::to_string).collect();
        (*d, format!("{WRITES} {}\n", ps.join(" ")))
    }));
    let mut closures: std::collections::BTreeMap<u32, Vec<(u16, u8)>> =
        std::collections::BTreeMap::new();
    for (&(d, p), &bits) in &data.closure_params_elsewhere {
        closures.entry(d).or_default().push((p, bits));
    }
    lines.extend(closures.into_iter().map(|(d, mut ps)| {
        ps.sort_unstable();
        let ps: Vec<String> = ps.iter().map(|(p, bits)| format!("{p}:{bits}")).collect();
        (d, format!("{CLOSURE_PARAMS} {}\n", ps.join(" ")))
    }));
    lines.sort_unstable();
    let mut out: Vec<String> = Vec::new();
    for (d, line) in lines {
        out.resize(out.len().max(d as usize + 1), String::new());
        out[d as usize].push_str(&line);
    }
    out
}

/// Record in `data` the facts of function `d` as [`pack_facts`] wrote them.
pub fn unpack_facts(data: &mut Data, d: u32, lines: &str) {
    for line in lines.lines() {
        let (name, answer) = line.split_once(' ').unwrap_or((line, ""));
        if name == WRITES {
            data.written_elsewhere.insert(
                d,
                answer.split(' ').filter_map(|p| p.parse().ok()).collect(),
            );
            continue;
        }
        if name == CLOSURE_PARAMS {
            for (p, bits) in answer.split(' ').filter_map(|w| w.split_once(':')) {
                if let (Ok(p), Ok(bits)) = (p.parse(), bits.parse()) {
                    data.closure_params_elsewhere.insert((d, p), bits);
                }
            }
            continue;
        }
        put_fact(data, d, name, answer.to_string());
    }
}

/// Record that placed function `d` answers `answer` for the fact `name` writes.
fn put_fact(data: &mut Data, d: u32, name: &str, answer: String) {
    let (base, parsed) = match name.strip_suffix(crate::scopes::PARSED) {
        Some(base) => (base, true),
        None => (name, false),
    };
    let Some(fact) = crate::scopes::fact_name(base) else {
        return;
    };
    if parsed {
        let answer = answer.strip_prefix('=').map(str::to_string);
        data.parsed_facts_elsewhere.insert((d, fact), answer);
    } else {
        data.facts_elsewhere.insert((d, fact), answer);
    }
}

/// Record in `data` one fact [`pack_params`] packed.
pub fn unpack_param(data: &mut Data, packed: i64) {
    let place = packed / 65536;
    let (Ok(d), kind) = (u32::try_from(place / 4), (place % 4) as u8) else {
        return;
    };
    data.params_elsewhere
        .entry((d, kind))
        .or_default()
        .insert((packed % 65536) as u16);
}

/// Record in `data` what [`pack_answer`] packed for `d`; 0 records nothing.
pub fn unpack_answer(data: &mut Data, d: u32, packed: u32) {
    let Some(v) = packed.checked_sub(1) else {
        return;
    };
    data.returns_elsewhere
        .insert(d, ((v % 4) as u8, (v / 128) as u16, (v / 4 % 4) as u8));
    if v / 16 % 2 == 1 {
        data.never_mints_elsewhere.insert(d);
    }
    let buffers = (v / 32 % 4) as u8;
    if buffers != 0 {
        data.buffers_elsewhere.insert(d, buffers);
    }
}

/// [`Header::buffers`]: by place among the file's declarations, what each loft function with a
/// hidden return buffer answers.
fn buffers_of(data: &Data, own: &[u32]) -> Vec<(u32, u8)> {
    own.iter()
        .enumerate()
        .filter(|&(_, &d)| {
            data.has_loft_body(d) && data.def(d).hidden_return_buffer_attr().is_some()
        })
        .filter_map(|(i, &d)| {
            let mut bits = 0;
            if crate::live_buffer::answers_live_buffer(data, d, &mut Vec::new()) {
                bits |= BUFFER_LIVE;
            }
            if crate::live_buffer::answers_live_buffer_or_null(data, d) {
                bits |= BUFFER_LIVE_OR_NULL;
            }
            (bits != 0).then_some((i as u32, bits))
        })
        .collect()
}

/// [`Header::closure_params`]: by place among the file's declarations, each loft function's
/// parameters that can carry a closure, with what its body does with them.
fn closure_params_of(data: &Data, own: &[u32]) -> Vec<(u32, u16, u8)> {
    own.iter()
        .enumerate()
        .filter(|&(_, &d)| data.has_loft_body(d))
        .flat_map(|(i, &d)| {
            crate::scopes::closure_param_facts(data, d)
                .into_iter()
                .map(move |(p, bits)| (i as u32, p, bits))
        })
        .collect()
}

/// [`Header::holders`]: by place among the file's declarations, each bound holder.
fn holders_of(data: &Data, own: &[u32]) -> Vec<u32> {
    own.iter()
        .enumerate()
        .filter(|&(_, &d)| data.def(d).bound_holder)
        .map(|(i, _)| i as u32)
        .collect()
}

/// [`Header::value_structs`]: by place among the file's declarations, each `value struct`.
fn value_structs_of(data: &Data, own: &[u32]) -> Vec<u32> {
    own.iter()
        .enumerate()
        .filter(|&(_, &d)| data.is_value_struct(d))
        .map(|(i, _)| i as u32)
        .collect()
}

/// [`Header::bodied`]: by place among the file's declarations, each function with a loft body.
fn bodied_of(data: &Data, own: &[u32]) -> Vec<u32> {
    own.iter()
        .enumerate()
        .filter(|&(_, &d)| data.has_loft_body(d) && !lambda_instance(data, d))
        .map(|(i, _)| i as u32)
        .collect()
}

/// Is `d` a lambda of a generic's instance: its body is in the header, and each program that
/// places the file compiles it (`Data::body_carried`)?
fn lambda_instance(data: &Data, d: u32) -> bool {
    data.def(d).synthetic() == Some("lambda_instance")
}

/// One loft function's parameter facts of every kind (`data::PARAMS_REASSIGNS`, …): the
/// parameters each answers, in order.  What [`Header::params`] holds and the API stamp reads.
///
/// The pass keeps one walk per kind ([`crate::scopes::FactCx::param_walks`]): every answer a
/// walk gives is final, inside a call cycle too, so each function's body is walked once a pass.
fn params_of(cx: &mut crate::scopes::FactCx, d: u32) -> [Vec<u16>; 3] {
    let data = cx.data;
    let flags = |v: Vec<bool>| -> Vec<u16> {
        v.iter()
            .enumerate()
            .filter(|(_, w)| **w)
            .map(|(p, _)| p as u16)
            .collect()
    };
    let [reassigns, rebinds, whole] = &mut cx.param_walks;
    [
        flags(crate::parser::callee_param_reassigns(d, data, reassigns)),
        flags(crate::parser::callee_param_rebinds_owned(d, data, rebinds)),
        flags(crate::parser::callee_param_whole_writes(d, data, whole)),
    ]
}

/// Every body fact a header carries for loft function `d`, as one text: what the API stamp
/// folds in, so the stamp moves exactly when a fact a caller reads moves.  A fact added to the
/// header is added here.
fn body_facts(cx: &mut crate::scopes::FactCx, d: u32) -> String {
    let data = cx.data;
    let mut w: Vec<u16> = crate::use_analysis::callee_written_params(
        data,
        d,
        &mut crate::fxhash::FxHashMap::default(),
        &mut Vec::new(),
    )
    .into_iter()
    .collect();
    w.sort_unstable();
    let returns = (
        crate::use_analysis::own_code(crate::use_analysis::return_ownership(data, d)),
        crate::use_analysis::delivery_code(crate::use_analysis::heap_return_delivery(data, d)),
    );
    let buffers = if data.def(d).hidden_return_buffer_attr().is_some() {
        (
            crate::live_buffer::answers_live_buffer(data, d, &mut Vec::new()),
            crate::live_buffer::answers_live_buffer_or_null(data, d),
        )
    } else {
        (false, false)
    };
    format!(
        "writes {w:?} returns {returns:?} params {:?} never_mints {} buffers {buffers:?} closures {:?}",
        params_of(cx, d),
        crate::use_analysis::never_mints(data, d),
        crate::scopes::closure_param_facts(data, d),
    )
}

/// [`Header::params`]: by place among the file's declarations.
fn param_facts(cx: &mut crate::scopes::FactCx, own: &[u32]) -> Vec<(u32, u8, Vec<u16>)> {
    let data = cx.data;
    let mut out = Vec::new();
    for (i, &d) in own.iter().enumerate() {
        if !data.has_loft_body(d) {
            continue;
        }
        for (kind, ps) in params_of(cx, d).into_iter().enumerate() {
            if !ps.is_empty() {
                out.push((i as u32, kind as u8, ps));
            }
        }
    }
    out
}

/// [`Header::returns`]: by place among the file's declarations, each loft function's return
/// class and delivery.
fn return_classes(data: &Data, own: &[u32]) -> Vec<(u32, u8, u16, u8)> {
    own.iter()
        .enumerate()
        .filter(|&(_, &d)| data.has_loft_body(d))
        .map(|(i, &d)| {
            let (k, b) =
                crate::use_analysis::own_code(crate::use_analysis::return_ownership(data, d));
            let dl = crate::use_analysis::delivery_code(crate::use_analysis::heap_return_delivery(
                data, d,
            ));
            (i as u32, k, b, dl)
        })
        .collect()
}

/// [`Header::declared`]: by place among the file's declarations, each function whose body
/// added parameters, and how many it had before.
fn declared_of(data: &Data, own: &[u32]) -> Vec<(u32, u16)> {
    own.iter()
        .enumerate()
        .filter_map(|(i, d)| {
            let n = *data.declared_attrs.get(d)?;
            (usize::from(n) < data.def(*d).attributes().len())
                .then_some((u32::try_from(i).ok()?, n))
        })
        .collect()
}

/// [`Header::swept`]: by place among the file's declarations.
fn swept_of(data: &Data, own: &[u32]) -> Vec<(u32, Vec<u16>)> {
    own.iter()
        .enumerate()
        .filter_map(|(i, d)| {
            let swept = data.swept_borrows.get(d)?;
            (*swept != data.def(*d).returned().depend())
                .then(|| Some((u32::try_from(i).ok()?, swept.clone())))?
        })
        .collect()
}

/// @PLN249 B18 — the walk marks of a file's own functions ([`Header::mentions`]), by their
/// place among them.
fn mentions_of(data: &Data, own: &[u32]) -> Vec<(u32, u32, u32, Vec<String>)> {
    own.iter()
        .enumerate()
        .filter_map(|(i, d)| {
            let (line, pos, names) = data.walk_marks.get(d)?;
            Some((u32::try_from(i).ok()?, *line, *pos, names.clone()))
        })
        .collect()
}

/// [`Header::calls`]: by place among the file's declarations, the functions each loft
/// function calls but its operators, by key.  A key holding a space could not be read back; no key does
/// ([`Keys::def`]), and a function whose callee would is left without the line, which reads
/// as no edges.
fn calls_of(data: &Data, own: &[u32], keys: &Keys) -> Vec<(u32, String, Vec<String>)> {
    let mut out = Vec::new();
    for (i, &d) in own.iter().enumerate() {
        if !data.has_loft_body(d) {
            continue;
        }
        let mut callees: Vec<u32> = Vec::new();
        written_callees(data, d, d, (&mut Vec::new(), &mut Vec::new()), &mut callees);
        // An operator has no body, so no edges past it: it is left out.
        let named: Vec<String> = callees
            .iter()
            .filter(|&&c| !data.def(c).is_operator())
            .map(|&c| keys.def(c))
            .collect();
        let key = keys.def(d);
        if !named.is_empty()
            && !named
                .iter()
                .chain([&key])
                .any(|k| k.contains(char::is_whitespace))
        {
            out.push((i as u32, key, named));
        }
    }
    out
}

/// The functions the body of `of`, `d` or a twin of it, calls as `d` was written: a twin
/// `d`'s body was moved into (`f@hs`, `R-HostStore`'s split) is read in place, and a call of a
/// twin of another function, or back to `d` or to a twin still being read (`open`; `read` are
/// all those met), is one of the function it is a twin of.  A twin is no declaration of the
/// file and has no line of its own, so an edge to it would end there and hide the call cycle
/// through it.
fn written_callees(
    data: &Data,
    d: u32,
    of: u32,
    (open, read): (&mut Vec<u32>, &mut Vec<u32>),
    out: &mut Vec<u32>,
) {
    data.body(of).code().walk(&mut |v| {
        let Value::Call(c, _) = v else { return };
        let origin = data.twins.origin_of(*c);
        if origin == d && *c != d && !open.contains(c) {
            if !read.contains(c) {
                read.push(*c);
                open.push(*c);
                written_callees(data, d, *c, (&mut *open, &mut *read), out);
                open.pop();
            }
        } else if !out.contains(&origin) {
            out.push(origin);
        }
    });
}

/// [`Header::writes`]: by place among the file's declarations, each loft function's written
/// parameters, in order.
fn written_params(data: &Data, own: &[u32]) -> Vec<(u32, Vec<u16>)> {
    let mut memo = crate::fxhash::FxHashMap::default();
    let mut out = Vec::new();
    for (i, &d) in own.iter().enumerate() {
        if !data.has_loft_body(d) {
            continue;
        }
        let mut w: Vec<u16> =
            crate::use_analysis::callee_written_params(data, d, &mut memo, &mut Vec::new())
                .into_iter()
                .collect();
        if !w.is_empty() {
            w.sort_unstable();
            out.push((i as u32, w));
        }
    }
    out
}

/// The libraries file `source` uses, each by its label and the file it was read from.
fn uses_of(data: &Data, source: u16) -> Vec<(String, String)> {
    data.uses_of(source)
        .into_iter()
        .filter_map(|lib| {
            let file = file_of(data, lib)?;
            Some((
                data.source_label(lib),
                crate::file_access::plain_canonical_str(file),
            ))
        })
        .collect()
}

/// The functions `v` names: each one it calls, and each one it takes as a value (`FnRef`), whose
/// file a later call through that value reaches.  The walk is total
/// ([`Value::for_each_child`]); a call through a function value names nothing new, because the
/// value was named where it was made.
fn static_callees(v: &Value, out: &mut Vec<u32>) {
    let v = v.unspan();
    match v {
        Value::Call(d, _) => out.push(*d),
        Value::FnRef(d, _, _) if *d >= 0 => out.push(*d as u32),
        _ => {}
    }
    v.for_each_child(&mut |c| static_callees(c, out));
}

/// The files whose functions the bodies of file `source` call, or whose types it names from an
/// importer, without the file using them ([`Header::reaches`]), by label and file.
fn reaches_of(data: &Data, source: u16) -> Vec<(String, String)> {
    let used = data.uses_of(source);
    let mut sources: Vec<u16> = (0..data.definitions())
        .filter(|&d| data.def(d).source == source)
        .flat_map(|d| {
            let mut out = Vec::new();
            static_callees(data.body(d).code(), &mut out);
            out
        })
        .chain(data.importer_types_of(source))
        .map(|c| data.def(c).source)
        .filter(|&s| {
            s != source
                && s != crate::data::STD_SOURCE
                && s != crate::data::MAIN_SOURCE
                && !used.contains(&s)
        })
        .collect();
    sources.sort_unstable();
    sources.dedup();
    sources
        .into_iter()
        .filter_map(|lib| {
            let file = file_of(data, lib)?;
            Some((
                data.source_label(lib),
                crate::file_access::plain_canonical_str(file),
            ))
        })
        .collect()
}

/// The `use` imports applied into file `source`: the label of the file each names, the name
/// (all when `None`) and whether it is re-exported.
fn imports_of(data: &Data, source: u16) -> Vec<(String, Option<(String, String)>, bool)> {
    data.applied_imports()
        .iter()
        .filter(|a| a.into_source == source)
        .map(|a| (data.source_label(a.lib_source), a.name.clone(), a.public))
        .collect()
}

/// The qualifiers the uses of file `source` bind, where one is not its library's label.
fn aliases_of(data: &Data, source: u16) -> Vec<(String, String)> {
    data.qualifiers_of(source)
        .into_iter()
        .map(|(q, lib)| (q, data.source_label(lib)))
        .filter(|(q, label)| q != label)
        .collect()
}

/// What the stamp holds of a fact's `answer`.  A `par_write` answer is a verdict per key
/// (`W`, `n`, `w<i>`, `c<i>`) with a witness chain: one call path that shows the write, the
/// first the walk met, which depends on what else the build holds.  A caller that compiles
/// reads only the verdict; one the verdict refuses keeps no state and reads the header again
/// on its next build.  So the stamp holds the keys, and a body edit that keeps the verdict
/// leaves the users alone.
fn stamped_answer(name: &str, answer: String) -> String {
    if name.strip_suffix(crate::scopes::PARSED).unwrap_or(name) != crate::scopes::FACT_PAR_WRITE {
        return answer;
    }
    answer
        .split('\u{1e}')
        .map(|e| e.split_once('\u{1f}').map_or(e, |(key, _)| key))
        .collect::<Vec<_>>()
        .join(" ")
}

/// @PLN249 B10 — a stamp of what file `source` shows other files: the declarations another
/// file can reach (`pub`, a name-only type a `pub` signature names, what such a definition
/// holds; every declaration of a `#package` file), each with what a caller reads of it (its
/// hidden parameters, a constant's value, whether its body is loft code), and the names its
/// `pub use` passes on.  A body,
/// a private declaration, a line number and the file's own numbering are not in it, so an
/// edit to any of them leaves the files that use this one as they were: only an edit that
/// moves this stamp compiles them again.
#[must_use]
#[expect(
    clippy::too_many_lines,
    reason = "each fact of a declaration's public face folds into the one stamp, in order"
)]
pub(crate) fn api_stamp(cx: &mut crate::scopes::FactCx, keys: &Keys, source: u16) -> u64 {
    let data = cx.data;
    use std::collections::BTreeSet;
    use std::hash::{Hash, Hasher};
    let package = file_of(data, source).is_some_and(|f| data.file_shares_package(f));
    let shown = |d: u32| {
        let def = data.def(d);
        data.passes_on(d)
            || (def.parent < data.definitions() && def.parent != d && data.passes_on(def.parent))
    };
    let decls: Vec<(String, Declared)> = own_of(data, source)
        .into_iter()
        .filter(|&d| package || shown(d))
        .map(|d| {
            // Every fact of the body a caller reads moves the stamp: whether it is loft code
            // (`Data::has_loft_body`) and each fact its header carries for it
            // ([`body_facts`]), so a body edit that changes what a caller compiles to
            // rebuilds the caller, and one that does not leaves it.
            let body = if data.has_loft_body(d) {
                format!(
                    " bodied {} facts {:?}",
                    body_facts(cx, d),
                    crate::scopes::facts_of(cx, d)
                        .into_iter()
                        .map(|(name, answer)| {
                            let answer = stamped_answer(&name, answer);
                            (name, answer)
                        })
                        .collect::<Vec<_>>()
                )
            } else {
                String::new()
            };
            let value = if data.is_value_struct(d) {
                " value"
            } else {
                ""
            };
            (
                format!("{}{value}{body}", keys.def(d)),
                declaration_of(data, d),
            )
        })
        .collect();
    // Numbers become places in the sorted keys they name: the file's own numbering moves
    // with every declaration added before them.
    let mut defs: BTreeSet<String> = BTreeSet::new();
    let mut tys: BTreeSet<String> = BTreeSet::new();
    let rows = Rows::of(data, false);
    for (_, (d, d_body)) in &decls {
        map_definition(
            &mut d.clone(),
            &mut d_body.clone(),
            &mut Numbers {
                def: &mut |n| {
                    if n < data.definitions() {
                        defs.insert(keys.def(n));
                    }
                    n
                },
                db_type: &mut |t| {
                    if t != u16::MAX {
                        tys.insert(keys.ty(t));
                    }
                    t
                },
                rows: Some(&rows),
            },
        );
    }
    let defs: Vec<String> = defs.into_iter().collect();
    let tys: Vec<String> = tys.into_iter().collect();
    let mut stamped: Vec<(String, String)> = decls
        .into_iter()
        .map(|(key, (mut d, mut d_body))| {
            map_definition(
                &mut d,
                &mut d_body,
                &mut Numbers {
                    def: &mut |n| {
                        if n < data.definitions() {
                            defs.binary_search(&keys.def(n))
                                .map_or(u32::MAX, |i| i as u32)
                        } else {
                            n
                        }
                    },
                    db_type: &mut |t| {
                        if t == u16::MAX {
                            t
                        } else {
                            tys.binary_search(&keys.ty(t))
                                .map_or(u16::MAX, |i| i as u16)
                        }
                    },
                    rows: Some(&rows),
                },
            );
            // The file's number is this build's: every declaration here is the file's own.
            d.source = 0;
            let json = crate::ir_schema::definition_to_json(&comparable(d), &d_body);
            (key, without_lines(&json))
        })
        .collect();
    stamped.sort();
    // `LOFT_TRACE_HEADERS=1`: what the stamp is made of, one line per declaration, so the
    // two runs either side of an edit that moved a file's `@api` can be compared line by line.
    if std::env::var_os("LOFT_TRACE_HEADERS").is_some() {
        let file = keys.files.of(data, source);
        for (key, json) in &stamped {
            eprintln!("loft: api {file} {key} {json}");
        }
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    stamped.hash(&mut h);
    defs.hash(&mut h);
    tys.hash(&mut h);
    package.hash(&mut h);
    for a in data.applied_imports() {
        if a.into_source == source && a.public {
            (keys.files.of(data, a.lib_source), &a.name).hash(&mut h);
        }
    }
    h.finish()
}

/// `json` with every file a position names left out and every line and column a position or
/// a line marker holds set to zero: where a declaration stands is no part of what it declares.
fn without_lines(json: &str) -> String {
    let mut no_files = String::with_capacity(json.len());
    let mut rest = json;
    while let Some(i) = rest.find("\"file\":\"") {
        no_files.push_str(&rest[..i + 8]);
        rest = &rest[i + 8..];
        let end = rest.find('"').unwrap_or(rest.len());
        rest = &rest[end..];
    }
    no_files.push_str(rest);
    let json = no_files.as_str();
    let mut out = String::with_capacity(json.len());
    let mut rest = json;
    while let Some(at) = ["\"line\":", "\"pos\":", "{\"k\":\"Line\",\"n\":"]
        .iter()
        .filter_map(|m| rest.find(m).map(|i| (i, m.len())))
        .min()
    {
        let (i, len) = at;
        out.push_str(&rest[..i + len]);
        rest = &rest[i + len..];
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits > 0 {
            out.push('0');
            rest = &rest[digits..];
        }
    }
    out.push_str(rest);
    out
}

/// What a header holds of definition `d`: [`declaration`], and for a body a caller copies
/// or a lambda's instance ([`Data::body_carried`]) its body and variable table too, as the parse left them
/// (@PLN249 B6).
#[must_use]
pub fn declaration_of(data: &Data, d: u32) -> Declared {
    let def = data.def(d);
    if !data.body_carried(d) {
        return declaration(def, data.body(d));
    }
    let mut whole = data.body(d).clone();
    // A placed function's body is no part of its declaration here: it waits apart
    // ([`note_bodies`]), and a header holds it all the same.
    if let Some((code, vars)) = data
        .parse_bodies
        .get(&d)
        .or_else(|| data.bodies_elsewhere.get(&d))
    {
        whole.code = code.clone();
        whole.variables = vars.clone();
    }
    (def.clone(), whole)
}

/// The components the package of `file` binds (`components::component_fingerprint`,
/// `@FR-Art-Key`): installed or not, which build, and where.  A file's unit holds what the
/// component search found — a call into the library at the place it lay, or a refusal naming
/// it — so its header is fresh only while this is what it was written with.  The place counts
/// here, unlike for a hosted unit, which opens the component where the running loft finds it.
#[must_use]
pub fn components_of_file(file: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let package: Vec<String> = std::path::Path::new(file)
        .ancestors()
        .skip(1)
        .find(|d| crate::file_access::exists(d.join("loft.toml")))
        .map(|d| d.to_string_lossy().to_string())
        .into_iter()
        .collect();
    let places: Vec<Option<String>> = package
        .iter()
        .filter_map(|dir| crate::native_build::component_of(dir))
        .map(|name| crate::components::path(&name))
        .collect();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    crate::components::component_fingerprint(&package).hash(&mut h);
    places.hash(&mut h);
    h.finish()
}

/// An outside definition as a header names it: its key as its name, nothing else.
fn stub(data: &Data, keys: &Keys, d: u32) -> Declared {
    let def = data.def(d);
    let (mut s, s_body) = declaration(def, data.body(d));
    s.name = keys.def(d);
    s.source = u16::MAX;
    s.parent = u32::MAX;
    s.attributes.clear();
    s.attr_names.clear();
    s.returned = Type::Void;
    s.closure_record = u32::MAX;
    s.instance_of = u32::MAX;
    s.instance_args.clear();
    s.type_params.clear();
    s.bounds.clear();
    s.field_groups.clear();
    s.known_type = u16::MAX;
    s.native_answer_tp = u16::MAX;
    (s, s_body)
}

/// Every key of program `data` that names exactly one definition, and every one two or more
/// share: a header never takes one of several for another (README `Q10`).
fn definitions_by_key(data: &Data, keys: &Keys) -> (HashMap<String, u32>, HashSet<String>) {
    let mut by_key: HashMap<String, u32> = HashMap::new();
    let mut shared: HashSet<String> = HashSet::new();
    for d in 0..data.definitions() {
        let key = keys.def(d);
        if by_key.insert(key.clone(), d).is_some() {
            shared.insert(key);
        }
    }
    (by_key, shared)
}

/// The header's own declarations in the numbering of program `data`: own definition `i` is
/// placed at `placed[i]` and its source is `source`; a stub is the program's definition of
/// its key and a type key the program's type of it.
///
/// # Errors
/// The first key the program has no definition or type for, or two definitions share.
pub fn read(
    header: &Header,
    data: &Data,
    stores: &Stores,
    source: u16,
    placed: &[u32],
) -> Result<Vec<Declared>, String> {
    read_with(header, data, stores, source, placed, false)
}

/// [`read`], and with `layout_later` a type key the program has no type for left unset
/// (`u16::MAX`): a header placed while its program is still parsing names types the
/// program lays out only between the passes (`Parser::lay_out_types`), its own among them.
fn read_with(
    header: &Header,
    data: &Data,
    stores: &Stores,
    source: u16,
    placed: &[u32],
    layout_later: bool,
) -> Result<Vec<Declared>, String> {
    read_marked(
        header,
        data,
        stores,
        source,
        placed,
        layout_later,
        false,
        &HashMap::new(),
        &HashMap::new(),
    )
    .map(|(decls, ..)| decls)
}

/// A definition and what a header holds of its body: a constant's value, the variables of the
/// parameters, the body that travels ([`declaration_of`]).
pub type Declared = (Definition, Body);

/// What [`read_marked`] reads of a header: its declarations, its closure records' shared
/// vectors, its bodies' vectors ([`Header::vectors`]) and keyed collections
/// ([`Header::keyed`]), numbered for the program.
type Marked = (
    Vec<Declared>,
    Vec<(u32, String, Type)>,
    Vec<Type>,
    Vec<Type>,
);

/// @PLN249 B18 — the key prefixes of the files a lone job builds, whose functions are
/// declared later than a partner's header is read: a partner's key under one is a late mark.
fn late_prefixes(data: &Data, keys: &Keys) -> Vec<String> {
    data.lone_sources
        .iter()
        .map(|&s| format!("{}::", keys.files.of(data, s)))
        .collect()
}

/// [`read_with`], and with `mark` a tuple stub left as `TUPLE_MARK | stub`, for [`place`]
/// to make the tuple and patch the number.  `group` numbers the declarations of the other
/// files placed with this one (`place_group`), by key: the program has none of them yet.
/// `made` holds what an earlier read of this header made each of its stubs into
/// ([`PlacedFile::made`]): read again, a stub is that definition, never one found by its key
/// again — a made stub's key may be held by several definitions (a type variable's wrapper
/// is keyed `main_vector{vector:vector<typevar:std::T#4>}` in every file that uses that variable).
#[allow(clippy::too_many_arguments)]
#[expect(
    clippy::too_many_lines,
    reason = "one closure maps every key of the header over the read's lookups (`by_key`, `group`, \
              `shared`, the late prefixes); parted, each part takes them all"
)]
fn read_marked(
    header: &Header,
    data: &Data,
    stores: &Stores,
    source: u16,
    placed: &[u32],
    layout_later: bool,
    mark: bool,
    group: &HashMap<String, u32>,
    made: &HashMap<u32, u32>,
) -> Result<Marked, String> {
    let keys = Keys::new(data, stores);
    let (by_key, shared) = definitions_by_key(data, &keys);
    let late = late_prefixes(data, &keys);
    let rows = Rows::of(data, true);
    let mut types: HashMap<String, u16> = HashMap::new();
    for t in 0..u16::try_from(stores.types.len()).unwrap_or(u16::MAX) {
        types.entry(keys.ty(t)).or_insert(t);
    }
    let missing: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
    let mut def_fn = |n: u32| {
        if n < header.own {
            return placed[n as usize];
        } else if let Some(&d) = made.get(&n) {
            return d;
        }
        let stub = header.data.def(n);
        if instance_stub(stub) {
            if let Some(&d) = by_key.get(&stub.name) {
                return d;
            }
            if mark {
                return TUPLE_MARK | n;
            }
        } else if mark && made_by_reader(stub) {
            return TUPLE_MARK | n;
        }
        let key = &header.data.def(n).name;
        if let Some(&d) = group.get(key) {
            return d;
        }
        if shared.contains(key) {
            missing
                .borrow_mut()
                .get_or_insert_with(|| format!("two definitions share the key {key}"));
            return u32::MAX;
        }
        by_key.get(key).copied().unwrap_or_else(|| {
            if late.iter().any(|p| key.starts_with(p.as_str())) {
                return LATE_MARK | n;
            }
            missing
                .borrow_mut()
                .get_or_insert_with(|| format!("no definition of {key}"));
            u32::MAX
        })
    };
    // The first key missed names what held it, so a file parsed instead of placed says why.
    let held_by = |what: &str| {
        if let Some(why) = missing.borrow_mut().as_mut()
            && !why.contains(" (in ")
        {
            let _ = std::fmt::Write::write_fmt(why, format_args!(" (in {what})"));
        }
    };
    let mut out = Vec::new();
    for i in 0..header.own {
        let mut decl = header.data.def(i).clone();
        let mut decl_body = header.data.body(i).clone();
        let mut type_fn = |t: u16| {
            let key = &header.type_keys[usize::from(t - BASE_TYPES)];
            types.get(key).copied().unwrap_or_else(|| {
                if !layout_later {
                    missing
                        .borrow_mut()
                        .get_or_insert_with(|| format!("no type {key}"));
                }
                u16::MAX
            })
        };
        map_definition(
            &mut decl,
            &mut decl_body,
            &mut Numbers {
                def: &mut def_fn,
                db_type: &mut type_fn,
                rows: Some(&rows),
            },
        );
        held_by(&decl.name);
        decl.source = source;
        out.push((decl, decl_body));
    }
    let mut shared = Vec::new();
    for (i, attr, tp) in &header.shared {
        let mut tp = tp.clone();
        map_type(&mut tp, &mut Numbers::plain(&mut def_fn, &mut |t| t));
        shared.push((placed[*i as usize], attr.clone(), tp));
    }
    held_by("a closure's shared vector");
    let mut vectors = Vec::new();
    for tp in &header.vectors {
        let mut tp = tp.clone();
        map_type(&mut tp, &mut Numbers::plain(&mut def_fn, &mut |t| t));
        vectors.push(tp);
    }
    held_by("a vector a body holds");
    let mut keyed = Vec::new();
    for tp in &header.keyed {
        let mut tp = tp.clone();
        map_type(&mut tp, &mut Numbers::plain(&mut def_fn, &mut |t| t));
        keyed.push(tp);
    }
    held_by("a keyed collection a body holds");
    match missing.into_inner() {
        Some(why) => Err(why),
        None => Ok((out, shared, vectors, keyed)),
    }
}

/// The first lines of a header's keys file: the own count, and what the header was written
/// from and by.
#[cfg(feature = "mmap")]
fn origin_lines(header: &Header) -> String {
    format!(
        "{}\n@source {} {:016x}\n@file {}\n@build {}\n@components {}\n",
        header.own,
        header.source_len,
        header.source_hash,
        header.file_name,
        header.build,
        header.components
    )
}

/// Save `header` as `path`, an image bundle the self-hosted loader reads too (`load::load` of
/// `lib/loft_ir`), and `path.keys`: its own count, `@source <length> <content hash>`,
/// `@file <name>`, `@build <signature>`, then its type keys, one per line (no type key starts with `@`).  Every
/// file it names is written as it is; [`save_in_place`] names them for the state first.
///
/// # Errors
/// The file system's.
#[cfg(feature = "mmap")]
pub fn save(header: &Header, path: &str) -> std::io::Result<()> {
    use std::fmt::Write as _;
    crate::ir_store::save_bundle(&header.data, &Stores::new(), path)?;
    let mut keys = origin_lines(header);
    for (label, file) in &header.uses {
        let _ = writeln!(keys, "@use {label}\t{file}");
    }
    for (label, file) in &header.reaches {
        let _ = writeln!(keys, "@reaches {label}\t{file}");
    }
    for (label, name, public) in &header.imports {
        let (name, bind) = name.clone().unwrap_or_else(|| ("*".into(), "*".into()));
        let _ = writeln!(keys, "@import {label}\t{name}\t{bind}\t{public}");
    }
    for (q, label) in &header.aliases {
        let _ = writeln!(keys, "@alias {q}\t{label}");
    }
    if header.package {
        keys.push_str("@package\n");
    }
    if header.width32 {
        keys.push_str("@width32\n");
    }
    if header.loads {
        keys.push_str("@loads\n");
    }
    let _ = writeln!(keys, "@api {:016x}", header.api);
    if !header.bodied.is_empty() {
        let list: Vec<String> = header.bodied.iter().map(u32::to_string).collect();
        let _ = writeln!(keys, "@bodied {}", list.join(" "));
    }
    if !header.value_structs.is_empty() {
        let list: Vec<String> = header.value_structs.iter().map(u32::to_string).collect();
        let _ = writeln!(keys, "@value {}", list.join(" "));
    }
    if !header.holders.is_empty() {
        let list: Vec<String> = header.holders.iter().map(u32::to_string).collect();
        let _ = writeln!(keys, "@holders {}", list.join(" "));
    }
    for (i, w) in &header.writes {
        let list: Vec<String> = w.iter().map(u16::to_string).collect();
        let _ = writeln!(keys, "@writes {i} {}", list.join(" "));
    }
    for (i, own, c) in &header.calls {
        let _ = writeln!(keys, "@calls {i} {own} {}", c.join(" "));
    }
    for (i, line, pos, names) in &header.mentions {
        let _ = writeln!(keys, "@mentions {i} {line} {pos} {}", names.join(" "));
    }
    for (i, k, b, dl) in &header.returns {
        let _ = writeln!(keys, "@returns {i} {k} {b} {dl}");
    }
    for (i, n) in &header.declared {
        let _ = writeln!(keys, "@declared {i} {n}");
    }
    for (i, borrows) in &header.swept {
        let list: Vec<String> = borrows.iter().map(u16::to_string).collect();
        let _ = writeln!(keys, "@swept {i} {}", list.join(" "));
    }
    for (i, kind, ps) in &header.params {
        let list: Vec<String> = ps.iter().map(u16::to_string).collect();
        let _ = writeln!(keys, "@params {i} {kind} {}", list.join(" "));
    }
    for (i, name, answer) in &header.facts {
        let _ = writeln!(keys, "@fact {i} {name} {answer}");
    }
    if !header.never_mints.is_empty() {
        let list: Vec<String> = header.never_mints.iter().map(u32::to_string).collect();
        let _ = writeln!(keys, "@never_mints {}", list.join(" "));
    }
    for (i, bits) in &header.buffers {
        let _ = writeln!(keys, "@buffer {i} {bits}");
    }
    if !header.closure_params.is_empty() {
        let list: Vec<String> = header
            .closure_params
            .iter()
            .map(|(i, p, b)| format!("{i}:{p}:{b}"))
            .collect();
        let _ = writeln!(keys, "@closure_params {}", list.join(" "));
    }
    keys.push_str(&closure_lines(header));
    for tp in &header.vectors {
        let _ = writeln!(keys, "@vector {}", crate::ir_schema::type_to_json(tp));
    }
    for tp in &header.keyed {
        let _ = writeln!(keys, "@keyed {}", crate::ir_schema::type_to_json(tp));
    }
    for k in &header.type_keys {
        keys.push_str(k);
        keys.push('\n');
    }
    crate::file_access::write(format!("{path}.keys"), keys)
}

/// What the file's closures capture and where they are kept ([`Header::shared`],
/// [`Header::fills`]), read back by [`read_closure_line`].
#[cfg(feature = "mmap")]
fn closure_lines(header: &Header) -> String {
    use std::fmt::Write as _;
    let mut keys = String::new();
    for (i, attr, tp) in &header.shared {
        let _ = writeln!(
            keys,
            "@shared {i}\t{attr}\t{}",
            crate::ir_schema::type_to_json(tp)
        );
    }
    for (lambda, own, frame, host, field) in &header.fills {
        let _ = writeln!(keys, "@fills {lambda}\t{own}\t{frame}\t{host}\t{field}");
    }
    keys
}

/// A line [`closure_lines`] wrote, or false.
#[cfg(feature = "mmap")]
fn read_closure_line(header: &mut Header, line: &str) -> bool {
    if let Some(s) = line.strip_prefix("@fills ") {
        let f: Vec<&str> = s.splitn(5, '\t').collect();
        if let [lambda, own, frame, host, field] = f[..]
            && let (Ok(l), Ok(o), Ok(w)) = (lambda.parse(), own.parse(), frame.parse())
        {
            header
                .fills
                .push((l, o, w, host.to_string(), field.to_string()));
        }
    } else if let Some(s) = line.strip_prefix("@shared ") {
        let f: Vec<&str> = s.splitn(3, '\t').collect();
        if let [i, attr, tp] = f[..]
            && let (Ok(i), Ok(tp)) = (i.parse(), crate::ir_schema::type_from_json(tp))
        {
            header.shared.push((i, attr.to_string(), tp));
        }
    } else {
        return false;
    }
    true
}

/// Name every file `header` holds — its uses, and the file of each position — by `name`.
#[cfg(feature = "mmap")]
fn rename_files(header: &mut Header, name: &dyn Fn(&str) -> String) {
    use crate::lexer::{FileName, intern_file};
    fn positions(v: &mut Value, to: &mut dyn FnMut(FileName) -> FileName) {
        if let Value::Span(b) = v {
            b.0.file = to(b.0.file);
        }
        v.for_each_child_mut(&mut |c| positions(c, to));
    }
    for (_, file) in header.uses.iter_mut().chain(&mut header.reaches) {
        *file = name(file);
    }
    let mut named: HashMap<&'static str, FileName> = HashMap::new();
    let mut to = |f: FileName| {
        *named
            .entry(f.as_str())
            .or_insert_with(|| intern_file(&name(f.as_str())))
    };
    for def in &mut header.data.definitions {
        def.position.file = to(def.position.file);
        for a in &mut def.attributes {
            positions(&mut a.value, &mut to);
            positions(&mut a.check, &mut to);
            positions(&mut a.check_message, &mut to);
        }
    }
    for (_, body) in header.data.bodies.iter_mut() {
        body.variables.file = to(intern_file(&body.variables.file)).to_string();
        positions(&mut body.code, &mut to);
    }
}

/// How the headers in the directory of header `path` name files (`source_name::Places`).
#[cfg(feature = "mmap")]
fn places_of(path: &str, std_dir: &str) -> crate::source_name::Places {
    let dir = std::path::Path::new(path)
        .parent()
        .unwrap_or(std::path::Path::new("."));
    crate::source_name::Places::new(dir, std_dir)
}

/// The header [`check_all`] wrote as `path`, each file it names the one of this checkout.
///
/// # Errors
/// The file system's, or a keys file that does not start with the own count.
#[cfg(feature = "mmap")]
pub fn load(path: &str, std_dir: &str) -> std::io::Result<Header> {
    let mut header = load_as_stored(path)?;
    let places = places_of(path, std_dir);
    rename_files(&mut header, &|f| places.found(f));
    Ok(header)
}

#[cfg(feature = "mmap")]
fn load_as_stored(path: &str) -> std::io::Result<Header> {
    let (data, _) = crate::ir_read::open_bundle(path)?;
    let keys = crate::file_access::read_to_string(format!("{path}.keys"))?;
    let mut lines = keys.lines();
    let own = lines
        .next()
        .and_then(|l| l.parse().ok())
        .ok_or_else(|| std::io::Error::other(format!("{path}.keys: no own count")))?;
    let mut header = Header {
        data,
        own,
        type_keys: Vec::new(),
        source_len: 0,
        source_hash: 0,
        file_name: String::new(),
        build: String::new(),
        components: 0,
        uses: Vec::new(),
        reaches: Vec::new(),
        imports: Vec::new(),
        aliases: Vec::new(),
        package: false,
        width32: false,
        api: 0,
        bodied: Vec::new(),
        value_structs: Vec::new(),
        holders: Vec::new(),
        writes: Vec::new(),
        calls: Vec::new(),
        mentions: Vec::new(),
        returns: Vec::new(),
        declared: Vec::new(),
        swept: Vec::new(),
        params: Vec::new(),
        never_mints: Vec::new(),
        facts: Vec::new(),
        loads: false,
        shared: Vec::new(),
        fills: Vec::new(),
        vectors: Vec::new(),
        keyed: Vec::new(),
        buffers: Vec::new(),
        closure_params: Vec::new(),
    };
    for line in lines {
        if let Some(source) = line.strip_prefix("@source ") {
            (header.source_len, header.source_hash) = read_source_line(source);
        } else if let Some(name) = line.strip_prefix("@file ") {
            header.file_name = name.to_string();
        } else if let Some(build) = line.strip_prefix("@build ") {
            header.build = build.to_string();
        } else if let Some(c) = line.strip_prefix("@components ") {
            header.components = c.parse().unwrap_or(0);
        } else if let Some(u) = line.strip_prefix("@use ") {
            let (label, file) = u.split_once('\t').unwrap_or((u, ""));
            header.uses.push((label.to_string(), file.to_string()));
        } else if let Some(u) = line.strip_prefix("@reaches ") {
            let (label, file) = u.split_once('\t').unwrap_or((u, ""));
            header.reaches.push((label.to_string(), file.to_string()));
        } else if let Some(i) = line.strip_prefix("@import ") {
            let f: Vec<&str> = i.split('\t').collect();
            if let [label, name, bind, public] = f[..] {
                let name = (name != "*").then(|| (name.to_string(), bind.to_string()));
                header
                    .imports
                    .push((label.to_string(), name, public == "true"));
            }
        } else if let Some(a) = line.strip_prefix("@alias ") {
            let (q, label) = a.split_once('\t').unwrap_or((a, ""));
            header.aliases.push((q.to_string(), label.to_string()));
        } else if line == "@package" {
            header.package = true;
        } else if line == "@width32" {
            header.width32 = true;
        } else if line == "@loads" {
            header.loads = true;
        } else if let Some(api) = line.strip_prefix("@api ") {
            header.api = u64::from_str_radix(api, 16).unwrap_or(0);
        } else if let Some(list) = line.strip_prefix("@bodied ") {
            header.bodied = list.split(' ').filter_map(|n| n.parse().ok()).collect();
        } else if let Some(list) = line.strip_prefix("@value ") {
            header.value_structs = list.split(' ').filter_map(|n| n.parse().ok()).collect();
        } else if let Some(list) = line.strip_prefix("@holders ") {
            header.holders = list.split(' ').filter_map(|n| n.parse().ok()).collect();
        } else if !read_fact_line(&mut header, line) {
            header.type_keys.push(line.to_string());
        }
    }
    Ok(header)
}

/// One line of a header's key file that carries a body fact of a function (`@closure_params`,
/// `@buffer`, `@params`, `@fact`, `@never_mints`, `@returns`, `@declared`, `@swept`,
/// `@writes`, `@shared`, `@vector`), read into `header`; false for any other line.
#[cfg(feature = "mmap")]
fn read_fact_line(header: &mut Header, line: &str) -> bool {
    if let Some(list) = line.strip_prefix("@closure_params ") {
        header.closure_params = list
            .split(' ')
            .filter_map(|t| {
                let mut n = t.split(':');
                Some((
                    n.next()?.parse().ok()?,
                    n.next()?.parse().ok()?,
                    n.next()?.parse().ok()?,
                ))
            })
            .collect();
    } else if let Some(rest) = line.strip_prefix("@buffer ") {
        let mut it = rest.split(' ').filter_map(|n| n.parse::<u32>().ok());
        if let (Some(i), Some(bits)) = (it.next(), it.next()) {
            header.buffers.push((i, u8::try_from(bits).unwrap_or(0)));
        }
    } else if line.starts_with("@guard_free ") {
        // A header written before the fn-ref buffer guard went: nothing reads the key now.
    } else if let Some(r) = line.strip_prefix("@params ") {
        let n: Vec<u32> = r.split(' ').filter_map(|n| n.parse().ok()).collect();
        if let [i, kind, ref ps @ ..] = n[..] {
            header.params.push((
                i,
                u8::try_from(kind).unwrap_or(u8::MAX),
                ps.iter().filter_map(|&p| u16::try_from(p).ok()).collect(),
            ));
        }
    } else if let Some(f) = line.strip_prefix("@fact ") {
        let mut it = f.splitn(3, ' ');
        if let (Some(Ok(i)), Some(name)) = (it.next().map(str::parse::<u32>), it.next()) {
            header
                .facts
                .push((i, name.to_string(), it.next().unwrap_or("").to_string()));
        }
    } else if let Some(list) = line.strip_prefix("@never_mints ") {
        header.never_mints = list.split(' ').filter_map(|n| n.parse().ok()).collect();
    } else if let Some(r) = line.strip_prefix("@declared ") {
        let n: Vec<u32> = r.split(' ').filter_map(|n| n.parse().ok()).collect();
        if let [i, c] = n[..] {
            header
                .declared
                .push((i, u16::try_from(c).unwrap_or(u16::MAX)));
        }
    } else if let Some(r) = line.strip_prefix("@swept ") {
        let mut n = r.split(' ').filter_map(|n| n.parse::<u32>().ok());
        if let Some(i) = n.next() {
            let borrows = n.filter_map(|b| u16::try_from(b).ok()).collect();
            header.swept.push((i, borrows));
        }
    } else if let Some(r) = line.strip_prefix("@returns ") {
        let n: Vec<u32> = r.split(' ').filter_map(|n| n.parse().ok()).collect();
        if let [i, k, b, dl] = n[..] {
            header.returns.push((
                i,
                u8::try_from(k).unwrap_or(3),
                u16::try_from(b).unwrap_or(u16::MAX),
                u8::try_from(dl).unwrap_or(u8::MAX),
            ));
        }
    } else if let Some(list) = line.strip_prefix("@mentions ") {
        let mut n = list.split(' ');
        let mut num = || n.next().and_then(|v| v.parse::<u32>().ok());
        if let (Some(i), Some(l), Some(p)) = (num(), num(), num()) {
            let names = n.filter(|m| !m.is_empty()).map(str::to_string).collect();
            header.mentions.push((i, l, p, names));
        }
    } else if let Some(list) = line.strip_prefix("@calls ") {
        let mut n = list.split(' ');
        if let (Some(i), Some(own)) = (n.next().and_then(|i| i.parse::<u32>().ok()), n.next()) {
            header
                .calls
                .push((i, own.to_string(), n.map(str::to_string).collect()));
        }
    } else if let Some(list) = line.strip_prefix("@writes ") {
        let mut n = list.split(' ').filter_map(|n| n.parse::<u32>().ok());
        if let Some(i) = n.next() {
            header
                .writes
                .push((i, n.filter_map(|p| u16::try_from(p).ok()).collect()));
        }
    } else if let Some(s) = line.strip_prefix("@vector ") {
        if let Ok(tp) = crate::ir_schema::type_from_json(s) {
            header.vectors.push(tp);
        }
    } else if let Some(s) = line.strip_prefix("@keyed ") {
        if let Ok(tp) = crate::ir_schema::type_from_json(s) {
            header.keyed.push(tp);
        }
    } else {
        return read_closure_line(header, line);
    }
    true
}

/// The length and content hash a `@source` line holds after its key.
#[must_use]
pub fn read_source_line(line: &str) -> (u64, u64) {
    let (len, hash) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
    (
        len.parse().unwrap_or(0),
        u64::from_str_radix(hash, 16).unwrap_or(0),
    )
}

/// Does `file` hold what the header at `path` was written from: a source of `len` bytes whose
/// content hash is `hash`?  Its modification time says nothing of that in a state built in
/// another checkout.  The file is read once: what a match saw is noted beside the header
/// (`<path>.seen`), and while the file has that length and modification time in this checkout
/// it is not read again.  A file changed in the last two seconds is not noted, since a second
/// edit could leave its time as it was.
#[must_use]
pub fn source_unchanged(path: &str, file: &str, len: u64, hash: u64) -> bool {
    use std::time::{Duration, UNIX_EPOCH};
    let Ok(meta) = crate::file_access::metadata(file) else {
        return false;
    };
    if meta.len() != len {
        return false;
    }
    let time = meta.modified().ok();
    let note = time
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|t| {
            let at = crate::file_access::plain_canonical_str(file);
            let seen = crate::cache::stable_hash(&[
                at.as_bytes(),
                &t.as_nanos().to_le_bytes(),
                &len.to_le_bytes(),
                &hash.to_le_bytes(),
            ]);
            format!("{seen:016x}")
        });
    let seen = format!("{path}.seen");
    if note.is_some() && crate::file_access::read_to_string(&seen).ok() == note {
        return true;
    }
    if crate::lexer::file_stamp(file) != Some((len, hash)) {
        return false;
    }
    let settled = time
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age > Duration::from_secs(2));
    if settled && let Some(note) = note {
        let tmp = format!("{seen}.{}.tmp", crate::file_access::scratch_tag());
        if crate::file_access::write(&tmp, note).is_ok() {
            let _ = crate::file_access::rename(&tmp, &seen);
        }
    }
    true
}

/// The header at `path` of source file `file`, when it can stand for the file; `std_dir` is
/// where this loft's standard library lies.
///
/// # Errors
/// Why it cannot: none at `path`, one written from another source, or by another build.
#[cfg(feature = "mmap")]
pub fn fresh(path: &str, file: &str, std_dir: &str) -> Result<Header, String> {
    if !crate::file_access::exists(path) {
        return Err(format!("no header {path}"));
    }
    let mut header = load_as_stored(path).map_err(|e| e.to_string())?;
    if header.build != crate::cache::header_signature() {
        return Err(format!("{path}: written by another build"));
    }
    if !source_unchanged(path, file, header.source_len, header.source_hash) {
        return Err(format!("{path}: older than {file}"));
    }
    // The file itself reads as this program spells it, as its parse would have it.
    let places = places_of(path, std_dir);
    let own = places.stored(file);
    rename_files(&mut header, &|f| {
        if f == own {
            file.to_string()
        } else {
            places.found(f)
        }
    });
    Ok(header)
}

/// @PLN249 B4 — `header` placed into program `data` as library `id`, read from source file
/// `file`, in place of parsing the file: [`place_group`] with a group of one.  `used` gives
/// the program's source of each library the file uses, by the label the header names it by;
/// the caller has loaded them.  Answers the source.
///
/// # Errors
/// As [`place_group`].
#[cfg(feature = "mmap")]
pub fn place(
    data: &mut Data,
    stores: &Stores,
    lexer: &mut crate::lexer::Lexer,
    header: &Header,
    file: &str,
    id: &str,
    used: &HashMap<String, u16>,
) -> Result<u16, String> {
    let by_file: HashMap<String, u16> = header
        .uses
        .iter()
        .filter_map(|(label, f)| Some((f.clone(), *used.get(label)?)))
        .collect();
    let placement = place_group(data, stores, lexer, &[(header, file, id)], &|f| {
        by_file.get(f).copied()
    })?;
    if let Some(p) = placement.pending.first() {
        // Only the parser makes a generic's instance (`Parser::place_group_of`).
        return Err(format!(
            "names an instance of {} it cannot make",
            data.def(p.template).name
        ));
    }
    Ok(placement.sources[0])
}

/// Whether `def` is a `to_<t>` a cast asks for, `operator` or not: the name its author wrote,
/// the rule `Parser` applies when it parses one (`to_text` is the format's, never asked).
#[cfg(feature = "mmap")]
fn declares_conversion(def: &crate::data::Definition) -> bool {
    let shown = def.display_name();
    let shown = shown.rsplit("::").next().unwrap_or(shown);
    shown.starts_with("to_") && shown != "to_text"
}

/// What [`place_group`] placed: each member's source and the definitions it numbered for
/// the member's own declarations, and the group's keys.  [`read_values_again`] reads them.
pub struct Placement {
    pub sources: Vec<u16>,
    pub defs: Vec<Vec<u32>>,
    pub keys: std::rc::Rc<HashMap<String, u32>>,
    /// The generic instances the placed declarations name that the program has not made: the
    /// parser makes each from its template ([`patch_instances`]).
    pub pending: Vec<PendingInstance>,
    /// Per member, each stub the placement made a definition for, by its number in the
    /// member's header ([`PlacedFile::made`]); a pending instance joins it once made.
    pub made: Vec<HashMap<u32, u32>>,
    /// Per member, the vector element types that name a member of a lone job, still marked
    /// ([`PlacedFile::late_vectors`]).
    pub late_vectors: Vec<Vec<Type>>,
}

/// A generic instance a placed body names (a body that travels, `Data::body_travels`), to be
/// made by the parser as a call would make it: `template` called with `types`.
pub struct PendingInstance {
    /// The group member whose declarations hold its mark.
    pub member: usize,
    /// The stub's number in that member's header.
    pub mark: u32,
    pub template: u32,
    pub types: Vec<Type>,
}

/// A placed file: its header, the definitions its own declarations became and the keys of
/// the group it was placed with, kept until the program has laid out its types.
pub struct PlacedFile {
    pub header: Header,
    pub defs: Vec<u32>,
    pub keys: std::rc::Rc<HashMap<String, u32>>,
    /// Each stub of the header the placement made a definition for (a tuple, a vector's
    /// wrapper, a struct's `__nullable<S>`, a generic's instance): its number in the header and
    /// the definition, which [`read_values_again`] reads it as.
    pub made: HashMap<u32, u32>,
    /// @PLN249 B18 — the vector element types of the file that name a member of a lone job,
    /// still marked: [`bind_late`] binds them and makes their wrappers.
    pub late_vectors: Vec<Type>,
}

/// @PLN249 B18 — bind every late mark in the placed files' declarations ([`LATE_MARK`]) to the
/// definition its key now names: the files a lone job builds have declared their functions.
///
/// # Errors
/// A key still without a definition: the member no longer declares what a partner names.
#[cfg(feature = "mmap")]
pub fn bind_late(
    data: &mut Data,
    stores: &Stores,
    lexer: &mut crate::lexer::Lexer,
    placed: &[PlacedFile],
) -> Result<(), String> {
    if data.lone_sources.is_empty() {
        return Ok(());
    }
    let (by_key, _) = definitions_by_key(data, &Keys::new(data, stores));
    let mut missing: Option<String> = None;
    for p in placed {
        let late = std::cell::Cell::new(false);
        let mut bind = |m: u32| {
            if m == u32::MAX || m & TUPLE_MARK != LATE_MARK {
                return m;
            }
            late.set(true);
            let key = &p.header.data.def(m & !LATE_MARK).name;
            by_key.get(key).copied().unwrap_or_else(|| {
                missing.get_or_insert_with(|| format!("no definition of {key}"));
                u32::MAX
            })
        };
        // What placement left for the binding (`holds_late`): the wrappers of the vectors and
        // the methods that name the member's types, made now as placement makes the others.
        let mut bound = Vec::new();
        for &d in &p.defs {
            let mut decl = data.definitions[d as usize].clone();
            let mut decl_body = data.bodies[d as usize].clone();
            late.set(false);
            map_definition(
                &mut decl,
                &mut decl_body,
                &mut Numbers::plain(&mut bind, &mut |t| t),
            );
            if late.get() {
                data.definitions[d as usize] = decl;
                data.bodies[d as usize] = decl_body;
                bound.push(d);
            }
        }
        let mut vectors = p.late_vectors.clone();
        for tp in &mut vectors {
            map_type(tp, &mut Numbers::plain(&mut bind, &mut |t| t));
        }
        make_vector_wrappers(data, lexer, &bound, &vectors);
        adopt_methods(data, lexer, &bound);
    }
    missing.map_or(Ok(()), Err)
}

/// @PLN249 — the values in placed file `p`'s declarations (a field default, a check, a
/// constant) read again from its header once the program has laid out its types, and its
/// closure records' shared vector captures noted (`Data::closure_shared_vectors`); so too each
/// body a caller copies (`Data::bodies_elsewhere`).  A file is
/// placed in the first pass, before the program has a type for any file's declarations, so
/// a default that builds a record or an enum value (`node: Node = Nil`) was placed with its
/// type row unset, and so was the type a native's answer is copied out with; every other
/// number in a declaration is a definition's, or one the layout sets itself (`known_type`).
///
/// # Errors
/// A key the header names that the program still has no definition or type of.
#[cfg(feature = "mmap")]
pub fn read_values_again(data: &mut Data, stores: &Stores, p: &PlacedFile) -> Result<(), String> {
    let (decls, shared, ..) = read_marked(
        &p.header,
        data,
        stores,
        u16::MAX,
        &p.defs,
        false,
        false,
        &p.keys,
        &p.made,
    )?;
    for (own, attr, tp) in shared {
        // The record the closure is built as holds the same vector in the closure's slot of it.
        for f in &data.field_fills {
            if f.own == own
                && f.record != own
                && let Some((_, slot)) = f.slots.iter().find(|(a, _)| *a == attr)
            {
                data.closure_shared_vectors
                    .insert((f.record, slot.clone()), tp.clone());
            }
        }
        data.closure_shared_vectors.insert((own, attr), tp);
    }
    for ((decl, mut decl_body), &d) in decls.into_iter().zip(&p.defs) {
        let def = &mut data.definitions[d as usize];
        let def_body = &mut data.bodies[d as usize];
        // The type a native's heap answer is copied out of its argument's store with.
        def.native_answer_tp = decl.native_answer_tp;
        // A body names tuples, wrappers, instances and type rows that were not made yet when
        // the file was placed.  A template's instances are made in the second pass, which
        // starts here; a body the program may copy is copied after it.
        if let Some(body) = data.bodies_elsewhere.get_mut(&d) {
            decl_body.variables.done = false;
            *body = (decl_body.code, decl_body.variables);
        } else if def.def_type == crate::data::DefType::Constant {
            def_body.code = decl_body.code;
        } else if (def.def_type == crate::data::DefType::Generic
            || def.synthetic == Some("lambda_instance"))
            && def_body.code != Value::Null
        {
            decl_body.variables.done = false;
            def_body.code = decl_body.code;
            def_body.variables = decl_body.variables;
        }
        // A buffer the declaration waits for is not among its parameters yet.
        let waits = data.withheld_text.contains_key(&d);
        let skip = data.late_text.get(&d).filter(|_| waits).map(|l| l.attr);
        let given = decl.attributes.into_iter().enumerate();
        let given = given.filter(|(i, _)| skip.is_none_or(|k| *i != usize::from(k)));
        for (a, (_, b)) in def.attributes.iter_mut().zip(given) {
            a.value = b.value;
            a.check = b.check;
            a.check_message = b.check_message;
        }
    }
    Ok(())
}

/// @PLN249 B4, B7 — the files of `group`, each `(header, file, id)`, placed into program
/// `data` together in place of parsing them: their declarations appended, each outside name
/// bound to the program's definition of its key or to a member's, each member's source
/// registered and kept bound across the parser's second pass (`Data::preload_use`), its
/// directives and the imports applied into it replayed.  A group is a cycle of files that use
/// each other (or one file): a member's header names the other members' definitions by key,
/// so every member's declarations are numbered before any member is read.  `loaded` gives the
/// program's source of a used file outside the group, by its path as the header records it;
/// the caller has loaded them.  Answers what it placed: the caller keeps each member's header
/// for [`read_values_again`].
///
/// # Errors
/// A key a header names that neither the program nor the group defines, or a used library
/// the program has not loaded: the files are parsed instead.
#[cfg(feature = "mmap")]
#[expect(
    clippy::too_many_lines,
    reason = "the members are numbered, read, placed and adopted in one order each step depends on"
)]
pub fn place_group(
    data: &mut Data,
    stores: &Stores,
    lexer: &mut crate::lexer::Lexer,
    group: &[(&Header, &str, &str)],
    loaded: &dyn Fn(&str) -> Option<u16>,
) -> Result<Placement, String> {
    // Every member's own declarations, numbered before any is read.
    let mut next = data.definitions();
    let mut placed_of: Vec<Vec<u32>> = Vec::new();
    let mut group_keys: HashMap<String, u32> = HashMap::new();
    for (header, _, _) in group {
        let placed: Vec<u32> = (next..next + header.own).collect();
        for (i, &d) in placed.iter().enumerate() {
            group_keys.insert(header_key(header, i as u32), d);
        }
        next += header.own;
        placed_of.push(placed);
    }
    let mut decls_of = Vec::new();
    let mut vectors_of = Vec::new();
    for ((header, _, _), placed) in group.iter().zip(&placed_of) {
        let (decls, _, vectors, keyed) = read_marked(
            header,
            data,
            stores,
            u16::MAX,
            placed,
            true,
            true,
            &group_keys,
            &HashMap::new(),
        )?;
        decls_of.push(decls);
        vectors_of.push(vectors);
        data.placed_keyed.extend(keyed);
    }
    let mut sources = Vec::new();
    let mut member_files: HashMap<String, u16> = HashMap::new();
    for ((header, file, id), (decls, placed)) in
        group.iter().zip(decls_of.into_iter().zip(&placed_of))
    {
        let parsing = data.source;
        data.use_add(id);
        let source = data.source;
        data.source = parsing;
        data.note_source_file(source, crate::lexer::intern_file(file));
        data.key_source(source, file);
        for (mut d, d_body) in decls {
            d.source = source;
            data.definitions.push(d);
            data.bodies.push(d_body);
        }
        note_bodies(data, header, placed);
        sources.push(source);
        member_files.insert(crate::file_access::plain_canonical_str(file), source);
    }
    // A bound holder — a type variable or an associated type with bounds — keys its methods in
    // the holder spelling (`Data::key_type_name`), as the stubs its file's parse made are named.
    // The parse marks it where it makes those stubs (`create_bound_method_stubs`), which a
    // placed file does not run: the header carries what decides it, a placeholder with bounds.
    for &d in placed_of.iter().flatten() {
        if !data.def(d).bounds.is_empty() && data.is_type_var_placeholder(d) {
            data.mark_bound_holder(d);
        }
    }
    data.rebuild_indices();
    let mut pending = Vec::new();
    let mut made = Vec::new();
    let mut late_vectors = Vec::new();
    for (member, (((header, _, _), placed), vectors)) in group
        .iter()
        .zip(&placed_of)
        .zip(&mut vectors_of)
        .enumerate()
    {
        let (instances, minted) = make_tuples(data, stores, lexer, header, placed, vectors)?;
        for (mark, template, types) in instances {
            pending.push(PendingInstance {
                member,
                mark,
                template,
                types,
            });
        }
        made.push(minted);
        late_vectors.push(make_vector_wrappers(data, lexer, placed, vectors));
        adopt_methods(data, lexer, placed);
    }
    for (((header, file, id), &source), _) in group.iter().zip(&sources).zip(&placed_of) {
        if header.package {
            data.note_package_file(file);
        }
        data.set_width32(source, header.width32);
        data.loads_elsewhere |= header.loads;
        data.rebuild_indices();
        let used: HashMap<&str, u16> = header
            .uses
            .iter()
            .filter_map(|(label, f)| {
                let s = member_files
                    .get(&crate::file_access::plain_canonical_str(f))
                    .copied()
                    .or_else(|| loaded(f))?;
                Some((label.as_str(), s))
            })
            .collect();
        for (q, label) in &header.aliases {
            let Some(&lib) = used.get(label.as_str()) else {
                continue;
            };
            // This run may write the file's header again from what is placed here
            // (`aliases_of`), and the next build places it from that one.
            data.record_spec_qualifier(source, q, lib);
            if !data.use_exists(q) {
                data.use_alias(q, lib);
                data.preload_use(q, lib);
            }
        }
        for (label, name, public) in &header.imports {
            let lib = *used
                .get(label.as_str())
                .ok_or_else(|| format!("imports from {label}, which is not loaded"))?;
            match name {
                None => data.import_all(lib, source, *public),
                Some((name, bind)) => {
                    data.import_name(lib, source, name, bind, *public);
                }
            }
        }
        data.preload_use(id, source);
    }
    // `@FR-Op-Conv` — a placed `to_<t>` is a conversion `x as T` looks for, as a parsed one is
    // (the parser sets the flag at the definition): unset, a cast in a file parsed after it
    // skips the lookup and reports an unknown cast.
    if placed_of
        .iter()
        .flatten()
        .any(|&d| declares_conversion(data.def(d)))
    {
        data.user_operator_conversions = true;
    }
    Ok(Placement {
        sources,
        defs: placed_of,
        keys: std::rc::Rc::new(group_keys),
        pending,
        made,
        late_vectors,
    })
}

/// @PLN249 B18 — whether `tp` names a key of a member a lone job builds ([`LATE_MARK`]): what
/// such a type makes (a vector's wrapper, a method on it) waits for [`bind_late`].
#[cfg(feature = "mmap")]
fn holds_late(tp: &Type) -> bool {
    let mut late = false;
    map_type(
        &mut tp.clone(),
        &mut Numbers::plain(
            &mut |m: u32| {
                late |= m != u32::MAX && m & TUPLE_MARK == LATE_MARK;
                m
            },
            &mut |t| t,
        ),
    );
    late
}

/// The store wrapper (`main_vector<T>`) of every vector a placed function's signature names, and
/// of each vector its bodies hold (`vectors`, [`Header::vectors`]).
/// A caller mints a store of that type for a vector it hands over — a work buffer lifted from
/// the callee's body is one of its parameters — and the parse of the callee's body, which
/// made the wrapper in a whole build, does not run when the function is placed.
#[cfg(feature = "mmap")]
/// An element type that names a member of a lone job is left out and answered: [`bind_late`]
/// makes its wrapper once it is bound.
fn make_vector_wrappers(
    data: &mut Data,
    lexer: &mut crate::lexer::Lexer,
    placed: &[u32],
    vectors: &[Type],
) -> Vec<Type> {
    let mut elms: Vec<Type> = Vec::new();
    for &d in placed {
        let def = data.def(d);
        if def.def_type() != crate::data::DefType::Function {
            continue;
        }
        for tp in def
            .attributes()
            .iter()
            .map(|a| &a.typedef)
            .chain([def.returned()])
        {
            tp.any_node(&mut |t| {
                if let Type::Vector(elm, _) = t.base()
                    && !elms.contains(elm)
                {
                    elms.push((**elm).clone());
                }
                false
            });
        }
    }
    for elm in vectors {
        if !elms.contains(elm) {
            elms.push(elm.clone());
        }
    }
    let (late, elms): (Vec<Type>, Vec<Type>) = elms.into_iter().partition(holds_late);
    for elm in &elms {
        data.vector_def(lexer, elm);
    }
    late
}

/// What [`make_tuples`] answers: the generic instances left for the parser to make (each
/// stub's number, its template and its types), and each stub it made a definition for.
#[cfg(feature = "mmap")]
type Made = (Vec<(u32, u32, Vec<Type>)>, HashMap<u32, u32>);

/// The tuples member `header`'s declarations name, made as the parser makes them, and each
/// declaration's tuple mark patched to the tuple's number: innermost first, which is last in
/// the header (a tuple's fields name the tuples inside it after it).
#[cfg(feature = "mmap")]
fn make_tuples(
    data: &mut Data,
    stores: &Stores,
    lexer: &mut crate::lexer::Lexer,
    header: &Header,
    placed: &[u32],
    vectors: &mut [Type],
) -> Result<Made, String> {
    let keys = Keys::new(data, stores);
    let (by_key, _) = definitions_by_key(data, &keys);
    let mut minted: HashMap<u32, u32> = HashMap::new();
    let mut pending = Vec::new();
    for n in (header.own..header.data.definitions()).rev() {
        let mut stub = header.data.def(n).clone();
        let mut stub_body = header.data.body(n).clone();
        let instance = instance_stub(&stub);
        if instance && let Some(&d) = by_key.get(&stub.name) {
            minted.insert(n, d);
            continue;
        }
        if !instance && !made_by_reader(&stub) {
            continue;
        }
        let mut unknown = None;
        map_definition(
            &mut stub,
            &mut stub_body,
            &mut Numbers::plain(
                &mut |m: u32| {
                    if m < header.own {
                        placed[m as usize]
                    } else if let Some(&t) = minted.get(&m) {
                        t
                    } else {
                        let key = &header.data.def(m).name;
                        by_key.get(key).copied().unwrap_or_else(|| {
                            unknown.get_or_insert_with(|| key.clone());
                            u32::MAX
                        })
                    }
                },
                &mut |_| u16::MAX,
            ),
        );
        if let Some(key) = unknown {
            return Err(format!("no definition of {key}"));
        }
        if instance {
            if stub.parent == u32::MAX {
                return Err(format!("no template of {}", stub.name));
            }
            // The parser makes it (`Placement::pending`); its mark stays until then.
            let types = stub.attributes.iter().map(|a| a.typedef.clone()).collect();
            pending.push((n, stub.parent, types));
            continue;
        }
        let d = if let Type::Reference(st, _) = *stub.returned.base() {
            data.nullable_enum_for(lexer, st)
        } else if let Type::Vector(elm, _) = stub.returned.base() {
            data.vector_def(lexer, elm)
        } else {
            let elems: Vec<Type> = stub.attributes.iter().map(|a| a.typedef.clone()).collect();
            data.tuple_def(lexer, &elems)
        };
        if d == u32::MAX {
            return Err(format!("{}: a tuple with an unresolved member", stub.name));
        }
        minted.insert(n, d);
    }
    for &d in placed {
        let mut decl = data.definitions[d as usize].clone();
        let mut decl_body = data.bodies[d as usize].clone();
        map_definition(
            &mut decl,
            &mut decl_body,
            &mut Numbers::plain(
                &mut |m: u32| {
                    if m != u32::MAX && m & TUPLE_MARK == TUPLE_MARK {
                        minted.get(&(m & !TUPLE_MARK)).copied().unwrap_or(m)
                    } else {
                        m
                    }
                },
                &mut |t| t,
            ),
        );
        data.definitions[d as usize] = decl;
        data.bodies[d as usize] = decl_body;
    }
    // A vector a body holds may be of a tuple or a `__nullable<S>` the header made.
    for tp in vectors {
        map_type(
            tp,
            &mut Numbers::plain(
                &mut |m: u32| {
                    if m != u32::MAX && m & TUPLE_MARK == TUPLE_MARK {
                        minted.get(&(m & !TUPLE_MARK)).copied().unwrap_or(m)
                    } else {
                        m
                    }
                },
                &mut |t| t,
            ),
        );
    }
    Ok((pending, minted))
}

/// Each placed declaration's mark of a pending instance (`Placement::pending`) patched to the
/// instance the parser made: `made` holds, per member, the stub's number and the instance.
#[cfg(feature = "mmap")]
pub fn patch_instances(data: &mut Data, placement: &Placement, made: &[(usize, u32, u32)]) {
    for (member, placed) in placement.defs.iter().enumerate() {
        let of: HashMap<u32, u32> = made
            .iter()
            .filter(|(m, _, _)| *m == member)
            .map(|&(_, n, d)| (n, d))
            .collect();
        if of.is_empty() {
            continue;
        }
        for &d in placed {
            let mut decl = data.definitions[d as usize].clone();
            let mut decl_body = data.bodies[d as usize].clone();
            map_definition(
                &mut decl,
                &mut decl_body,
                &mut Numbers::plain(
                    &mut |m: u32| {
                        if m != u32::MAX && m & TUPLE_MARK == TUPLE_MARK {
                            of.get(&(m & !TUPLE_MARK)).copied().unwrap_or(m)
                        } else {
                            m
                        }
                    },
                    &mut |t| t,
                ),
            );
            data.definitions[d as usize] = decl;
            data.bodies[d as usize] = decl_body;
        }
    }
}

/// `header`, read into program `data` as file `source`, against the program's own
/// declarations of that file.  Answers how many declarations were compared.
///
/// # Errors
/// A different count of declarations, the first declaration that differs, or a key the
/// program cannot answer.
pub fn compare(header: &Header, data: &Data, stores: &Stores, source: u16) -> Result<u32, String> {
    // Two programs may order a file's definitions differently: the program's definition of
    // each header declaration is the one with its key.
    let keys = Keys::new(data, stores);
    let ours: HashMap<String, u32> = own_of(data, source)
        .into_iter()
        .map(|d| (keys.def(d), d))
        .collect();
    let theirs: Vec<String> = (0..header.own).map(|i| header_key(header, i)).collect();
    if let Some(k) = theirs.iter().find(|k| !ours.contains_key(*k)) {
        return Err(format!("only in the header: {k}"));
    }
    if ours.len() != theirs.len() {
        let k = ours
            .keys()
            .find(|k| !theirs.contains(k))
            .cloned()
            .unwrap_or_default();
        return Err(format!("only in the program: {k}"));
    }
    let placed: Vec<u32> = theirs.iter().map(|k| ours[k]).collect();
    let back = read(header, data, stores, source, &placed)?;
    for (i, back_decl) in back.iter().enumerate() {
        let text =
            |(d, d_body): Declared| crate::ir_schema::definition_to_json(&comparable(d), &d_body);
        let want = text(declaration_of(data, placed[i]));
        let got = text(back_decl.clone());
        if want != got {
            let at = want
                .char_indices()
                .zip(got.char_indices())
                .find(|((_, a), (_, b))| a != b)
                .map_or_else(|| want.len().min(got.len()), |((p, _), _)| p);
            let around = |s: &str| {
                let start = s.floor_char_boundary(at.saturating_sub(40));
                let end = s.ceil_char_boundary((at + 60).min(s.len()));
                s[start..end].to_string()
            };
            let numbers = |d: &Declared| {
                let mut seen = Vec::new();
                let (mut decl, mut decl_body) = d.clone();
                map_definition(
                    &mut decl,
                    &mut decl_body,
                    &mut Numbers {
                        def: &mut |n| {
                            seen.push(n);
                            n
                        },
                        db_type: &mut |t| t,
                        rows: None,
                    },
                );
                seen
            };
            let named = numbers(&declaration_of(data, placed[i]))
                .into_iter()
                .zip(numbers(back_decl))
                .find(|(a, b)| a != b)
                .map_or(String::new(), |(a, b)| {
                    let key = |n: u32| {
                        if n < data.definitions() {
                            keys.def(n)
                        } else {
                            format!("#{n}")
                        }
                    };
                    format!("\n  the program names {}, the header {}", key(a), key(b))
                });
            return Err(format!(
                "{} differs at {at}:\n  program: {}\n  header:  {}{named}",
                keys.def(placed[i]),
                around(&want),
                around(&got)
            ));
        }
    }
    Ok(back.len() as u32)
}

/// The files whose header a build writes ([`check_all`]): every used file not placed from its
/// header, the program's own only where another file calls into it.
#[must_use]
pub fn written_sources(data: &Data) -> Vec<u16> {
    files_of(data)
        .into_iter()
        .map(|(source, _)| source)
        .filter(|&s| !data.placed_sources.contains(&s) && reachable_from_elsewhere(data, s))
        .collect()
}

/// Can another file reach a declaration of `source`?  The program's own file with `main` and
/// nothing `pub` cannot, and writes no header (@PLN249 B10d); a used file always can.
fn reachable_from_elsewhere(data: &Data, source: u16) -> bool {
    source != crate::data::MAIN_SOURCE
        || (0..data.definitions())
            .any(|d| data.def(d).source == source && data.callable_elsewhere(d))
}

/// [`save`] under a temporary name, each file renamed into place after, the header itself
/// last: a reader in another process maps a whole header or none (@PLN249 B10d).
#[cfg(feature = "mmap")]
fn save_in_place(mut header: Header, path: &str, std_dir: &str) -> std::io::Result<()> {
    let places = places_of(path, std_dir);
    rename_files(&mut header, &|f| places.stored(f));
    let tmp = format!("{path}.{}.tmp", crate::file_access::scratch_tag());
    save(&header, &tmp)?;
    for ext in [".keys", ".dschema"] {
        let from = format!("{tmp}{ext}");
        if crate::file_access::exists(&from) {
            crate::file_access::rename(&from, format!("{path}{ext}"))?;
        }
    }
    crate::file_access::rename(&tmp, path)
}

/// The header switches, for every used file of the program (not the program's own file nor
/// the standard library): `LOFT_WRITE_HEADERS=<dir>` writes `<dir>/<label>.hdr`, and
/// `LOFT_CHECK_HEADERS=<dir>` compares each header found there with this program ([`compare`]),
/// one line per file.
#[cfg(feature = "mmap")]
#[must_use]
pub fn check_all(data: &Data, stores: &Stores, hooks: crate::scopes::FactHooks) -> Vec<String> {
    let write_dir = crate::per_file::write_dir();
    let check_dir = std::env::var("LOFT_CHECK_HEADERS").ok();
    let mut out = Vec::new();
    let files = FileKeys::new(data);
    let mut cx = crate::scopes::FactCx::new(data, stores, hooks);
    let written = written_sources(data);
    let std_dir = data.source_roots(None).std_dir;
    let layouts_text = if write_dir.is_some() && !written.is_empty() {
        crate::program_layouts::layouts_text(data, stores)
    } else {
        String::new()
    };
    // A header is compared with each file named as this program's parse spelled it.
    let spelled: HashMap<String, String> = if check_dir.is_some() {
        files_of(data)
            .into_iter()
            .filter_map(|(source, _)| file_of(data, source))
            .map(|f| (crate::file_access::plain_canonical_str(f), f.to_string()))
            .collect()
    } else {
        HashMap::new()
    };
    for (source, _) in files_of(data) {
        // A key's `::` is no part of a file name on every system.
        let label = files.of(data, source);
        let file = label.replace("::", ".");
        if let Some(dir) = &write_dir
            && written.contains(&source)
        {
            let path = format!("{dir}/{file}.hdr");
            let layouts = format!("{path}.{}", crate::program_layouts::LAYOUTS);
            let asks = format!("{path}.{}", crate::program_asks::ASKS);
            let asks_text = crate::program_asks::text_of(data, &files, source);
            let saved = save_in_place(write_with(&mut cx, source), &path, &std_dir)
                .map_err(|e| e.to_string())
                .and_then(|()| {
                    crate::file_access::write(&layouts, &layouts_text)
                        .and_then(|()| crate::file_access::write(&asks, &asks_text))
                        .map_err(|e| e.to_string())
                });
            if let Err(e) = saved {
                out.push(format!("header {label}: not written: {e}"));
            }
        }
        if let Some(dir) = &check_dir {
            let path = format!("{dir}/{file}.hdr");
            if !crate::file_access::exists(&path) {
                continue;
            }
            let read = load(&path, &std_dir).map(|mut h| {
                rename_files(&mut h, &|f| {
                    spelled.get(f).cloned().unwrap_or_else(|| f.to_string())
                });
                h
            });
            out.push(match read {
                Err(e) => format!("header {label}: not read: {e}"),
                Ok(h) => match compare(&h, data, stores, source) {
                    Ok(n) => format!("header {label}: ok {n}"),
                    Err(e) => format!("header {label}: {e}"),
                },
            });
        }
    }
    // A library process knows its own files alone: the program's process says what is linked.
    if let Some(dir) = &write_dir
        && crate::per_file::unit_ids().is_empty()
        && let Err(e) = crate::program_layouts::store_links(dir, data, stores)
            .and_then(|()| crate::program_fills::store(dir, data, stores))
    {
        out.push(format!("the program's linked types: not written: {e}"));
    }
    out
}

/// @PLN249 — what each written file's parse said, beside its header: `<dir>/<label>.hdr.diag`,
/// one [`DiagEntry::encode_for_cache`] line per diagnostic whose file is that file.  A program
/// that places the header parses no line of the file, so it says them from here
/// ([`placed_diagnostics`]): a build from stored units warns as the build that made them did.
/// Written for every header, empty when the file said nothing, so a placed file never replays
/// what an earlier version of it said.
#[cfg(feature = "mmap")]
pub fn write_diagnostics(data: &Data, entries: &[crate::diagnostics::DiagEntry]) {
    let Some(dir) = crate::per_file::write_dir() else {
        return;
    };
    let files = FileKeys::new(data);
    let canon = |f: &str| crate::file_access::plain_canonical_str(f);
    for source in written_sources(data) {
        let Some(path) = file_of(data, source) else {
            continue;
        };
        let path = canon(path);
        let mut text = String::new();
        for e in entries
            .iter()
            .filter(|e| !e.file.is_empty() && canon(&e.file) == path)
        {
            // Every entry is of this file, which its reader names (`placed_diagnostics`).
            let mut e = e.clone();
            e.file.clear();
            text.push_str(&e.encode_for_cache());
            text.push('\n');
        }
        let label = files.of(data, source).replace("::", ".");
        let _ = crate::file_access::write(format!("{dir}/{label}.hdr.diag"), text);
    }
}

/// The diagnostics the parse of the placed `file` said, as [`write_diagnostics`] kept them beside
/// its header `header` (a path [`header_path`] names); none where there is no record.
#[cfg(feature = "mmap")]
#[must_use]
pub fn placed_diagnostics(header: &str, file: &str) -> Vec<crate::diagnostics::DiagEntry> {
    crate::file_access::read_to_string(format!("{header}.diag"))
        .map(|t| {
            t.lines()
                .filter_map(crate::diagnostics::DiagEntry::decode_from_cache)
                .map(|mut e| {
                    e.file = file.to_string();
                    e
                })
                .collect()
        })
        .unwrap_or_default()
}

/// @PLN249 — the functions a per-file unit leaves out because the C writer refused their reach
/// (`c::emit_per_file`), carried by the header [`check_all`] wrote for their file: each as the
/// fact `c_refuses` with the refusal it answers, and the file's `@api` stamp moved with them.
/// A header says what its file's unit holds: a function it calls bodied and carries no
/// refusal for is in the unit, so a file that calls it links to it, and one whose reach the
/// unit left out is refused where it is reached, as the one-unit build refuses it.  The
/// moved stamp builds again every file that placed the header before.  `answers` holds, by
/// definition, the least refusal its reach holds, as the fact's own computation answers it
/// (`scopes::placed_facts`); a header that carries a refusal for a function already keeps it.
/// Answers what it changed, one line per file, for the per-file trace.
#[cfg(feature = "mmap")]
#[must_use]
pub fn add_c_refusals(data: &Data, answers: &HashMap<u32, String>) -> Vec<String> {
    use std::fmt::Write as _;
    let Some(dir) = crate::per_file::write_dir() else {
        return Vec::new();
    };
    let files = FileKeys::new(data);
    let mut out = Vec::new();
    for source in written_sources(data) {
        let own = own_of(data, source);
        let mut added: Vec<(u32, &str)> = own
            .iter()
            .enumerate()
            .filter_map(|(i, d)| answers.get(d).map(|a| (i as u32, a.as_str())))
            .collect();
        if added.is_empty() {
            continue;
        }
        let path = format!(
            "{dir}/{}.hdr.keys",
            files.of(data, source).replace("::", ".")
        );
        let Ok(text) = crate::file_access::read_to_string(&path) else {
            continue;
        };
        let own_count: u32 = text
            .lines()
            .next()
            .and_then(|l| l.parse().ok())
            .unwrap_or(0);
        let refused_fact = format!(" {} ", crate::scopes::FACT_C_REFUSES);
        let carried: HashSet<u32> = text
            .lines()
            .filter_map(|l| l.strip_prefix("@fact "))
            .filter(|l| l.contains(&refused_fact))
            .filter_map(|l| l.split(' ').next().and_then(|i| i.parse().ok()))
            .collect();
        added.retain(|(i, _)| *i < own_count && !carried.contains(i));
        if added.is_empty() {
            continue;
        }
        let mut facts = String::new();
        for (i, answer) in &added {
            let _ = writeln!(
                facts,
                "@fact {i} {} {}",
                crate::scopes::FACT_C_REFUSES,
                answer.replace(['\n', '\r'], " ")
            );
        }
        let mut keys = String::new();
        for line in text.lines() {
            if let Some(api) = line.strip_prefix("@api ") {
                let api = crate::cache::stable_hash(&[api.as_bytes(), facts.as_bytes()]);
                let _ = writeln!(keys, "@api {api:016x}");
            } else {
                keys.push_str(line);
                keys.push('\n');
            }
        }
        keys.push_str(&facts);
        let tmp = format!("{path}.{}.tmp", crate::file_access::scratch_tag());
        let saved = crate::file_access::write(&tmp, &keys)
            .and_then(|()| crate::file_access::rename(&tmp, &path));
        let label = files.of(data, source);
        out.push(match saved {
            Ok(()) => format!(
                "header {label}: its unit leaves out {} (the C refuses their reach)",
                added
                    .iter()
                    .map(|(i, _)| data.def(own[*i as usize]).original_name().clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            // A header that cannot say what its unit leaves out stands for no unit: without
            // it the file is parsed where it is used, and built again in the next build.
            Err(e) => {
                let hdr = path.strip_suffix(".keys").unwrap_or(&path);
                let _ = crate::file_access::remove_file(hdr);
                let _ = crate::file_access::remove_file(&path);
                format!("header {label}: not written: {e}")
            }
        });
    }
    out
}
