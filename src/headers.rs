// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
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

use crate::data::{Data, Definition, Type, Value};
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
];

/// The two kinds of number a declaration holds that move between programs.
pub(crate) struct Numbers<'a> {
    /// A definition number: a type's definition, a call's target, a parent.
    pub def: &'a mut dyn FnMut(u32) -> u32,
    /// A database type number: a definition's `known_type`, an enum value's type.
    pub db_type: &'a mut dyn FnMut(u16) -> u16,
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

/// Every definition and database type number inside expression `v`: a call's target, a
/// function reference's, an enum value's type, and the types a block, a function reference
/// and a nested node carry.  A variable number is the function's own and stays.
pub(crate) fn map_value(v: &mut Value, m: &mut Numbers) {
    match v {
        Value::Call(d, _) => m.def_nr(d),
        Value::Enum(_, t) => m.type_nr(t),
        Value::FnRef(d, _, tp) => {
            if let Ok(mut n) = u32::try_from(*d) {
                m.def_nr(&mut n);
                *d = i32::try_from(n).unwrap_or(-1);
            }
            map_type(tp, m);
        }
        Value::Block(bl) | Value::Loop(bl) => map_type(&mut bl.result, m),
        _ => {}
    }
    v.for_each_child_mut(&mut |c| map_value(c, m));
}

/// Every number definition `def` holds as a declaration ([`declaration`]).
pub(crate) fn map_definition(def: &mut Definition, m: &mut Numbers) {
    m.def_nr(&mut def.parent);
    m.def_nr(&mut def.closure_record);
    m.def_nr(&mut def.instance_of);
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
///
/// A hidden parameter (a work or result buffer, `__ref_<n>`) is named by its position: its
/// name is the body's local it was promoted from, which depends on the order the body was
/// built in — two programs reaching a callee before or after its caller number the caller's
/// buffers differently — while a caller fills it by position and no call can name it.
#[must_use]
pub fn declaration(def: &Definition) -> Definition {
    let mut d = def.clone();
    d.code = Value::Null;
    d.variables = crate::variables::Function::new(&def.name, "");
    for (i, a) in d.attributes.iter_mut().enumerate() {
        if a.hidden && a.name.starts_with("__ref_") {
            d.attr_names.remove(&a.name);
            a.name = format!("__hidden_{i}");
            d.attr_names.insert(a.name.clone(), i);
        }
    }
    d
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
        for (source, label) in data.source_label_pairs() {
            let key = data
                .source_file(source)
                .and_then(package_key)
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

/// `file`'s package name and its path inside the package's source directory (the directory
/// of the manifest's `entry`), `::`-joined without `.loft`; the entry file itself is the
/// package's name alone.  `None` with no `loft.toml` in the eight directories above it.
fn package_key(file: &str) -> Option<String> {
    let path = std::path::Path::new(file);
    let mut dir = path.parent()?;
    for _ in 0..8 {
        let manifest = dir.join("loft.toml");
        if crate::file_access::is_file(&manifest) {
            let m = crate::manifest::read_manifest(&manifest.to_string_lossy())?;
            let name = m.name?;
            let entry = m.entry.unwrap_or_else(|| format!("src/{name}.loft"));
            let base = dir.join(std::path::Path::new(&entry).parent()?);
            let rel = crate::file_access::with_extension(path.strip_prefix(&base).ok()?, "");
            let tail: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            let tail = tail.join("::");
            return Some(if tail == name {
                name
            } else {
                format!("{name}::{tail}")
            });
        }
        dir = dir.parent()?;
    }
    None
}

/// A definition spelled from other types (`vector<Layout>`, `__nullable<LoopVar>`): minted by
/// whichever file names it first, so it belongs to no file.
fn spelled(def: &Definition) -> bool {
    def.name.contains('<')
}

/// A definition the program makes from what its own calls need — a spelled type, a generic's
/// instance (`i_4text_t_6vector_contains`), a function's copy for one call shape
/// (`rewrite@cp4`), and what such a definition holds: another program makes others, so no
/// file's header holds it.
fn per_program(data: &Data, d: u32) -> bool {
    let def = data.def(d);
    spelled(def)
        || def.is_instance()
        || data.twins.origin_of(d) != d
        // A variant of such an enum (`Null` of `__nullable<LoopVar>`) is made with it.
        || (def.parent < data.definitions() && def.parent != d && per_program(data, def.parent))
}

/// The definitions file `source` declares, in the program's order: what its header holds.
#[must_use]
pub fn own_of(data: &Data, source: u16) -> Vec<u32> {
    (0..data.definitions())
        .filter(|&d| data.def(d).source == source && !per_program(data, d))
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
        let label = self.files.of(self.data, def.source);
        if def.parent != u32::MAX && def.parent < self.data.definitions() {
            format!("{label}::{}::{}", self.data.def(def.parent).name, def.name)
        } else {
            format!("{label}::{}", def.name)
        }
    }

    /// The key of database type `t` ([`TypeNames::key`] over the file keys).
    #[must_use]
    pub fn ty(&self, t: u16) -> String {
        self.names.key(t)
    }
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
}

/// The header of file `source` of a compiled program.
#[must_use]
pub fn write(data: &Data, stores: &Stores, source: u16) -> Header {
    let own = own_of(data, source);
    let local: HashMap<u32, u32> = own
        .iter()
        .enumerate()
        .map(|(i, &d)| (d, i as u32))
        .collect();
    let keys = Keys::new(data, stores);
    let mut stubs: Vec<u32> = Vec::new();
    let mut stub_of: HashMap<u32, u32> = HashMap::new();
    let mut type_keys: Vec<String> = Vec::new();
    let mut type_of: HashMap<u16, u16> = HashMap::new();
    let mut defs: Vec<Definition> = Vec::new();
    for &d in &own {
        let mut decl = declaration(data.def(d));
        let mut def_fn = |n: u32| {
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
            &mut Numbers {
                def: &mut def_fn,
                db_type: &mut type_fn,
            },
        );
        decl.source = HEADER_SOURCE;
        defs.push(decl);
    }
    for &s in &stubs {
        defs.push(stub(data, &keys, s));
    }
    let mut header = Data::new();
    header.definitions = defs;
    header.set_source_labels([(HEADER_SOURCE, keys.files.of(data, source))]);
    Header {
        data: header,
        own: own.len() as u32,
        type_keys,
    }
}

/// An outside definition as a header names it: its key as its name, nothing else.
fn stub(data: &Data, keys: &Keys, d: u32) -> Definition {
    let def = data.def(d);
    let mut s = declaration(def);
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
    s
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
) -> Result<Vec<Definition>, String> {
    let keys = Keys::new(data, stores);
    let (by_key, shared) = definitions_by_key(data, &keys);
    let mut types: HashMap<String, u16> = HashMap::new();
    for t in 0..u16::try_from(stores.types.len()).unwrap_or(u16::MAX) {
        types.entry(keys.ty(t)).or_insert(t);
    }
    let missing: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
    let mut out = Vec::new();
    for i in 0..header.own {
        let mut decl = header.data.def(i).clone();
        let mut def_fn = |n: u32| {
            if n < header.own {
                return placed[n as usize];
            }
            let key = &header.data.def(n).name;
            if shared.contains(key) {
                missing
                    .borrow_mut()
                    .get_or_insert_with(|| format!("two definitions share the key {key}"));
                return u32::MAX;
            }
            by_key.get(key).copied().unwrap_or_else(|| {
                missing
                    .borrow_mut()
                    .get_or_insert_with(|| format!("no definition of {key}"));
                u32::MAX
            })
        };
        let mut type_fn = |t: u16| {
            let key = &header.type_keys[usize::from(t - BASE_TYPES)];
            types.get(key).copied().unwrap_or_else(|| {
                missing
                    .borrow_mut()
                    .get_or_insert_with(|| format!("no type {key}"));
                u16::MAX
            })
        };
        map_definition(
            &mut decl,
            &mut Numbers {
                def: &mut def_fn,
                db_type: &mut type_fn,
            },
        );
        decl.source = source;
        out.push(decl);
    }
    match missing.into_inner() {
        Some(why) => Err(why),
        None => Ok(out),
    }
}

/// Save `header` as `path`, an image bundle the self-hosted loader reads too (`load::load` of
/// `lib/loft_ir`), and `path.keys`: its own count, then its type keys, one per line.
///
/// # Errors
/// The file system's.
#[cfg(feature = "mmap")]
pub fn save(header: &Header, path: &str) -> std::io::Result<()> {
    crate::ir_store::save_bundle(&header.data, &Stores::new(), path)?;
    let mut keys = format!("{}\n", header.own);
    for k in &header.type_keys {
        keys.push_str(k);
        keys.push('\n');
    }
    crate::file_access::write(format!("{path}.keys"), keys)
}

/// The header [`save`] wrote as `path`.
///
/// # Errors
/// The file system's, or a keys file that does not start with the own count.
#[cfg(feature = "mmap")]
pub fn load(path: &str) -> std::io::Result<Header> {
    let (data, _) = crate::ir_read::open_bundle(path)?;
    let keys = crate::file_access::read_to_string(format!("{path}.keys"))?;
    let mut lines = keys.lines();
    let own = lines
        .next()
        .and_then(|l| l.parse().ok())
        .ok_or_else(|| std::io::Error::other(format!("{path}.keys: no own count")))?;
    Ok(Header {
        data,
        own,
        type_keys: lines.map(str::to_string).collect(),
    })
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
    for (i, decl) in back.iter().enumerate() {
        let want =
            crate::ir_schema::definition_to_json(&comparable(declaration(data.def(placed[i]))));
        let got = crate::ir_schema::definition_to_json(&comparable(decl.clone()));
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
            let numbers = |d: &Definition| {
                let mut seen = Vec::new();
                let mut decl = d.clone();
                map_definition(
                    &mut decl,
                    &mut Numbers {
                        def: &mut |n| {
                            seen.push(n);
                            n
                        },
                        db_type: &mut |t| t,
                    },
                );
                seen
            };
            let named = numbers(&declaration(data.def(placed[i])))
                .into_iter()
                .zip(numbers(decl))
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

/// The header switches, for every used file of the program (not the program's own file nor
/// the standard library): `LOFT_WRITE_HEADERS=<dir>` writes `<dir>/<label>.hdr`, and
/// `LOFT_CHECK_HEADERS=<dir>` compares each header found there with this program ([`compare`]),
/// one line per file.
#[cfg(feature = "mmap")]
#[must_use]
pub fn check_all(data: &Data, stores: &Stores) -> Vec<String> {
    let write_dir = std::env::var("LOFT_WRITE_HEADERS").ok();
    let check_dir = std::env::var("LOFT_CHECK_HEADERS").ok();
    let mut out = Vec::new();
    let files = FileKeys::new(data);
    for (source, _) in data.source_label_pairs() {
        // A key's `::` is no part of a file name on every system.
        let label = files.of(data, source);
        let file = label.replace("::", ".");
        if let Some(dir) = &write_dir {
            let path = format!("{dir}/{file}.hdr");
            if let Err(e) = save(&write(data, stores, source), &path) {
                out.push(format!("header {label}: not written: {e}"));
            }
        }
        if let Some(dir) = &check_dir {
            let path = format!("{dir}/{file}.hdr");
            if !crate::file_access::exists(&path) {
                continue;
            }
            out.push(match load(&path) {
                Err(e) => format!("header {label}: not read: {e}"),
                Ok(h) => match compare(&h, data, stores, source) {
                    Ok(n) => format!("header {label}: ok {n}"),
                    Err(e) => format!("header {label}: {e}"),
                },
            });
        }
    }
    out
}
