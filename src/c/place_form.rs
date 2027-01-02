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
//! A local link is one or the other too, for the whole function (`FnWriter::store_links`).  So
//! where a link names such a parameter and then a variable (`p = &a; p = &b`), the form keeps
//! that variable in a record of its own, its room: the variable has an address in C and a place
//! in a store, and every link of the function is a place.  The frame around the body makes the
//! record before the call and releases it after ([`Links`], `FnWriter::rooms`).  A link that
//! names two parameters makes both places, within a file as between files.

use super::{CType, Cx, SPLIT_COPY, split_file};
use crate::data::{Data, NarrowSlot, Type, Value};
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

/// The `&` parameters of a plain value of `d`, as a mask.
fn link_params(data: &Data, d: u32) -> u64 {
    let attrs = data.def(d).attributes();
    if attrs.len() > 63 {
        return 0;
    }
    attrs
        .iter()
        .enumerate()
        .filter(|(_, a)| plain_link(&a.typedef))
        .fold(0, |m, (i, _)| m | (1 << i))
}

/// The parameters of `d` that are store places in the form other files call, as a mask: each `&` of
/// a plain value.  A `&text` place has an instance of its own (`parser/store_text.rs`).
fn place_params(data: &Data, d: u32) -> u64 {
    if !data.per_file || matches!(split_file(data, d), None | Some(SPLIT_COPY)) {
        return 0;
    }
    link_params(data, d)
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

/// Which variables and parameters of a function its links join: what one link names at one time
/// or another, all of it a place in a store where any of it is.
pub(crate) struct Links {
    group: Vec<u16>,
    /// The variables a link names, a tuple for its member.
    named: Vec<u16>,
    /// The members of tuples a link names as a field of a narrow type, which is not how the C
    /// tuple holds them.
    members: Vec<(u16, u16, Type)>,
}

/// A variable a link names, in a record of the form's own.
pub(crate) enum Room {
    /// The C variable lies there as it is.
    Whole,
    /// It is read and written as a field of its narrow type.
    Field,
    /// One member of the tuple does, and the tuple itself stays where it was.
    Member(Member),
}

/// A member of a tuple that lies in a store as a field of its narrow type.
pub(crate) struct Member {
    pub i: u16,
    get: &'static str,
    set: &'static str,
    min: String,
}

impl Member {
    fn of(i: u16, tp: &Type, c: CType) -> Option<Member> {
        let (get, set, min) = place_ops(tp, c)?;
        let min = min.map_or(String::new(), |m| format!(", {}", super::body::c_long(m)));
        Some(Member { i, get, set, min })
    }

    pub(crate) fn read(&self, place: &str) -> String {
        format!("{}(cx, {place}, 0{})", self.get, self.min)
    }

    pub(crate) fn write(&self, place: &str, value: &str) -> String {
        format!("{}(cx, {place}, 0{}, {value});", self.set, self.min)
    }
}

/// Is the field of a store that a link to `tp` names the C value itself?
fn lies_whole(tp: &Type, c: CType) -> bool {
    NarrowSlot::of_type(tp).is_none() && (c == CType::Int || !matches!(tp.base(), Type::Integer(_)))
}

impl Links {
    pub(crate) fn of(data: &Data, d: u32) -> Links {
        let vars = data.body(d).variables();
        let mut links = Links {
            group: (0..vars.count()).collect(),
            named: Vec::new(),
            members: Vec::new(),
        };
        data.body(d).code().walk(&mut |v| {
            let Value::Set(var, x) = v else { return };
            if let Type::RefVar(tp) = vars.tp(*var).base()
                && plain_link(vars.tp(*var))
                && crate::scopes::link_set_repoints(data, vars, *var, x)
            {
                links.bind(data, vars, (*var, tp), x);
            }
        });
        links
    }

    /// Link `to` takes its place from `x`: everything `x` may name is joined with it.
    fn bind(&mut self, data: &Data, vars: &Function, to: (u16, &Type), x: &Value) {
        let all = |w: &mut Self, args: &[Value]| {
            for a in args {
                w.bind(data, vars, to, a);
            }
        };
        match x.unspan() {
            Value::Var(v) if plain_link(vars.tp(*v)) => self.join(to.0, *v),
            Value::Call(d, args) => {
                let def = data.def(*d);
                match (def.name(), args.as_slice()) {
                    ("OpCreateStack", [Value::Var(v)]) => {
                        self.join(to.0, *v);
                        self.named.push(*v);
                    }
                    ("OpCreateStack", [Value::TupleGet(v, i)]) => {
                        self.join(to.0, *v);
                        if lies_whole(to.1, CType::Int) {
                            self.named.push(*v);
                        } else {
                            self.members.push((*v, *i, to.1.clone()));
                        }
                    }
                    ("OpVarRef", _) => all(self, args),
                    _ if def.returned_ref && plain_link(def.returned()) => {
                        let p = match def.returned_ref_param {
                            u16::MAX => 0,
                            p => usize::from(p),
                        };
                        all(self, args.get(p..=p).unwrap_or_default());
                    }
                    _ => {}
                }
            }
            Value::CallRef(_, args) => all(self, args),
            _ => {}
        }
    }

    fn join(&mut self, a: u16, b: u16) {
        let (old, new) = (self.group[b as usize], self.group[a as usize]);
        for g in &mut self.group {
            if *g == old {
                *g = new;
            }
        }
    }

    /// The variables, and members of tuples, that need a room where the links `places` are places
    /// in a store, each once.
    pub(crate) fn rooms(
        &self,
        cx: &Cx,
        vars: &Function,
        shapes: &[CType],
        places: &[u16],
    ) -> Vec<(u16, Room)> {
        let here = |v: u16| {
            let of = |p: &u16| self.group[*p as usize] == self.group[v as usize];
            places.iter().any(of)
        };
        let mut out: Vec<(u16, Room)> = Vec::new();
        for &v in self.named.iter().filter(|&&v| here(v)) {
            let c = shapes[v as usize];
            if out.iter().any(|(o, _)| *o == v) {
                continue;
            }
            if matches!(c, CType::Tuple(_)) || lies_whole(vars.tp(v), c) {
                out.push((v, Room::Whole));
            } else if place_ops(vars.tp(v), c).is_some() {
                out.push((v, Room::Field));
            }
        }
        for (v, i, tp) in self.members.iter().filter(|(v, ..)| here(*v)) {
            let known = |(o, r): &(u16, Room)| o == v && matches!(r, Room::Member(m) if m.i == *i);
            if out.iter().any(known) {
                continue;
            }
            if let CType::Tuple(id) = shapes[*v as usize]
                && let Some(c) = cx.tuple_shapes(id).get(*i as usize)
                && let Some(m) = Member::of(*i, tp, *c)
            {
                out.push((*v, Room::Member(m)));
            }
        }
        out
    }
}

impl Cx<'_> {
    /// The store places a call hands `d`, which is handed `places` of its parameters so: all of
    /// them where its body is not `seen`, and else those its links join with one of `places`.
    pub(crate) fn places_handed(&self, d: u32, places: u64, seen: bool) -> u64 {
        let form = self.place_form(d);
        if places == 0 || (form != 0 && !seen) {
            return places | form;
        }
        let params = link_params(self.data, d);
        if params & !places == 0 {
            return places;
        }
        let mut memo = self.place_joins.borrow_mut();
        let joins = memo.entry(d).or_insert_with(|| {
            let links = Links::of(self.data, d);
            let args = self.data.body(d).variables().arguments();
            args.iter().map(|&a| links.group[a as usize]).collect()
        });
        let in_mask = |m: u64, i: usize| i < 64 && m >> i & 1 != 0;
        (0..joins.len())
            .filter(|&i| in_mask(params, i))
            .filter(|&i| (0..joins.len()).any(|o| in_mask(places, o) && joins[o] == joins[i]))
            .fold(places, |m, i| m | 1 << i)
    }
}
