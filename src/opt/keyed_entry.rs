// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): the analyses every backend asks

//! `@FR-R-KeyedEntry` — `h += [T{k: key, …}]` written into the entry the key names.
//!
//! The plain form claims a fresh entry (`OpNewRecord`), writes the literal's fields into it,
//! and files it (`OpFinishRecord`), which on a key already present replaces the entry there and
//! releases it: a slot claimed and a slot released per repeated key.  Here the literal's values
//! are evaluated first (STAGED, in program order — the plain form evaluates them while its
//! entry is claimed but not yet filed, and nothing a value can read sees an unfiled entry),
//! then `keyed_entry_ints` / `keyed_entry_text` (stdlib, one `OpStaticCall` on the interpreter;
//! each writer spells it its own way) answers the entry under the key — the existing one, or a
//! fresh one filed where the probe for it ended — and the staged values are written into it.
//! Decided and applied in the IR ([`rewrite_program`]), so every backend runs it; the
//! subscript clause ([`subscript_keys`]) is still the writers'.  `LOFT_TRACE_KEYED_ENTRY=1`
//! names each function rewritten.
//!
//! Admitted when overwriting the entry IS replacing it: a `hash` with one `integer` or `long`
//! key, whose element owns no heap (an overwrite releases nothing, so a replaced text or
//! vector cannot be stranded) and is no member of a linked group (a group's dedup decides per
//! member), every field of the element written by the literal (so an overwrite leaves nothing
//! of the old entry), and the literal's buffer named nowhere else.  The TEXT clause admits one
//! `text` key over an element whose every other field is a plain value: the key is the only
//! heap the element owns, and an overwrite never writes it — the entry found carries the same
//! text, and a fresh one has it written by `Stores::keyed_entry_text` — so nothing is stranded.

use crate::data::{Data, Value};
use crate::database::{Parts, Stores};

/// `LOFT_NO_KEYED_ENTRY=1` — every keyed insert claims, writes and files its entry again.
#[must_use]
pub fn enabled() -> bool {
    static F: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *F.get_or_init(|| !std::env::var("LOFT_NO_KEYED_ENTRY").is_ok_and(|v| v != "0"))
}

/// The setters a literal of a heap-free element writes its fields with.
const SETTERS: &[&str] = &[
    "OpSetBoolean",
    "OpSetByte",
    "OpSetByteNullable",
    "OpSetCharacter",
    "OpSetEnum",
    "OpSetFloat",
    "OpSetInt",
    "OpSetInt4",
    "OpSetInt4Raw",
    "OpSetShort",
    "OpSetShortRaw",
    "OpSetSingle",
];

/// `@FR-R-KeyedEntry`'s SUBSCRIPT clause — `coll[k₁, …] = T{…}`, the `@FR-R-InPlaceLiteral`
/// keyed site whose literal writes its fields with `writes` (each `(setter, byte offset)`):
/// the offsets of the hash's key parts when the entry under the key may be OVERWRITTEN in
/// place of removed and claimed again.
///
/// Admitted when that overwrite IS the replace: `tp` a `hash` keyed by one to four `integer`
/// / `long` parts, whose element owns no heap (nothing an overwrite would strand) and is no
/// member of a linked group (a group's dedup decides per member), and whose every field that
/// is not a key part is a plain value written by the literal through a scalar setter — so an
/// overwrite leaves nothing of the old entry.  A key part needs no write: the entry carries
/// the subscript's key whether it was found or filed, which is what the plain form's
/// `set_key` leaves.
#[must_use]
pub fn subscript_keys(stores: &Stores, tp: u16, writes: &[(&str, u16)]) -> Option<Vec<u16>> {
    if !enabled() || !writes.iter().all(|(op, _)| SETTERS.contains(op)) {
        return None;
    }
    let t = stores.types.get(tp as usize)?;
    let Parts::Hash(c, _) = t.parts else {
        return None;
    };
    if t.keys.is_empty()
        || t.keys.len() > 4
        || !t
            .keys
            .iter()
            .all(|k| matches!(k.type_nr.unsigned_abs(), 1 | 2))
        || stores.is_linked(c)
        || stores.owns_heap(c)
    {
        return None;
    }
    let key_pos: Vec<u16> = t.keys.iter().map(|k| k.position).collect();
    let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
        &stores.types.get(c as usize)?.parts
    else {
        return None;
    };
    let plain = |f: &crate::database::Field| {
        key_pos.contains(&f.position)
            || (stores.types.get(f.content as usize).is_some_and(|t| {
                matches!(
                    t.parts,
                    Parts::Base
                        | Parts::Enum(_)
                        | Parts::Byte(..)
                        | Parts::Short(..)
                        | Parts::Int(..)
                        | Parts::ShortRaw(..)
                        | Parts::IntRaw(..)
                )
            }) && writes.iter().any(|(_, o)| *o == f.position))
    };
    if fields.is_empty() || !fields.iter().all(plain) {
        return None;
    }
    Some(key_pos)
}

/// An admitted insert: statements `first ..= last` of a block are `B = OpNewRecord(coll, tp,
/// fld)`, the literal's field writes through `B`, and `OpFinishRecord(coll, B, tp, fld)`.
pub struct Site<'a> {
    pub coll: &'a Value,
    pub parent_tp: u16,
    pub field: u16,
    /// The values written to the key parts, in the key's part order.
    pub keys: Vec<&'a Value>,
    /// The key is a `text` (the text clause): the entry is answered by `keyed_entry_text`.
    pub text_key: bool,
    /// The field writes, in program order, the key's included.
    pub writes: Vec<&'a Value>,
    pub last: usize,
}

fn name(data: &Data, d: u32) -> &str {
    if (d as usize) < data.definitions.len() {
        data.def(d).name()
    } else {
        ""
    }
}

fn is_var(v: &Value, x: u16) -> bool {
    matches!(v.unspan(), Value::Var(y) if *y == x)
}

fn mentions(v: &Value, x: u16) -> usize {
    let mut n = 0;
    v.walk(&mut |m| {
        if is_var(m, x) {
            n += 1;
        }
    });
    n
}

fn int_of(v: &Value) -> Option<i64> {
    match v.unspan() {
        Value::Int(i) => Some(i64::from(*i)),
        Value::Long(l) => Some(*l),
        _ => None,
    }
}

/// Does `v` assign a variable the collection's path is rooted in?  The plain form evaluates
/// the path at the claim and again at the finish, around the values; staged, it is evaluated
/// once after them, so a value that rebinds it would move the insert.
fn rebinds(v: &Value, roots: &[u16]) -> bool {
    let mut hit = false;
    v.walk(&mut |m| {
        if let Value::Set(x, _) = m
            && roots.contains(x)
        {
            hit = true;
        }
    });
    hit
}

/// The element type a `hash` field (or a `hash` itself, `field` the whole-parent marker) holds,
/// with its one key's position and whether that key is a `text`, when an overwrite of its entry
/// is a replace.
fn heap_free_hash(stores: &Stores, parent_tp: u16, field: u16) -> Option<(u16, Vec<u16>, bool)> {
    if (parent_tp as usize) >= stores.types.len() || stores.key_owner(parent_tp) != parent_tp {
        return None;
    }
    let htp = if field == u16::MAX {
        parent_tp
    } else {
        let Parts::Struct(fields) = &stores.types[parent_tp as usize].parts else {
            return None;
        };
        let f = fields.get(field as usize)?;
        if stores.field_is_group_member(parent_tp, f.position) {
            return None;
        }
        stores.field_type(parent_tp, field)
    };
    let t = stores.types.get(htp as usize)?;
    let Parts::Hash(c, _) = t.parts else {
        return None;
    };
    if stores.is_linked(c) {
        return None;
    }
    // The compound clause: two to four `integer` / `long` parts of a heap-free element.
    if (2..=4).contains(&t.keys.len()) {
        return (t
            .keys
            .iter()
            .all(|k| matches!(k.type_nr.unsigned_abs(), 1 | 2))
            && !stores.owns_heap(c))
        .then(|| (c, t.keys.iter().map(|k| k.position).collect(), false));
    }
    let [k] = &t.keys[..] else {
        return None;
    };
    match k.type_nr.unsigned_abs() {
        1 | 2 if !stores.owns_heap(c) => Some((c, vec![k.position], false)),
        6 if only_heap_is_key(stores, c, k.position) => Some((c, vec![k.position], true)),
        _ => None,
    }
}

/// Is the field at `key_pos` the only heap element type `c` owns — every other field a plain
/// value an overwrite replaces whole?
fn only_heap_is_key(stores: &Stores, c: u16, key_pos: u16) -> bool {
    let Some(Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
        stores.types.get(c as usize).map(|t| &t.parts)
    else {
        return false;
    };
    !fields.is_empty()
        && fields.iter().all(|f| {
            f.position == key_pos
                || stores.types.get(f.content as usize).is_some_and(|t| {
                    matches!(
                        t.parts,
                        Parts::Base
                            | Parts::Enum(_)
                            | Parts::Byte(..)
                            | Parts::Short(..)
                            | Parts::Int(..)
                            | Parts::ShortRaw(..)
                            | Parts::IntRaw(..)
                    )
                })
        })
}

/// Does `op` write a field of the literal: a scalar setter, or the key's text write under the
/// text clause?
fn field_setter(op: &str, text_key: bool) -> bool {
    SETTERS.contains(&op) || (text_key && op == "OpSetText")
}

/// What a literal's field write is to the clause.
enum KeyWrite {
    /// The write of key part `n`.
    Part(usize),
    /// The write of a field that is not a key part.
    Field,
    /// A write the clause declines: a key part written by anything but its setter, or a text
    /// write to a field that is not the key — every other field is a plain value.
    Decline,
}

fn writes_key(op: &str, off: u16, key_pos: &[u16], text_key: bool) -> KeyWrite {
    let key_setter = if text_key { "OpSetText" } else { "OpSetInt" };
    match (key_pos.iter().position(|p| *p == off), op == key_setter) {
        (Some(part), true) => KeyWrite::Part(part),
        (None, _) if op != "OpSetText" => KeyWrite::Field,
        _ => KeyWrite::Decline,
    }
}

const OTHER_SETTER: &str = "a key or a text field written by another setter";

/// A setter's offset operand.
fn offset(a: &[Value]) -> Option<u16> {
    u16::try_from(int_of(a.get(1)?)?).ok()
}

/// Is `buf` bound to a value once in the function and named nowhere outside `run`?
fn buffer_alone(data: &Data, d_nr: u32, buf: u16, run: &[Value]) -> bool {
    let inside: usize = run.iter().map(|o| mentions(o, buf)).sum();
    let mut binds = 0usize;
    data.body(d_nr).code().walk(&mut |n| {
        if let Value::Set(x, v) = n
            && *x == buf
            && !matches!(v.unspan(), Value::Null)
        {
            binds += 1;
        }
    });
    binds == 1 && mentions(data.body(d_nr).code(), buf) == inside
}

const BETWEEN: &str =
    "a statement between the mint and the finish that is no field write of the buffer alone";

/// The insert headed by statement `at` of `ops`, in function `d_nr`, when the clause admits it:
/// `Err(None)` where the statement is no insert into a heap-free hash, and the test that
/// refused one that is.
fn site<'a>(
    ops: &'a [Value],
    at: usize,
    data: &Data,
    stores: &Stores,
    d_nr: u32,
) -> Result<Site<'a>, Option<&'static str>> {
    let Value::Set(buf, mint) = ops[at].unspan() else {
        return Err(None);
    };
    let buf = *buf;
    let Value::Call(d, margs) = mint.unspan() else {
        return Err(None);
    };
    if name(data, *d) != "OpNewRecord" {
        return Err(None);
    }
    let [coll, ptp, fld] = &margs[..] else {
        return Err(None);
    };
    let parent_tp = int_of(ptp)
        .and_then(|t| u16::try_from(t).ok())
        .ok_or(None)?;
    let field = u16::try_from(int_of(fld).ok_or(None)?).unwrap_or(u16::MAX);
    let (content, key_pos, text_key) = heap_free_hash(stores, parent_tp, field).ok_or(None)?;
    let mut key: Vec<Option<&Value>> = vec![None; key_pos.len()];
    // The collection is evaluated once for the entry: a pure path, the place the plain form's
    // claim and finish both name.
    crate::opt::writes::vector_path(data, coll).ok_or(Some("the collection is off a pure path"))?;
    let mut roots: Vec<u16> = Vec::new();
    coll.walk(&mut |m| {
        if let Value::Var(x) = m.unspan() {
            roots.push(*x);
        }
    });
    let mut writes: Vec<&Value> = Vec::new();
    let mut written: Vec<u16> = Vec::new();
    let mut last = None;
    for (j, op) in ops.iter().enumerate().skip(at + 1) {
        match op.unspan() {
            Value::Line(_) => {}
            Value::Call(c, a)
                if name(data, *c) == "OpFinishRecord"
                    && a.get(1).is_some_and(|x| is_var(x, buf)) =>
            {
                let [fin_coll, _, fin_tp, fin_fld] = &a[..] else {
                    return Err(None);
                };
                if fin_coll.unspan() != coll.unspan() || fin_tp != ptp || fin_fld != fld {
                    return Err(None);
                }
                last = Some(j);
                break;
            }
            Value::Call(c, a)
                if field_setter(name(data, *c), text_key)
                    && a.first().is_some_and(|x| is_var(x, buf))
                    && a.iter()
                        .skip(1)
                        .all(|x| mentions(x, buf) == 0 && !rebinds(x, &roots)) =>
            {
                let off = offset(a).ok_or(None)?;
                if written.contains(&off) {
                    return Err(Some("a field written twice"));
                }
                written.push(off);
                match writes_key(name(data, *c), off, &key_pos, text_key) {
                    KeyWrite::Part(part) => key[part] = Some(a.get(2).ok_or(None)?),
                    KeyWrite::Field => {}
                    KeyWrite::Decline => return Err(Some(OTHER_SETTER)),
                }
                writes.push(op);
            }
            _ => return Err(Some(BETWEEN)),
        }
    }
    let last = last.ok_or(None)?;
    let keys: Vec<&Value> = key
        .into_iter()
        .collect::<Option<_>>()
        .ok_or(Some("a part of the key is not written"))?;
    // Every field written, so an overwrite leaves nothing of the entry it lands on.
    let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
        &stores.types.get(content as usize).ok_or(None)?.parts
    else {
        return Err(None);
    };
    if fields.is_empty() || !fields.iter().all(|f| written.contains(&f.position)) {
        return Err(Some("a field of the entry is left unwritten"));
    }
    // The buffer is the literal's alone: outside these statements nothing reads it, and
    // nothing binds it but a null (a `Set` names its variable by number, not as a `Var`) —
    // the mint is its one binding to a value.  Counted, not compared by node, so the answer
    // is the same on a copy of the body (the IR pass rewrites one).
    if !buffer_alone(data, d_nr, buf, &ops[at..=last]) {
        return Err(Some("the buffer is named outside the insert"));
    }
    Ok(Site {
        coll,
        parent_tp,
        field,
        keys,
        text_key,
        writes,
        last,
    })
}

/// A setter's constant operand (an offset, a bias) or a constant value: nothing to stage.
fn constant(v: &Value) -> bool {
    matches!(
        v.unspan(),
        Value::Int(_) | Value::Long(_) | Value::Float(_) | Value::Single(_) | Value::Boolean(_)
    )
}

fn trace() -> bool {
    crate::env_once!(std::env::var("LOFT_TRACE_KEYED_ENTRY").is_ok_and(|v| v != "0"))
}

/// The functions the IR form calls.
struct Calls {
    ints: u32,
    text: u32,
}

/// The temporaries one function's rewrite asks for, numbered from `next` in the order asked.
struct Temps {
    next: u16,
    types: Vec<(crate::data::Type, u16)>,
    /// How many keyed literal assignments (`coll[k] = T{…}`) the subscript clause rewrote.
    subscripts: usize,
}

impl Temps {
    fn add(&mut self, tp: crate::data::Type, scope: u16) -> u16 {
        let v = self.next;
        self.next += 1;
        self.types.push((tp, scope));
        v
    }
}

/// `@FR-R-KeyedEntry` in the IR phase, for every backend: each admitted `c += [T{k: key, …}]`
/// (`site`) becomes its values staged in program order, `B = keyed_entry_ints(c, tp, fld, key…)`
/// (or `keyed_entry_text`) — the entry already under the key, or a fresh one with the key
/// written and filed — and the other fields written into `B`.  A repeated key overwrites its
/// entry where the plain form claimed a record, filed it over the entry and released that one.
/// Answers how many inserts it rewrote.
pub fn rewrite_program(data: &mut Data, stores: &Stores) -> usize {
    if !enabled() {
        return 0;
    }
    let calls = Calls {
        ints: data.def_nr("n_keyed_entry_ints"),
        text: data.def_nr("n_keyed_entry_text"),
    };
    let new_record = data.def_nr("OpNewRecord");
    let set_keyed = data.def_nr("OpSetKeyed");
    if [calls.ints, calls.text, new_record].contains(&u32::MAX) {
        if trace() {
            eprintln!("[keyed-entry] off: a function the IR form is written with is not defined");
        }
        return 0;
    }
    let mut total = 0usize;
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if def.def_type != crate::data::DefType::Function
            || matches!(def_body.code(), Value::Null)
            || def.is_operator()
            || !def.rust().is_empty()
            // A native NAME is no reason to skip: a library export or a compiled stdlib
            // function keeps the loft body a native build emits.
            // A generator's body is a state machine the writers build per yield.
            || matches!(def.returned().base(), crate::data::Type::Iterator(..))
        {
            if trace() && matches!(def.returned().base(), crate::data::Type::Iterator(..)) {
                eprintln!("[keyed-entry] fn={} declined: a generator", def.name());
            }
            continue;
        }
        let mut mints = false;
        def_body.code().walk(&mut |n| {
            if matches!(n, Value::Call(c, _) if *c == new_record || *c == set_keyed) {
                mints = true;
            }
        });
        if !mints {
            continue;
        }
        let _census = crate::rewrite_census::InBody::enter("ir", def.name());
        let mut code = def_body.code().clone();
        let mut temps = Temps {
            next: def_body.variables().count(),
            types: Vec::new(),
            subscripts: 0,
        };
        let n = rewrite(&mut code, data, stores, d, &calls, &mut temps);
        let subscripts = temps.subscripts;
        if n + subscripts == 0 {
            continue;
        }
        let vars = &mut data.bodies[d as usize].variables;
        for (tp, scope) in &temps.types {
            vars.add_unique("ke", tp, *scope);
        }
        data.bodies[d as usize].code = code;
        data.bodies[d as usize].variables.reset_intervals();
        crate::scopes::compute_function_intervals(data, d);
        crate::scopes::assign_function_slots(data, d);
        if trace() {
            eprintln!(
                "[keyed-entry] fn={} {n} insert(s), {subscripts} subscript assignment(s) written into their entry",
                data.def(d).name()
            );
        }
        // @decline-owed: a hash key that is not one to four integer parts or one text that is
        //   the record's only heap, and a linked-group record (`heap_free_hash`); a text key
        //   that is no literal or unrebound local; a generator; the subscript clause; at run
        //   time, a live snapshot or a hash with no table.  The insert's own tests report
        //   (`site`)
        crate::rewrite_census::fired("R-KeyedEntry", n);
        crate::rewrite_census::fired("R-KeyedEntry/subscript", subscripts);
        total += n + subscripts;
    }
    total
}

/// Rewrite every admitted insert in the blocks under `v`.
fn rewrite(
    v: &mut Value,
    data: &Data,
    stores: &Stores,
    d: u32,
    calls: &Calls,
    temps: &mut Temps,
) -> usize {
    let mut n = 0;
    if let Value::Block(bl) | Value::Loop(bl) = v.unspan_mut() {
        let scope = bl.scope;
        let mut i = 0;
        while i < bl.operators.len() {
            if let Some((last, stmts)) =
                replacement(&bl.operators, i, data, stores, d, calls, scope, temps)
            {
                let len = stmts.len();
                bl.operators.splice(i..=last, stmts);
                n += 1;
                i += len;
            } else if let Some(stmts) =
                subscript_replacement(&bl.operators[i], data, stores, d, calls, scope, temps)
            {
                let len = stmts.len();
                bl.operators.splice(i..=i, stmts);
                temps.subscripts += 1;
                i += len;
            } else {
                i += 1;
            }
        }
    }
    v.for_each_child_mut(&mut |c| n += rewrite(c, data, stores, d, calls, temps));
    n
}

/// The statements that replace the insert opened by `ops[at]`, and the index of its last
/// statement, when `site` admits it.
#[allow(clippy::too_many_arguments)]
fn replacement(
    ops: &[Value],
    at: usize,
    data: &Data,
    stores: &Stores,
    d: u32,
    calls: &Calls,
    scope: u16,
    temps: &mut Temps,
) -> Option<(usize, Vec<Value>)> {
    let ke = match site(ops, at, data, stores, d) {
        Ok(ke) => ke,
        Err(why) => {
            if let Some(why) = why {
                crate::rewrite_census::declined_in(
                    "R-KeyedEntry",
                    data.def(d).name(),
                    &format!("{scope}:{at}"),
                    why,
                );
            }
            return None;
        }
    };
    let Value::Set(buf, _) = ops[at].unspan() else {
        return None;
    };
    let buf = *buf;
    // A text key is read where the entry is asked for, after every staged value: a variable
    // or a literal no later value can rebind.
    if ke.text_key {
        let key = ke.keys[0].unspan();
        let after: &[&Value] = ke
            .writes
            .iter()
            .position(|w| matches!(w.unspan(), Value::Call(_, a) if a.get(2).is_some_and(|x| std::ptr::eq(x, ke.keys[0]))))
            .map_or(&[], |p| &ke.writes[p + 1..]);
        let ok = match key {
            Value::Text(_) => true,
            Value::Var(x) => !after.iter().any(|w| rebinds(w, &[*x])),
            _ => false,
        };
        if !ok {
            if trace() {
                eprintln!(
                    "[keyed-entry] fn={} declined: a text key read late",
                    data.def(d).name()
                );
            }
            return None;
        }
    }
    let mut stmts: Vec<Value> = ops[at..=ke.last]
        .iter()
        .filter(|o| matches!(o.unspan(), Value::Line(_)))
        .cloned()
        .collect();
    let mut parts: Vec<Option<Value>> = vec![None; ke.keys.len()];
    let mut writes: Vec<Value> = Vec::new();
    for op in &ke.writes {
        let Value::Call(setter, args) = op.unspan() else {
            return None;
        };
        let part = args
            .get(2)
            .and_then(|a| ke.keys.iter().position(|k| std::ptr::eq(a, *k)));
        let val_tp = data.def(*setter).attributes().last()?.typedef.clone();
        let mut staged = vec![Value::Var(buf)];
        for (i, a) in args.iter().enumerate().skip(1) {
            let keep = constant(a) || (ke.text_key && part.is_some() && i == 2);
            if keep {
                staged.push(a.clone());
            } else {
                let t = temps.add(val_tp.clone(), scope);
                stmts.push(Value::Set(t, Box::new(a.clone())));
                staged.push(Value::Var(t));
            }
        }
        match part {
            Some(p) => parts[p] = staged.get(2).cloned(),
            None => writes.push(Value::Call(*setter, staged)),
        }
    }
    let mut args = vec![
        ke.coll.clone(),
        Value::Int(i32::from(ke.parent_tp)),
        Value::Int(i32::from(ke.field)),
    ];
    let keys: Vec<Value> = parts.into_iter().collect::<Option<_>>()?;
    let call = if ke.text_key {
        args.extend(keys);
        calls.text
    } else {
        args.extend(keys);
        while args.len() < 7 {
            args.push(Value::Int(0));
        }
        calls.ints
    };
    stmts.push(Value::Set(buf, Box::new(Value::Call(call, args))));
    stmts.extend(writes);
    Some((ke.last, stmts))
}

/// `@FR-R-KeyedEntry`'s SUBSCRIPT clause in the IR — `coll[k₁, …] = T{…}` (`OpSetKeyed` over a
/// literal, `keyed_place::site`) on a hash whose integer key parts `subscript_keys` admits: the
/// literal's statements in program order with every non-constant field value staged, then `E =
/// keyed_entry_ints(coll, tp, 65535, k…)` — the entry under the subscript's key, found or
/// filed with every part written — then the non-key fields written into `E`.  A key field's
/// write is dropped: the entry carries the subscript's key either way, as the plain form's
/// `set_key` leaves it (its value still runs where it stood, when it is no constant).  `E` is a
/// fresh variable: the literal's buffer is never minted, so its frees see the null they skip.
fn subscript_replacement(
    stmt: &Value,
    data: &Data,
    stores: &Stores,
    d: u32,
    calls: &Calls,
    scope: u16,
    temps: &mut Temps,
) -> Option<Vec<Value>> {
    let ks = crate::opt::keyed_place::site(stmt, data, d)?;
    let key_pos = subscript_keys(stores, ks.tp, &ks.setters(data))?;
    if key_pos.len() != ks.keys.len() || ks.keys.len() > 4 {
        return None;
    }
    let entry = temps.add(data.body(d).variables().tp(ks.buf).without_deps(), scope);
    let mut stmts: Vec<Value> = Vec::new();
    let mut writes: Vec<Value> = Vec::new();
    for op in &ks.body {
        match op.unspan() {
            Value::Call(setter, args) if args.first().is_some_and(|a| is_var(a, ks.buf)) => {
                let off = u16::try_from(int_of(args.get(1)?)?).ok()?;
                let val_tp = data.def(*setter).attributes().last()?.typedef.clone();
                let key_field = key_pos.contains(&off);
                let mut staged = vec![Value::Var(entry)];
                for a in &args[1..] {
                    if constant(a) {
                        staged.push(a.clone());
                    } else {
                        let t = temps.add(val_tp.clone(), scope);
                        stmts.push(Value::Set(t, Box::new(a.clone())));
                        staged.push(Value::Var(t));
                    }
                }
                if !key_field {
                    writes.push(Value::Call(*setter, staged));
                }
            }
            _ => stmts.push((*op).clone()),
        }
    }
    let mut args = vec![
        ks.coll.clone(),
        Value::Int(i32::from(ks.tp)),
        Value::Int(i32::from(u16::MAX)),
    ];
    args.extend(ks.keys.iter().cloned());
    while args.len() < 7 {
        args.push(Value::Int(0));
    }
    stmts.push(Value::Set(entry, Box::new(Value::Call(calls.ints, args))));
    stmts.extend(writes);
    Some(stmts)
}
