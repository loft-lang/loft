// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): constant collection literals

//! What a constant collection literal writes, field by field: `[Row { flag: true, id: 5 }]`
//! read off the IR into [`ConstField`]s before anything runs.  The bytecode compiler builds
//! the interpreter's constant store from it and the native generator emits the same values,
//! so both match one exhaustive enum; the parser asks [`const_vector_blocker`] why a literal
//! cannot be pre-built.
use crate::data::{Data, DefType, Type, Value};
use crate::data_store::ValueType;
use crate::database::Stores;
use crate::ir_node::IrNode;
use crate::keys::DbRef;

/// One literal field write inside a pre-built constant element: the value, in the terms
/// the store writes it in.
///
/// A dedicated enum rather than [`Value`]: the two writers — `build_const_vectors` here
/// and native codegen's `emit_const_vectors` — then match it EXHAUSTIVELY, so a field
/// kind added on one side cannot be silently dropped by the other.  That is how a
/// `boolean` and a `character` field came to be left out of a constant that was built
/// anyway: `[Row { flag: true, id: 5 }]` read back `flag = false` with `id` correct, and
/// nothing said so (loft#1090).
#[derive(Debug, Clone, PartialEq)]
pub enum ConstField {
    /// `integer`, written at the field's own width.
    Int(i64),
    /// A full-width 64-bit integer literal.
    Long(i64),
    /// A 4-byte signed integer (`i32`, and `integer` at `--width 32`), `OpSetInt4`'s write.
    Int4(i32),
    /// A 4-byte unsigned integer (`u32`), `OpSetInt4Raw`'s write.
    Uint4(u32),
    Float(f64),
    Single(f32),
    /// `boolean`, stored as a 0/1 byte.
    Bool(bool),
    /// `character`, stored as a raw Unicode scalar.
    Char(u32),
    /// `text`, stored in the element's own store and referenced by record number.
    Text(String),
    /// A narrow integer (`u8`, `i16`, `u16`, …): `size` bytes holding `v` against the bias
    /// `min`, written as the setter it came from writes it — `OpSetByte` / `OpSetShortRaw`,
    /// or for a NULLABLE element `OpSetByteNullable` / `OpSetShort`, whose `v: None` is the
    /// null (loft#2240 — a constant declared at a narrow element type is built at it).
    Narrow {
        size: u8,
        min: i32,
        nullable: bool,
        v: Option<i64>,
    },
}

/// One ELEMENT of a vector constant: each literal field write it makes, as
/// `(byte offset within the element, value)`.
///
/// loft#702 — a scalar element makes exactly one write at offset 0, which is why a flat
/// list of values read as "one value per element" for as long as constants held only
/// scalars.  A struct element makes one per FIELD, so `[It { a: 3, b: 4 }]` looked like
/// TWO elements: the vector reported length 2, `b` reappeared as the next element's `a`,
/// and every second field read 0.  Keeping the offset is what tells the two apart.
pub type ConstElement = Vec<(u32, ConstField)>;

/// The longest repeat (`[0; n]`) the constant store pre-builds.  Its elements are written into
/// the program itself, so a longer one is built where it runs.
const MAX_REPEAT: usize = 65536;

/// Walk the Block IR for a vector constant and extract its elements, each with the
/// literal field writes that fill it.
///
/// `Err(reason)` when the initialiser holds anything the const store cannot pre-build —
/// a value only known at run time, a field kind the store cannot be handed, or an
/// element the writes do not describe at all (a nested vector row lives in a store of
/// its own).  The reason is a noun phrase for the declaration's diagnostic to place in a
/// sentence: a constant that cannot be pre-built has no other way to exist, because the
/// use site references the constant store (`OpConstRef`) rather than re-running the
/// initialiser, so an unreported failure here IS a `null` at every use.
///
/// Both writers — the interpreter's `build_const_vectors` and native codegen's
/// `emit_const_vectors` — read THIS, so the two agree on what a constant contains by
/// construction rather than by review.
///
/// # Errors
///
/// The noun phrase naming what the constant store cannot pre-build.
pub fn extract_literal_values_public(
    code: &Value,
    data: &Data,
) -> Result<Vec<ConstElement>, String> {
    extract_literal_values(IrNode::Native(code), data)
}

/// What stops the constant store from pre-building this vector constant, or `None` when
/// nothing does.
///
/// The declaration asks this so it can refuse in the one place the reader can act on —
/// see [`extract_literal_values_public`] for why an unreported failure is a silent
/// `null` rather than a slower constant.
#[must_use]
pub fn const_vector_blocker(code: &Value, data: &Data) -> Option<String> {
    extract_literal_values_public(code, data).err()
}

/// A narrow integer field written by `setter` with bias `min`, folded to the literal the store
/// can write, or `None` for a value only known at run time, one outside the width, or a null
/// for an element that cannot hold one.
fn fold_narrow_field(setter: &str, min: &IrNode, v: &IrNode, data: &Data) -> Option<ConstField> {
    let (size, nullable): (u8, bool) = match setter {
        "OpSetByte" => (1, false),
        "OpSetShortRaw" => (2, false),
        "OpSetByteNullable" => (1, true),
        "OpSetShort" => (2, true),
        _ => return None,
    };
    let Value::Int(min) = min.to_owned_value().unspan().clone() else {
        return None;
    };
    let owned = v.to_owned_value();
    let is_null = match owned.unspan() {
        Value::Null => true,
        Value::Call(d, args) => args.is_empty() && data.def(*d).name() == "OpConvIntFromNull",
        _ => false,
    };
    if is_null {
        return nullable.then_some(ConstField::Narrow {
            size,
            min,
            nullable,
            v: None,
        });
    }
    let v = match crate::const_eval::const_eval(owned.unspan(), data)? {
        Value::Int(n) => i64::from(n),
        Value::Long(n) => n,
        _ => return None,
    };
    // The width's codes from `min` up, less the one a nullable element keeps for its null.
    // The setter's `min` is already the lowest value a NULLABLE element can hold (an `i16?`
    // passes `-32767`), so the reserved code is always the top of the range here.
    let hi = i64::from(min) + if size == 1 { 255 } else { 65535 } - i64::from(nullable);
    (i64::from(min)..=hi)
        .contains(&v)
        .then_some(ConstField::Narrow {
            size,
            min,
            nullable,
            v: Some(v),
        })
}

/// A constant element's value, folded to the literal the store can write, or `None` when
/// it is only known at run time.
///
/// The write OPERATOR decides which literal is admissible, not the value that turns up:
/// a fold can answer a `boolean` for an arithmetic comparison, and writing that through
/// `OpSetInt` would put a byte where an integer belongs.  Asking the operator makes a
/// mismatch a refusal instead of a wrong element.
///
/// Folding matters because a constant element is written the way it is SPELLED, not the
/// way it evaluates: `-5` is `OpMinSingleInt(5)` (loft#955), `BASE + 1` is `OpAddInt`
/// under a span per operand (loft#1090), and `"a" + "b"` is a block that builds its
/// value in a work buffer.  None of them is a literal in the tree, and all three are
/// ordinary things to write in a table of rows.
fn fold_const_field(op: &str, v: &IrNode, data: &Data) -> Option<ConstField> {
    // A character literal is spelled as a conversion of its code point
    // (`OpConvCharacterFromInt(97)`), which is not arithmetic and has no literal form of
    // its own — read the code point straight out of it.
    if op == "OpSetCharacter" {
        let owned = v.to_owned_value();
        let inner = match owned.unspan() {
            Value::Call(d, args)
                if data.def(*d).name() == "OpConvCharacterFromInt" && args.len() == 1 =>
            {
                args[0].unspan().clone()
            }
            other => other.clone(),
        };
        let Value::Int(cp) = inner else { return None };
        return u32::try_from(cp).ok().map(ConstField::Char);
    }
    if op == "OpSetText" {
        return match v.to_owned_value().unspan() {
            Value::Text(t) => Some(ConstField::Text(t.clone())),
            other => crate::const_eval::fold_text_block(other, data).map(ConstField::Text),
        };
    }
    let folded = crate::const_eval::const_eval(v.to_owned_value().unspan(), data)?;
    // loft spells a null as its type's extreme value ([CODE.md](../doc/claude/CODE.md)
    // null sentinels).  A fold that lands on one would pre-build a null the author never
    // wrote — `-2147483648` is not a literal anyone can spell, but wrapping arithmetic
    // reaches it — so refuse instead, which leaves the constant reported rather than
    // quietly absent.
    match (op, folded) {
        ("OpSetInt", Value::Int(n)) if n != i32::MIN => Some(ConstField::Int(i64::from(n))),
        ("OpSetInt", Value::Long(n)) if n != i64::MIN => Some(ConstField::Long(n)),
        // The 4-byte setters keep `i32::MIN` and `u32::MAX` for the null: refused like
        // `i32::MIN` above, and so is a value outside the four bytes.
        ("OpSetInt4", Value::Int(n)) if n != i32::MIN => Some(ConstField::Int4(n)),
        ("OpSetInt4", Value::Long(n)) => i32::try_from(n)
            .ok()
            .filter(|n| *n != i32::MIN)
            .map(ConstField::Int4),
        ("OpSetInt4Raw", Value::Int(n)) => u32::try_from(n).ok().map(ConstField::Uint4),
        ("OpSetInt4Raw", Value::Long(n)) => u32::try_from(n)
            .ok()
            .filter(|n| *n != u32::MAX)
            .map(ConstField::Uint4),
        ("OpSetFloat", Value::Float(f)) if !f.is_nan() => Some(ConstField::Float(f)),
        ("OpSetSingle", Value::Single(f)) if !f.is_nan() => Some(ConstField::Single(f)),
        ("OpSetBoolean", Value::Boolean(b)) => Some(ConstField::Bool(b)),
        _ => None,
    }
}

/// The value a fused scalar append writes, read as the field `setter` writes at offset 0.
fn fused_push_field(setter: &str, op: &IrNode, data: &Data) -> Result<ConstField, String> {
    let args = op.call_args();
    let field = match args.len() {
        2 => fold_const_field(setter, &args.get(1), data),
        // A narrow push carries its bias: `OpPushByte(vector, min, val)`.
        3 => fold_narrow_field(setter, &args.get(1), &args.get(2), data),
        _ => None,
    };
    field.ok_or_else(|| {
        "an element value that is only known at run time, or a field of a kind a \
         constant cannot hold"
            .to_string()
    })
}

/// `OpAppendCopy(vector, n, type)`: the last of `elements` stands `n` times.
fn repeat_last(elements: &mut Vec<ConstElement>, op: &IrNode, data: &Data) -> Result<(), String> {
    let count = match crate::const_eval::const_eval(
        op.call_args().get(1).to_owned_value().unspan(),
        data,
    ) {
        Some(Value::Int(n)) => i64::from(n),
        Some(Value::Long(n)) => n,
        _ => return Err("a repeat count that is only known at run time".to_string()),
    };
    let Some(last) = elements.pop() else {
        return Err("a repeat of no element".to_string());
    };
    let count = usize::try_from(count).unwrap_or(0);
    if count > MAX_REPEAT {
        return Err(format!("a repeat of more than {MAX_REPEAT} elements"));
    }
    elements.resize(elements.len() + count, last);
    Ok(())
}

pub(crate) fn extract_literal_values(
    code: IrNode,
    data: &Data,
) -> Result<Vec<ConstElement>, String> {
    if code.kind() != ValueType::Block {
        return Err("an initialiser that is not a vector literal".to_string());
    }
    let block = code.as_block();
    let mut elements: Vec<ConstElement> = Vec::new();
    // `OpNewRecord` opens an element and `OpFinishRecord` closes it; the field writes
    // between them belong to that element.  A vector literal emits this shape for a
    // scalar element type as well, so there is one rule, not two.
    let new_record_nr = data.def_nr("OpNewRecord");
    let finish_record_nr = data.def_nr("OpFinishRecord");
    // Whether a `OpNewRecord` is currently open.  The block also writes the VECTOR's own
    // header before the first element (its type id, through an `OpSet…` of its own), and
    // those writes belong to no element — the flag is what tells them apart from a field.
    let mut in_element = false;
    for op in block.operators().iter() {
        // A `Set(elm, OpNewRecord(…))` wraps the call, so look through the assignment.
        let op = if op.kind() == ValueType::Set {
            op.set_inner()
        } else {
            op
        };
        if matches!(
            op.kind(),
            ValueType::Loop | ValueType::If | ValueType::Block | ValueType::Insert
        ) {
            return Err("elements a loop or a branch makes".to_string());
        }
        if op.kind() != ValueType::Call {
            continue;
        }
        let fn_nr = op.call_to();
        if fn_nr == new_record_nr {
            elements.push(Vec::new());
            in_element = true;
            continue;
        }
        if fn_nr == finish_record_nr {
            in_element = false;
            continue;
        }
        let name = data.def(fn_nr).name().to_string();
        // A fused scalar append (@PLN157 § V-m, `OpPush<Kind>(vector, val)`) is a whole
        // element in one op: the `OpSet<Kind>` at offset 0 that the three-op form wrote,
        // folded with the open and the close.  Read it as that element, through the same
        // fold and the same refusals.
        if let Some((setter, _)) = crate::parser::FUSED_PUSH_KINDS
            .iter()
            .find(|(_, push)| *push == name)
        {
            elements.push(vec![(0, fused_push_field(setter, &op, data)?)]);
            in_element = false;
            continue;
        }
        // `[a, b; n]`: the last element stands `n` times (`OpAppendCopy(vector, n, type)`).
        if name == "OpAppendCopy" {
            repeat_last(&mut elements, &op, data)?;
            continue;
        }
        if !in_element {
            // What opens the vector writes no element.  Anything else would be an element
            // this builder does not read, so it is refused rather than skipped.
            if name.starts_with("OpSet")
                || matches!(
                    name.as_str(),
                    "OpDatabase" | "OpGetField" | "OpPreAllocVector"
                )
            {
                continue;
            }
            return Err("elements that are only known at run time".to_string());
        }
        // Every field write is an `OpSet…` of at least (record, offset, value).  Anything
        // else inside an element is bookkeeping and carries no field data; an `OpSet…`
        // this builder does not know is a field it cannot write, and falls to the refusal
        // below rather than being dropped.
        let args = op.call_args();
        if !name.starts_with("OpSet") || args.len() < 3 {
            continue;
        }
        let ValueType::Int = args.get(1).kind() else {
            return Err("an element field written at a computed offset".to_string());
        };
        let Value::Int(offset) = args.get(1).to_owned_value() else {
            return Err("an element field written at a computed offset".to_string());
        };
        // A narrow setter carries its bias before the value: `(record, offset, min, val)`.
        let field = if args.len() == 4 {
            fold_narrow_field(&name, &args.get(2), &args.get(3), data)
        } else {
            fold_const_field(&name, &args.get(2), data)
        };
        let Some(field) = field else {
            // Two shapes reach here and one message covers both, because the cure is the
            // same: a value the fold cannot reduce (a call, a field read), and a field
            // whose kind the store cannot be handed through this operator (a reference,
            // an enum payload, a nullable narrow integer).
            return Err(
                "an element value that is only known at run time, or a field of a kind a \
                 constant cannot hold"
                    .to_string(),
            );
        };
        // A write with no element open belongs to no element — the shape is not the one
        // this builder understands, so pre-build nothing rather than guess where the
        // bytes go.
        let Some(current) = elements.last_mut() else {
            return Err("a field write that belongs to no element".to_string());
        };
        current.push((offset as u32, field));
    }
    // An element none of the writes describe (a nested vector row, whose contents live in
    // a store of its own) would be pre-built EMPTY and read back empty.
    if elements.iter().any(Vec::is_empty) {
        return Err("an element the field writes do not describe".to_string());
    }
    if elements.is_empty() {
        return Err("no elements the constant store can build".to_string());
    }
    Ok(elements)
}

/// Write one field of a pre-built constant element at `at` within its record.
/// Each field sits at ITS OWN offset — a scalar element has one write at 0, a struct element one
/// per field (loft#702).  Each arm mirrors the runtime operator in `src/fill.rs`, so a
/// pre-built element holds the same bytes the initialiser would have written.
fn write_const_field(stores: &mut Stores, rec: &DbRef, at: u32, val: &ConstField) {
    match val {
        ConstField::Int(v) => {
            stores.store_mut(rec).set_int(rec.rec, at, *v);
        }
        ConstField::Long(v) => {
            stores.store_mut(rec).set_long(rec.rec, at, *v);
        }
        ConstField::Int4(v) => {
            stores.store_mut(rec).set_i32_raw(rec.rec, at, *v);
        }
        ConstField::Uint4(v) => {
            stores.store_mut(rec).set_u32_raw(rec.rec, at, *v);
        }
        ConstField::Float(v) => {
            stores.store_mut(rec).set_float(rec.rec, at, *v);
        }
        ConstField::Single(v) => {
            stores.store_mut(rec).set_single(rec.rec, at, *v);
        }
        ConstField::Bool(v) => {
            stores
                .store_mut(rec)
                .set_byte(rec.rec, at, 0, i32::from(*v));
        }
        ConstField::Char(v) => {
            stores.store_mut(rec).set_u32_raw(rec.rec, at, *v);
        }
        ConstField::Text(v) => {
            // Mirror the runtime OpSetText path (src/fill.rs::set_text):
            // store the string in the same store as the vector record
            // via set_str(), then write the returned record number
            // into the text field as an int pointer.
            let store = stores.store_mut(rec);
            let s_pos = store.set_str(v);
            store.set_u32_raw(rec.rec, at, s_pos);
        }
        ConstField::Narrow {
            size,
            min,
            nullable,
            v,
        } => {
            // `fold_narrow_field` admitted only a value inside the width, and a
            // null only for a nullable element; `i32::MIN` is the setters' null.
            let v = v.map_or(i32::MIN, |v| i32::try_from(v).unwrap_or(i32::MIN));
            let store = stores.store_mut(rec);
            match (size, nullable) {
                (1, _) => store.set_byte(rec.rec, at, *min, v),
                (_, false) => store.set_i16_raw(rec.rec, at, *min, v),
                (_, true) => store.set_short(rec.rec, at, *min, v),
            };
        }
    }
}

/// Build each vector constant's literal values in a store of its own, as `OpDatabase` +
/// `OpNewRecord` + `OpFinishRecord` would at run time: `stores.const_refs` and
/// `data.definitions[d_nr].const_ref` name them.  The interpreter's compile pass calls it, and
/// so does a backend that reads the program image (@PLN205), which carries the IR but not the
/// stores built from it.
pub fn build_const_vectors(
    stores: &mut Stores,
    data: &mut Data,
    program_store: Option<&(Stores, DbRef)>,
) {
    // One slot per definition: native codegen resolves `OpConstRef` through
    // `stores.const_ref_at_runtime(d_nr)`, the interpreter through its mirror of these.
    stores
        .const_refs
        .resize(data.definitions() as usize, DbRef::NULL);

    for d_nr in 0..data.definitions() {
        if data.def(d_nr).def_type() != DefType::Constant {
            continue;
        }
        // A struct-valued constant is the one element of a constant vector
        // (`@FR-H-ConstRecord`): its body is that vector's literal, its element the struct.
        let elem_tp = match data.def(d_nr).returned() {
            Type::Vector(elem_tp, _) => (**elem_tp).clone(),
            Type::Reference(_, _) => data.def(d_nr).returned().without_deps(),
            _ => continue,
        };
        // @PLN11 G2/M6 — read the const body from the persistent store when
        // present (store-backed), else the native graph.
        let body = match program_store {
            Some((stores, root)) => {
                IrNode::Store(stores, crate::ir_read::def_body_node(stores, *root, d_nr))
            }
            None => IrNode::Native(data.body(d_nr).code()),
        };
        // An `Err` is refused at the declaration (`parse_constant` asks
        // `const_vector_blocker` the same question), so there is nothing to say here —
        // and nothing to build.
        let Ok(values) = extract_literal_values(body, data) else {
            continue;
        };
        // Build the vector in its own store using the normal Stores API.
        // This mirrors what OpDatabase + OpNewRecord + OpFinishRecord do at runtime.
        // Look up the main_vector<T> struct that wraps the vector field.
        let vec_struct_name = data.vector_wrapper_name(&elem_tp);
        let vec_struct_dnr = data.def_nr(&vec_struct_name);
        if vec_struct_dnr == u32::MAX {
            continue;
        }
        let vec_tp = data.def(vec_struct_dnr).known_type();
        // The record in words: its header and the payload's bytes rounded up, as every mint
        // claims it (`State::alloc_record_into`).
        let words = 1 + u32::from(stores.size(vec_tp)).div_ceil(8);
        // Every byte defined (`Store::defined`): the C backend writes this store's words into
        // the unit as they are, so a stale byte would make the unit differ run to run.
        let db = stores.database_defined(words);
        stores
            .store_mut(&db)
            .set_u32_raw(db.rec, 4, u32::from(vec_tp));
        stores.set_default_value(vec_tp, &db);
        let vec_ref = DbRef {
            store_nr: db.store_nr,
            rec: 1,
            pos: 8,
        };
        for element in &values {
            // A scalar `i32` element takes its own four bytes, as `OpPushInt4` appends it: its
            // wrapper is named as `integer`'s is (`main_vector<integer>`), whose elements are
            // eight, so a record claimed through the wrapper would misplace every later one.
            if let [(0, ConstField::Int4(v))] = element.as_slice()
                && matches!(elem_tp.base(), Type::Integer(..))
            {
                stores.append_i32(&vec_ref, *v);
                continue;
            }
            let rec = stores.record_new(&vec_ref, vec_tp, 0);
            for (offset, val) in element {
                write_const_field(stores, &rec, rec.pos + offset, val);
            }
            stores.record_finish(&vec_ref, &rec, vec_tp, 0);
        }
        stores.allocations[db.store_nr as usize].lock_constant();
        // Plan-57 Phase C: pin the const store so `free_named` never frees it
        // (it lives for the whole program).  Replaces the `ref_count = u32::MAX/2`
        // sentinel as the ref-count is removed.
        stores.allocations[db.store_nr as usize].pinned = true;
        data.definitions[d_nr as usize].const_ref = Some(vec_ref);
        stores.const_refs[d_nr as usize] = vec_ref;
    }
}
