// Copyright (c) 2027 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @F21 — References `&T`: a `&` parameter of a plain value, handed over between files
//! (`@FR-B-Ref-Uniform`).
//!
//! Such a parameter is a C pointer to the caller's variable, and a field or an element is no
//! such address: its store may move while the callee runs.  A function handed one is written a
//! second time, with a store place for that parameter (`spell_twin`'s `_pl`).  Within a file
//! each call asks for the form it needs.  A file built apart does not see the callee's body, so
//! between files there is ONE such form: every `&` parameter of a plain value is a store place.
//! The file the function stands in writes it, whether or not a call is known there.  A caller
//! that hands a variable beside a field puts that variable in a record of its own for the call
//! (`Cx::spill`), and releases that record itself, always.
//!
//! A local link is one or the other too, for the whole function (`FnWriter::store_links`).  So a
//! function with a link that may name a handed place and a variable (`p = &a; p = &b`) has no such
//! form, nor has one that hands its place on to it ([`carries_none`]).  Its header says so, and a
//! call in another file that hands it a field is refused by name.

use super::{CType, Cx, SPLIT_COPY, split_file};
use crate::data::{Data, NarrowSlot, Type, Value};
use crate::scopes::{FACT_NO_PLACE_FORM, placed_fact};
use crate::twins::TwinKey;
use crate::variables::Function;

/// The C statements around a call that hands variables over as store places.
pub(crate) struct Spill {
    pub before: Vec<String>,
    pub after: Vec<String>,
}

/// One variable of a call to hand over as a store place.
pub(crate) struct Spilled<'t> {
    /// The address of the variable: `&v1_x`, or a link the caller holds.
    pub address: String,
    pub tp: &'t Type,
    /// The C variable the place goes to.
    pub place: String,
}

/// The C functions that read and write a place of type `tp`, and the `min` a biased one takes:
/// what `FnWriter::link_access` reads and writes a link through.
fn place_ops(tp: &Type, c: CType) -> Option<(&'static str, &'static str, Option<i64>)> {
    if let Some(n) = NarrowSlot::of_type(tp) {
        let min = Some(i64::from(n.min));
        return Some(match n.get_op() {
            "OpGetByte" => ("loft_get_byte", "loft_set_byte_v", min),
            "OpGetByteNullable" => ("loft_get_byte_nullable", "loft_set_byte_nullable", min),
            "OpGetShort" => ("loft_get_short", "loft_set_short", min),
            "OpGetShortRaw" | "OpGetShortFull" => ("loft_get_short_raw", "loft_set_short_raw", min),
            "OpGetInt4" if c == CType::Int32 => ("loft_get_int4_32", "loft_set_int4_32", None),
            "OpGetInt4" => ("loft_get_int4", "loft_set_int4", None),
            "OpGetInt4Raw" => ("loft_get_int4_raw", "loft_set_int4_raw", None),
            "OpGetInt4Full" => ("loft_get_int4_full", "loft_set_int4_raw", None),
            _ => return None,
        });
    }
    Some(match tp.base() {
        Type::Integer(_) => ("loft_get_int", "loft_set_int", None),
        Type::Character => ("loft_get_char", "loft_set_char", None),
        Type::Single => ("loft_get_single", "loft_set_single", None),
        Type::Float => ("loft_get_float", "loft_set_float", None),
        Type::Boolean => ("loft_get_bool", "loft_set_byte", None),
        Type::Enum(_, false, _) => ("loft_get_enum", "loft_set_byte", None),
        _ => return None,
    })
}

/// Is `tp` a link to a plain value, one C holds in a variable of its own?
fn plain_link(tp: &Type) -> bool {
    matches!(tp.base(), Type::RefVar(t) if place_ops(t, CType::Int).is_some())
}

/// The `&` parameters of a plain value of `d`, as a mask, where `d` stands in a file of its own.  A
/// `&text` place has an instance of its own (`parser/store_text.rs`).
fn link_params(data: &Data, d: u32) -> u64 {
    let attrs = data.def(d).attributes();
    if attrs.len() > 63 || !data.per_file || matches!(split_file(data, d), None | Some(SPLIT_COPY))
    {
        return 0;
    }
    attrs
        .iter()
        .enumerate()
        .filter(|(_, a)| plain_link(&a.typedef))
        .fold(0, |m, (i, _)| m | (1 << i))
}

/// The parameters of `d` that are store places in the form other files call, as a mask: each `&` of
/// a plain value, or 0 where `d` has no such form.
fn place_params(data: &Data, d: u32) -> u64 {
    let places = link_params(data, d);
    if places != 0 && carries_none(data, d) {
        0
    } else {
        places
    }
}

/// Has `d` no form that takes its links as store places ([`FACT_NO_PLACE_FORM`])?
#[must_use]
pub fn carries_none(data: &Data, d: u32) -> bool {
    let places = link_params(data, d);
    places != 0 && refuses(data, d, places, &mut std::collections::HashSet::new())
}

/// Can `d` not be written with the store places `places`: a link of it may name one of them and a
/// variable, or it hands one on to a function that cannot take it?  A function value may run any
/// function, so a place handed to one counts as well.
fn refuses(
    data: &Data,
    d: u32,
    places: u64,
    asked: &mut std::collections::HashSet<(u32, u64)>,
) -> bool {
    if let Some(said) = placed_fact(data, d, FACT_NO_PLACE_FORM) {
        return said.is_some();
    }
    let body = data.body(d);
    if !asked.insert((d, places)) || *body.code() == Value::Null {
        return false;
    }
    let links = Links::of(data, d, places);
    if links.mixed {
        return true;
    }
    let mut hit = false;
    body.code().walk(&mut |v| {
        if hit {
            return;
        }
        match v {
            Value::CallRef(_, args) => {
                hit = args
                    .iter()
                    .any(|a| links.hands_place(data, body.variables(), a));
            }
            Value::Call(callee, args) => {
                let attrs = data.def(*callee).attributes();
                let mut handed = (0u64, 0u64);
                for (i, (a, attr)) in args.iter().zip(attrs).enumerate().take(63) {
                    if plain_link(&attr.typedef) {
                        handed.0 |= 1 << i;
                        if links.hands_place(data, body.variables(), a) {
                            handed.1 |= 1 << i;
                        }
                    }
                }
                if handed.1 != 0 {
                    // Between files every link of the callee is a place; within one, each that is.
                    let apart = link_params(data, *callee);
                    let near = data.def(d).position.file == data.def(*callee).position.file;
                    let places = if apart == 0 || near { handed.1 } else { apart };
                    hit = refuses(data, *callee, places, asked);
                }
            }
            _ => {}
        }
    });
    hit
}

/// What the links of one function name: links that take their place from one another name the
/// same places, and stand in one group.
struct Links {
    group: Vec<u16>,
    place: Vec<bool>,
    mixed: bool,
}

impl Links {
    fn of(data: &Data, d: u32, places: u64) -> Links {
        let vars = data.body(d).variables();
        let mut group: Vec<u16> = (0..vars.count()).collect();
        let mut named: Vec<u16> = Vec::new();
        data.body(d).code().walk(&mut |v| {
            // (A plain value on the right is written through the link, and binds nothing.)
            let Value::Set(var, value) = v else { return };
            if !plain_link(vars.tp(*var)) || matches!(value.unspan(), Value::Var(_)) {
                return;
            }
            let mut from = Vec::new();
            if names_variable(data, vars, value, &mut from) {
                named.push(*var);
            }
            for l in from {
                let (old, new) = (group[l as usize], group[*var as usize]);
                group
                    .iter_mut()
                    .filter(|g| **g == old)
                    .for_each(|g| *g = new);
            }
        });
        let mut place = vec![false; group.len()];
        for (i, &a) in vars.arguments().iter().enumerate().take(64) {
            if places & (1 << i) != 0 {
                place[group[a as usize] as usize] = true;
            } else if plain_link(vars.tp(a)) {
                named.push(a);
            }
        }
        let mixed = named.iter().any(|&v| place[group[v as usize] as usize]);
        Links {
            group,
            place,
            mixed,
        }
    }

    /// Does the argument `a` name one of the handed places?
    fn hands_place(&self, data: &Data, vars: &Function, a: &Value) -> bool {
        let mut from = Vec::new();
        names_variable(data, vars, a, &mut from);
        from.iter()
            .any(|&l| self.place[self.group[l as usize] as usize])
    }
}

/// What the place expression `x` names: each link it goes through is added to `links`; true where
/// it names a variable.
fn names_variable(data: &Data, vars: &Function, x: &Value, links: &mut Vec<u16>) -> bool {
    match x.unspan() {
        Value::Var(v) => {
            if plain_link(vars.tp(*v)) {
                links.push(*v);
            }
            false
        }
        Value::Call(d, args) => {
            let def = data.def(*d);
            match def.name() {
                "OpCreateStack" => true,
                "OpVarRef" => args.iter().any(|a| names_variable(data, vars, a, links)),
                _ if def.returned_ref && plain_link(def.returned()) => {
                    let p = if def.returned_ref_param == u16::MAX {
                        0
                    } else {
                        usize::from(def.returned_ref_param)
                    };
                    def.attributes()
                        .get(p)
                        .is_some_and(|a| plain_link(&a.typedef))
                        && args
                            .get(p)
                            .is_some_and(|a| names_variable(data, vars, a, links))
                }
                _ => false,
            }
        }
        Value::CallRef(f, args) => {
            matches!(vars.tp(*f).base(), Type::Function(_, ret, ..) if plain_link(ret))
                && args
                    .iter()
                    .filter(|a| names_variable(data, vars, a, links))
                    .count()
                    > 0
        }
        _ => false,
    }
}

/// Why a call may not hand a store place to `d`, a function of another file.
pub(crate) fn refused(data: &Data, d: u32) -> Option<String> {
    (link_params(data, d) != 0 && carries_none(data, d)).then(|| {
        format!(
            "a field or an element handed to {} of another file, which names it and a variable by one link",
            data.def(d).original_name()
        )
    })
}

/// The C name of the form of `d` its file writes for the others, where there is one.
pub(crate) fn name(data: &Data, d: u32) -> Option<String> {
    let places = place_params(data, d);
    (places != 0).then(|| super::spell_twin(data, &TwinKey::from_places(d, places)))
}

impl Cx<'_> {
    /// The parameters that are store places in the form of `d` its file writes for the others, as a
    /// mask, or 0 for no such form.
    pub(crate) fn place_form(&self, d: u32) -> u64 {
        if self.split_units.get() {
            place_params(self.data, d)
        } else {
            0
        }
    }

    /// [`refused`], in a build of files apart.
    pub(crate) fn place_refused(&self, d: u32) -> Option<String> {
        self.split_units
            .get()
            .then(|| refused(self.data, d))
            .flatten()
    }
}

/// What stands around a call that hands `vars` over as store places: a record of the call's
/// own (`rec`), each variable written to its slot before it and read back after it.  Two
/// links to one variable share a slot, as they share the variable.
pub(crate) fn spill(rec: &str, vars: &[(Spilled, CType)]) -> Result<Spill, String> {
    let mut before = vec![
        format!("{rec} = loft_ref_null(cx);"),
        format!("loft_database(cx, &{rec}, {});", 8 * vars.len()),
    ];
    let mut after = Vec::new();
    for (i, (v, c)) in vars.iter().enumerate() {
        let (get, set, min) = place_ops(v.tp, *c).ok_or("a variable of no place kind")?;
        let mut at = format!("loft_field(cx, {rec}, {})", 8 * i);
        for (o, oc) in vars[..i].iter().rev() {
            let apart = v.address.starts_with('&') && o.address.starts_with('&');
            if v.address == o.address {
                at.clone_from(&o.place);
            } else if c == oc && !apart {
                at = format!("{} == {} ? {} : {at}", v.address, o.address, o.place);
            }
        }
        let (p, a) = (&v.place, &v.address);
        let min = min.map_or(String::new(), |m| format!(", {}", super::body::c_long(m)));
        before.push(format!("{p} = {at};"));
        before.push(format!("{set}(cx, {p}, 0{min}, *({a}));"));
        after.push(format!("*({a}) = {get}(cx, {p}, 0{min});"));
    }
    after.push(format!("loft_free_ref(cx, {rec});"));
    Ok(Spill { before, after })
}
