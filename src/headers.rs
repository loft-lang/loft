// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @PLN249 B2 — a used file's header: its declarations as an image `Data`, every number in
//! it local to the header, and the one mapping that takes it back into a program.
//!
//! A header holds the file's own definitions first, numbered from zero, with their bodies
//! left out ([`declaration`]); then one STUB per outside definition they name, whose `name`
//! is that definition's key ([`def_key`]), so an outside name is a definition number like any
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
use std::collections::HashMap;

/// The source number a header gives its own definitions.
const HEADER_SOURCE: u16 = 2;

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
#[must_use]
pub fn declaration(def: &Definition) -> Definition {
    let mut d = def.clone();
    d.code = Value::Null;
    d.variables = crate::variables::Function::new(&def.name, "");
    d
}

/// The key of definition `d` in `data`: its file's label, its parent's name where it has one
/// (two enums of one file may each have a variant `Dot`), and its name.
#[must_use]
pub fn def_key(data: &Data, d: u32) -> String {
    let def = data.def(d);
    let label = data.source_label(def.source);
    if def.parent != u32::MAX && def.parent < data.definitions() {
        format!("{label}::{}::{}", data.def(def.parent).name, def.name)
    } else {
        format!("{label}::{}", def.name)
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
    let own: Vec<u32> = (0..data.definitions())
        .filter(|&d| data.def(d).source == source)
        .collect();
    let local: HashMap<u32, u32> = own
        .iter()
        .enumerate()
        .map(|(i, &d)| (d, i as u32))
        .collect();
    let names = TypeNames::new(data, stores);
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
                type_keys.push(names.key(t));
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
        defs.push(stub(data, s));
    }
    let mut header = Data::new();
    header.definitions = defs;
    header.set_source_labels([(HEADER_SOURCE, data.source_label(source))]);
    Header {
        data: header,
        own: own.len() as u32,
        type_keys,
    }
}

/// An outside definition as a header names it: its key as its name, nothing else.
fn stub(data: &Data, d: u32) -> Definition {
    let def = data.def(d);
    let mut s = declaration(def);
    s.name = def_key(data, d);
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

/// The header's own declarations in the numbering of program `data`: own definition `i` is
/// placed at `placed[i]` and its source is `source`; a stub is the program's definition of
/// its key and a type key the program's type of it.
///
/// # Errors
/// The first key the program has no definition or type for.
pub fn read(
    header: &Header,
    data: &Data,
    stores: &Stores,
    source: u16,
    placed: &[u32],
) -> Result<Vec<Definition>, String> {
    let mut by_key: HashMap<String, u32> = HashMap::new();
    for d in 0..data.definitions() {
        by_key.entry(def_key(data, d)).or_insert(d);
    }
    let names = TypeNames::new(data, stores);
    let mut types: HashMap<String, u16> = HashMap::new();
    for t in 0..u16::try_from(stores.types.len()).unwrap_or(u16::MAX) {
        types.entry(names.key(t)).or_insert(t);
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
            by_key.get(key).copied().unwrap_or_else(|| {
                missing.borrow_mut().get_or_insert_with(|| key.clone());
                u32::MAX
            })
        };
        let mut type_fn = |t: u16| {
            let key = &header.type_keys[usize::from(t - BASE_TYPES)];
            types.get(key).copied().unwrap_or_else(|| {
                missing.borrow_mut().get_or_insert_with(|| key.clone());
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
        Some(key) => Err(format!("no definition of {key}")),
        None => Ok(out),
    }
}

/// Save `header` as `path`, an image bundle the self-hosted loader reads too (`load::load` of
/// `lib/loft_ir`), and `path.keys`: its own count, then its type keys, one per line.
///
/// # Errors
/// The file system's.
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
    let placed: Vec<u32> = (0..data.definitions())
        .filter(|&d| data.def(d).source == source)
        .collect();
    if placed.len() != header.own as usize {
        return Err(format!(
            "{} declarations in the header, {} in the program",
            header.own,
            placed.len()
        ));
    }
    let back = read(header, data, stores, source, &placed)?;
    for (i, decl) in back.iter().enumerate() {
        let want = crate::ir_schema::definition_to_json(&declaration(data.def(placed[i])));
        let got = crate::ir_schema::definition_to_json(decl);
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
            return Err(format!(
                "{} differs at {at}:\n  program: {}\n  header:  {}",
                def_key(data, placed[i]),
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
    for (source, label) in data.source_label_pairs() {
        if let Some(dir) = &write_dir {
            let path = format!("{dir}/{label}.hdr");
            if let Err(e) = save(&write(data, stores, source), &path) {
                out.push(format!("header {label}: not written: {e}"));
            }
        }
        if let Some(dir) = &check_dir {
            let path = format!("{dir}/{label}.hdr");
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
