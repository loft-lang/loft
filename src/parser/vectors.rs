// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

use super::expressions::{build_nested_tuple_assign, extract_nested_tuple_lhs};
use super::left_values::{IN_ITEMS, IN_RECORD};
use super::{
    Argument, DefType, Function, Level, Parser, ToString, Type, Value, diagnostic_format, v_block,
    v_if, v_loop, v_set,
};
use crate::data::Deps;
pub(crate) use crate::data::{is_collection, is_keyed};
use crate::type_schema::StoreTypeOf;

/// The neutral record type of a captured fn-ref's closure half (loft#1869).
pub(crate) const FN_RECORD: &str = "__fn_record";

/// The narrow-integer element KIND of a vector element type, with the `min` its ops take —
/// `None` for a wide (8-byte) element and for anything that is not an integer.
///
/// `@FR-L-Narrow` — the width comes from `byte_width` (through `vector_narrow_width`), the ONE
/// range→width home, exactly as the index READ (`get_val`) derives it.  Keying on
/// `forced_size` alone made an element declared `integer limit(10, 255)` answer `None`, so
/// its write fell back to a wide `OpSetInt` that never applied the `- min` ENCODE the 1-byte
/// `OpGetByte` read decodes with — every element read back exactly `lo` too high.
///
/// `narrow_vec` stays keyed on `forced_size`: it does not pick the WIDTH, it picks the
/// raw-vs-full ENCODING for a 2-byte element (`ShortRaw` for a `u16`-style alias,
/// `ShortFull` for a range that merely fits), and the storage side
/// (`Data::narrow_vector_content`) registers the matching Part.
fn narrow_elm_kind(elm_tp: &Type) -> Option<crate::data::NarrowSlot> {
    // A nullable narrow element (`vector<u8?>`) reserves a sentinel, so it needs the
    // nullable store op — a raw `OpSetByte` would write null's low byte `0`,
    // indistinguishable from the value 0.  A SPARE-code element (`limit(-100, 100) size(1)`)
    // has the same shape one step over and used to miss it: the answer came from
    // `NarrowIntKind` directly, which knows a width and a nullability and nothing about the
    // code a declared range keeps back, so storing an already-null value into an element
    // wrote `0` — `v: vector<Spare8> = [r]` with `r` null read `0` and `v[0] == null` was
    // false, on BOTH backends.
    //
    // `data::NarrowSlot::of_slot` is the ONE home for which ops a store place takes
    // (`@FR-L-Narrow-Enc`), and this is its third caller beside `Parser::get_val` and
    // `Parser::set_field_check`: an element is a store place like the other two, and the
    // question it asks is the same one.
    let (spec, nullable) = match elm_tp {
        Type::Integer(spec) => (*spec, false),
        Type::Optional(inner) => match &**inner {
            Type::Integer(spec) => (*spec, true),
            _ => return None,
        },
        _ => return None,
    };
    let narrow_vec = spec.forced_size.is_some() && spec.vector_narrow_width(nullable).is_some();
    let n = spec.vector_narrow_width(nullable)?;
    Some(crate::data::NarrowSlot::of_slot(
        n, nullable, narrow_vec, &spec,
    ))
}

/// The store op that writes one NARROW-integer vector element — a `vector<u8>`, `<u16>`, or a
/// 4-byte `integer` subtype, nullable or not.  `None` for any other element type, leaving the
/// caller on its wide `set_field` / `OpSetInt` path.
///
/// Every site that BUILDS a vector routes its element write through here — the concrete
/// literal, append and slice through [`Parser::narrow_elm_set`], and a GENERIC body's
/// `out += [v]` through the monomorph rewrite (`primitive_setter_call`) — so the store op is
/// the exact twin of the index READ for each width and nullability: `OpSetByte` /
/// `OpSetShortRaw` / `OpSetInt4` for raw elements, `OpSetByteNullable` / `OpSetShort` for
/// nullable ones.  A site that misses it emits the wide 8-byte `OpSetInt` into a 1-byte
/// slot, so one write covers eight element slots: a setter keyed on the ALIAS def's
/// `forced_size` wrote every narrow element of a generic `vector<T>` eight bytes wide (`200 0`
/// for two `u8`s).
pub(crate) fn narrow_elm_write(
    elm_tp: &Type,
    elm: Value,
    val: &Value,
    data: &crate::data::Data,
) -> Option<Value> {
    let slot = narrow_elm_kind(elm_tp)?;
    let d = data.def_nr(slot.set_op());
    if d == u32::MAX {
        return None;
    }
    let pos = Value::Int(0);
    Some(if slot.kind.takes_min() {
        Value::Call(d, vec![elm, pos, Value::Int(slot.min), val.clone()])
    } else {
        Value::Call(d, vec![elm, pos, val.clone()])
    })
}

/// The read twin of [`narrow_elm_write`]: the element slot `code` unpacked at the width and
/// encoding its type stores, for a GENERIC body's `v[i]` (`wrap_vector_get_val`).  `None` for
/// a wide element, which reads through `OpGetInt`.
pub(crate) fn narrow_elm_read(
    elm_tp: &Type,
    code: Value,
    data: &crate::data::Data,
) -> Option<Value> {
    let slot = narrow_elm_kind(elm_tp)?;
    let d = data.def_nr(slot.get_op());
    if d == u32::MAX {
        return None;
    }
    let pos = Value::Int(0);
    Some(if slot.kind.takes_min() {
        Value::Call(d, vec![code, pos, Value::Int(slot.min)])
    } else {
        Value::Call(d, vec![code, pos])
    })
}

// Lambda and vector expression parsing.

/// Which argument of an element read is its INDEX, for the ops that have one.
///
/// The two families differ in arity — `OpGetVector(r, size, index)` carries the element size
/// and `OpVectorRef(r, index)` does not — so the position is per op and not per family.
/// Reading it off the wrong one is not a wrong PLACE, because a missing argument declines,
/// but it is a place not named: the read then keeps pointing at the destination being built.
/// Each nullable peer reads at the same position as the op it mirrors.
pub(super) fn element_index_arg(name: &str) -> Option<usize> {
    match name {
        "OpGetVector" | "OpGetVectorNullable" => Some(2),
        "OpVectorRef" | "OpVectorRefNullable" => Some(1),
        _ => None,
    }
}

/// One step of a PLACE — what `s.f`, `v[0]` and `v[i]` each contribute to the identity of the
/// location a build is assigned to, so *"is this read the destination?"* is an equality.
///
/// A nullable element read is the same place as a plain one, which is why both spellings
/// normalise to the element steps rather than carrying the op.  An element step is admitted
/// only for an index one statement cannot change — a constant, or a variable, since no
/// expression inside a single statement rewrites one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PlaceStep {
    Field(i32),
    ElemConst(i32),
    ElemVar(u16),
    Capture(i32),
    /// A member of a tuple local.
    Member(u16),
}

/// Where a nested `fn`'s parameter list opens, as [`Parser::nested_fns`] keys it.
pub(super) fn nested_fn_key(at: &crate::lexer::Position) -> (String, u32, u32) {
    (at.file.as_str().to_string(), at.line, at.pos)
}

/// The most parts a literal may have for their answers to be held in temps of the frame.
const STAGED_PARTS: usize = 32;

impl Parser {
    /// The store op that writes one NARROW-integer vector element the concrete build sites
    /// emit — [`narrow_elm_write`] with the element in a local; see its doc for the contract.
    pub(crate) fn narrow_elm_set(&mut self, elm_tp: &Type, elm: u16, val: &Value) -> Option<Value> {
        narrow_elm_write(elm_tp, Value::Var(elm), val, &self.data)
    }

    /// Refuse a vector concatenation whose operands are not vectors of one element type
    /// (`@FR-Col-Concat`).
    ///
    /// `OpAppendVector` copies element BYTES: it is handed the destination's element
    /// type and never learns the source's, so it cannot re-encode: a float read as an
    /// integer, a number as a text's place in the store.  An element that is never absent
    /// joins a list whose elements may be, where the two are stored alike; the other way
    /// round puts a `null` in a list that has none.  `u8` and `integer` are two types here
    /// too: `vector<u8> + vector<integer>` type-checked and then copied
    /// 8-byte elements into 1-byte slots — `[1,250] + [7,8]` answered `[1,250,7,0]`, and
    /// `vector<u8> + vector<i8>` answered `[1,250,123,133]` for `[-5,5]` because the two
    /// offsets differ.  Nothing reported it.
    ///
    /// Refusing rather than converting follows the scalar rule: `@FR-I-Narrow` makes a
    /// narrowing explicit (`as`), and every mixed concat is a
    /// narrowing in one direction or the other at the element level.  A literal append
    /// (`v += [9]`) is unaffected — the literal is already built in the destination's
    /// encoding — and so is any concat of two vectors of one type.
    fn refuse_mixed_elements(&mut self, dest_tp: &Type, part_tp: &Type) {
        if self.first_pass {
            return;
        }
        let Type::Vector(dest_c, _) = dest_tp.base() else {
            return;
        };
        let (Type::Vector(src_c, _) | Type::Iterator(src_c, ..)) = part_tp.base() else {
            return;
        };
        let unresolved = |t: &Type| t.any_node(&mut |n| n.is_unknown());
        if unresolved(dest_c) || unresolved(src_c) {
            return;
        }
        let int_of = |t: &Type| match t.base() {
            Type::Integer(spec) => Some((*spec, matches!(t, Type::Optional(_)))),
            _ => None,
        };
        let may_be_absent = |t: &Type| matches!(t, Type::Optional(_));
        let (Some((d_spec, d_null)), Some((s_spec, s_null))) = (int_of(dest_c), int_of(src_c))
        else {
            if !dest_c.base().is_equal(src_c.base())
                || (may_be_absent(src_c) && !may_be_absent(dest_c))
            {
                self.refuse_unlike_elements(dest_tp, part_tp);
            }
            return;
        };
        let (d_w, s_w) = (d_spec.byte_width(d_null), s_spec.byte_width(s_null));
        // The offset only encodes anything at a narrow width; a wide element stores the
        // value raw, so two 8-byte specs of different ranges share one encoding.
        let offset_differs =
            d_w <= 4 && d_spec.part_min(d_w, d_null) != s_spec.part_min(s_w, s_null);
        if d_w == s_w && !offset_differs {
            if s_null && !d_null {
                self.refuse_unlike_elements(dest_tp, part_tp);
            }
            return;
        }
        let how = if d_w == s_w {
            format!("both store their elements in {d_w} byte(s), but at different offsets")
        } else {
            format!("one stores its elements in {d_w} byte(s) and the other in {s_w}")
        };
        diagnostic!(
            self.lexer,
            Level::Error,
            "cannot concatenate `{}` with `{}` — {how}, and a concatenation copies element \
             BYTES, so the copied values would be wrong.  Append element by element \
             instead, which converts each value: `for x in <source> {{ <dest> += [x]; }}` \
             — with the checked cast inside the brackets if that step narrows \
             (`[(x as u8?) ?? 0]`)",
            dest_tp.source_name(&self.data),
            part_tp.source_name(&self.data),
        );
    }

    fn refuse_unlike_elements(&mut self, dest_tp: &Type, part_tp: &Type) {
        // A slice stands for the list it reads.
        let part_tp = match part_tp.base() {
            Type::Iterator(elem, ..) => Type::Vector(elem.clone(), crate::data::Deps::none()),
            _ => part_tp.clone(),
        };
        diagnostic!(
            self.lexer,
            Level::Error,
            "cannot concatenate `{}` with `{}` — a vector holds elements of one type.  Append \
             element by element instead, `for x in <source> {{ <dest> += [x]; }}`, with the \
             conversion or the default for a `null` inside the brackets",
            dest_tp.source_name(&self.data),
            part_tp.source_name(&self.data),
        );
    }

    /// May the destination `orig_var` of a concatenation ADOPT its first operand `code` (of
    /// type `tp`) — take that operand's store as its own and append the rest into it, with no
    /// copy?  `@FR-Col-Concat`: `a + b` is a NEW vector and neither operand changes, so the
    /// adopt is sound only when nothing else can see the store and the write replaces the
    /// destination.  Three ways it is not:
    ///
    /// - the operand is not fresh — a view of a vector something else holds (`h[i]`, `g.v`,
    ///   a borrowing call): adopting it appends into that vector;
    /// - the destination is an element slot, which never owns a store (its `inline_ref` marker):
    ///   adopting re-points the slot's handle and leaves the element itself empty;
    /// - the write is a `+=`: adopting REPLACES what the destination already held.
    ///
    /// And a fourth (`@FR-I-Comp`): the operand READS the destination — itself or a
    /// local viewing its store (`out = out[0..n] + [g]`, `out = src[0..len(out)] + [g]`).  The
    /// destination then names the operand's per-site buffer, which the next run of the same
    /// site resets before the operand reads, so in a loop the read saw the vector being built
    /// and only the last pass's elements survived.  A copy reads what the destination held when
    /// the statement began.
    fn concat_may_adopt(&self, code: &Value, tp: &Type, orig_var: u16) -> bool {
        let appending = orig_var == self.assign_target && !self.assign_replaces;
        let reads_destination = code.reads_var(orig_var)
            || self
                .vars
                .store_viewers(orig_var)
                .into_iter()
                .any(|w| code.reads_var(w));
        !self.vars.is_inline_ref(orig_var)
            && !self.is_amp_vector_local(orig_var)
            && !appending
            && !reads_destination
            && self.value_is_fresh(code, tp)
    }

    /// The chain of [`Self::parse_append_vector`] continued in the FIELD its first operand was
    /// built into (`elms`): each later operand appended there, read before the build.
    fn append_into_field(
        &mut self,
        tp: &Type,
        parts: &[(Value, Type)],
        dest: &Value,
        elms: &mut Vec<Value>,
        rec_tp: i32,
    ) -> Vec<Value> {
        // `@FR-E-Asgn-Compound`, `@FR-I-Comp` — the first operand is built straight into the
        // field, so a later operand that reads the field reads what it held before the
        // statement: a snapshot taken ahead of the build, the reads renamed onto it, as a
        // literal reading its own destination does (loft#2402).
        let mut vals: Vec<Value> = parts.iter().map(|(v, _)| v.clone()).collect();
        let snapshot = {
            let mut refs: Vec<&mut Value> = vals.iter_mut().collect();
            self.snapshot_read_destination(
                u16::MAX,
                dest,
                false,
                true,
                &tp.content(),
                &mut refs,
                false,
            )
        };
        let mut ops = snapshot.unwrap_or_default();
        // The field's clear goes after the snapshot (`build_snapshot_len`): it leads the
        // first operand's own snapshot, if that literal took one.
        let lead = self.build_snapshot_len.min(elms.len());
        // An operand that reads the field under another name (`x[0]!.w`, `x[i].w`, a loop
        // variable over `x`) is no read a rename finds: it is copied ahead of the clear.
        let mut copies = Vec::new();
        if !self.first_pass && !crate::keys::guarded_holder_unnamed() {
            for val in &mut vals {
                if self.reads_destination_by_another_name(dest, &tp.content(), &[&*val]) {
                    let copy = self.vector_copy_of(tp, val, &Value::Int(rec_tp), &mut copies);
                    *val = Value::Var(copy);
                }
            }
        }
        self.build_snapshot_len += ops.len() + copies.len();
        ops.extend(elms.drain(..lead));
        ops.append(&mut copies);
        ops.append(elms);
        for ((_, part_tp), val) in parts.iter().zip(&vals) {
            self.refuse_mixed_elements(tp, part_tp);
            ops.push(self.cl(
                "OpAppendVector",
                &[dest.clone(), val.clone(), Value::Int(rec_tp)],
            ));
        }
        ops
    }

    /// `@FR-E-Asgn-Compound` — `t.0 += [7] + [8]`: the first operand is built straight into the
    /// member, so each later one is appended there too, read before the build where it reads the
    /// tuple.  A vector made of the whole chain would hold what the member held, and the member
    /// would then be appended to itself.  `None` where `code` is no literal built into a member.
    fn append_after_tuple_literal(
        &mut self,
        code: &mut Value,
        tp: &Type,
        parts: &[(Value, Type)],
        rec_tp: i32,
    ) -> Option<Type> {
        let Value::Block(bl) = code.unspan_mut() else {
            return None;
        };
        let Some(Value::Var(acc)) = bl.operators.last().map(Value::unspan) else {
            return None;
        };
        let acc = *acc;
        // The bind stands behind what the literal's own items read of the member.
        let (bind, place) =
            bl.operators
                .iter()
                .enumerate()
                .find_map(|(at, o)| match o.unspan() {
                    Value::Set(w, place) if *w == acc => Some((at, place)),
                    _ => None,
                })?;
        let root = extract_nested_tuple_lhs(place)?.root;
        let rec = Value::Int(rec_tp);
        let (mut before, mut after) = (Vec::new(), Vec::new());
        for (val, part_tp) in parts {
            self.refuse_mixed_elements(tp, part_tp);
            let val = if !self.first_pass && val.reads_var(root) {
                Value::Var(self.vector_copy_of(tp, val, &rec, &mut before))
            } else {
                val.clone()
            };
            after.push(self.cl("OpAppendVector", &[Value::Var(acc), val, rec.clone()]));
        }
        let end = bl.operators.len() - 1;
        bl.operators.splice(end..end, after);
        let first = bind + 1;
        bl.operators.splice(first..first, before);
        Some(tp.clone())
    }

    /// loft#2407 — `[]` answered where only another arm names its element: an empty vector of
    /// `tp` in a store of its own, as a typed empty literal is built.
    pub(crate) fn empty_vector_value(&mut self, tp: &Type) -> Value {
        let tp = tp.without_deps();
        let vec = self.create_unique("vec", &tp);
        let mut ls = self.vector_db(&tp.content(), vec);
        let res = self.vars.tp(vec).clone();
        ls.push(Value::Var(vec));
        v_block(ls, res, "Vector")
    }

    /// Is the concatenation `code + …` into the `&vector` `orig_var` a value of its own,
    /// built in a fresh vector?  `@FR-B-Ref-Write` — one that does not start with the
    /// destination (`walls = other + [w]`, `walls += a + b`) reads the destination as it was,
    /// and the statement then replaces what the caller sees (`=`, `assign_refvar_vector`'s
    /// clear and refill) or appends to it (`+=`).  Built into the destination it was refused.
    /// A literal first operand is already built into the destination (`Value::Insert`) and
    /// stays there; `copy_out_destination_reads` copies out the operands after it that read
    /// the destination before the clear.  `LOFT_NO_AMP_CONCAT_VALUE=1` refuses again.
    fn amp_concat_is_a_value(&self, code: &Value, orig_var: u16) -> bool {
        orig_var != u16::MAX
            && matches!(self.vars.tp(orig_var).base(), Type::RefVar(t) if matches!(t.base(), Type::Vector(_, _)))
            && !matches!(code.unspan(), Value::Var(x) if *x == orig_var)
            && !matches!(code, Value::Insert(_))
            && !crate::env_once!(std::env::var_os("LOFT_NO_AMP_CONCAT_VALUE").is_some())
    }

    /// The operands of `v += code + parts` with every one that reads `v` replaced by a copy
    /// made first (the copies go on `ls`).  `@FR-E-Asgn-Compound` reduces the right side to a
    /// value before the write, and `@FR-Col-Concat` makes `a + b` a new vector, but the
    /// concatenation is built straight into `v`: read after the build started, an operand
    /// sees `v` half-built (`v += v + [7]` gave `[1, 2, 7]`).  A first operand that IS `v`
    /// appends its copy.  Any other statement keeps its operands.
    fn copy_out_compound_reads(
        &mut self,
        code: &Value,
        tp: &Type,
        parts: &[(Value, Type)],
        orig_var: u16,
        rec_tp: i32,
        ls: &mut Vec<Value>,
    ) -> Vec<(Value, Type)> {
        let mut own: Vec<(Value, Type)> = parts.to_vec();
        if self.first_pass || orig_var == u16::MAX || self.append_dest != orig_var {
            return own;
        }
        let rec = Value::Int(rec_tp);
        for (val, _) in &mut own {
            if self.value_may_read_vector_place(orig_var, val) {
                let tmp = self.vector_copy_of(tp, val, &rec, ls);
                *val = Value::Var(tmp);
            }
        }
        if matches!(code.unspan(), Value::Var(x) if *x == orig_var) {
            let tmp = self.vector_copy_of(tp, code, &rec, ls);
            ls.push(self.cl(
                "OpAppendVector",
                &[Value::Var(orig_var), Value::Var(tmp), rec],
            ));
        }
        own
    }

    /// `@FR-O-Detach` — an operand of `code + parts` that reads the local this value replaces
    /// reads a copy taken ahead of the mint (`g = if c { [8] } else { g + [i] }` in a loop,
    /// loft#3679).  Answers the copy's statements.
    fn snapshot_joined(
        &mut self,
        elm_tp: &Type,
        code: &mut Value,
        parts: &mut [(Value, Type)],
    ) -> Vec<Value> {
        let mut reads: Vec<&mut Value> = vec![code];
        reads.extend(parts.iter_mut().map(|(part, _)| part));
        self.snapshot_replaced_local(elm_tp, &mut reads, false)
    }

    pub(crate) fn parse_append_vector(
        &mut self,
        code: &mut Value,
        tp: &Type,
        parts: &[(Value, Type)],
        orig_var: u16,
        dest: Option<&Value>,
    ) -> Type {
        if self.amp_concat_is_a_value(code, orig_var) {
            return self.parse_append_vector(code, tp, parts, u16::MAX, None);
        }
        let mut ls = Vec::new();
        let rec_tp = match tp {
            // The narrow-aware element type (see `append_elem_tp`).
            Type::Vector(cont, _) => self.append_elem_tp(cont),
            _ => i32::MIN,
        };
        if let Some(tp) = self.append_after_tuple_literal(code, tp, parts, rec_tp) {
            return tp;
        }
        let mut parts_own =
            self.copy_out_compound_reads(code, tp, parts, orig_var, rec_tp, &mut ls);
        // Cluster I-d (@PLN85 cluster V) — the store `orig_var` ends up
        // OWNING after this concat.  For `a = <call> + …` the first-operand adopt
        // (branch below) makes `a` hold the call's `["??"]` store, but `a`'s
        // pre-allocated `create_vector` backing is its current dep; the returned
        // type must carry the ADOPTED store's dep so `change_var` re-points `a` to
        // what it truly owns (else the orphaned backing leaks on escape — N).
        let mut adopt_dep: Option<u16> = None;
        // A first operand that READS `v` — `v` itself (`v = v + [g]`) or a slice of it
        // (`out = out[0..at] + [g] + …`) — is no store `v` adopts: the concat grows `v` where
        // it stands, or appends a materialised temp into `v`'s own store.  `v` keeps the deps
        // it has (`@FR-Col-Concat`).  Typed with the operand's deps instead, `v` names a store it
        // does not own: a slice's scratch `__vdb_N`, never freed at the exit (the self-hosted
        // elaborator's `sorted_groups`), or `v` itself, a dependency the next `v += [x]` reads as "no
        // backing yet" and answers with a fresh empty store, dropping every element (loft#2895).
        // `LOFT_NO_SELF_SLICE_DEPS=1` takes the operand's deps again.
        let self_slice_keep: Option<Vec<u16>> = (orig_var != u16::MAX
            && code.reads_var(orig_var)
            && !crate::env_once!(std::env::var_os("LOFT_NO_SELF_SLICE_DEPS").is_some()))
        .then(|| self.vars.tp(orig_var).depend());
        // @FR-Col-Concat — a first operand built straight into a FIELD destination (a
        // literal under `S { v: [1] + b }` or `s.v = [1] + b`) has already written its
        // elements there and answers nothing: the chain continues in that field, which is
        // where the value belongs.
        if orig_var == u16::MAX
            && let Some(dest) = dest
            && let Value::Insert(elms) = code
        {
            *code = Value::Insert(self.append_into_field(tp, &parts_own, dest, elms, rec_tp));
            return tp.clone();
        }
        let var_nr = if orig_var == u16::MAX {
            // The fresh vector is typed without the first operand's deps: it is in no store
            // but its own.  Typed with them, the first pass (which mints no backing, so
            // nothing re-types it) read a tail `a + b` as a value living in the local `a`,
            // `a` became the function's return buffer, and the delivery cleared it before
            // the concat read it: `{ a = [1, 2]; b = [3, 4]; a + b }` answered `[3, 4]`
            // (`@FR-Col-Concat`).
            let vec = self.create_unique("vec", &tp.without_deps());
            let elm_tp = tp.content();
            ls.extend(self.snapshot_joined(&elm_tp, code, &mut parts_own));
            let db_ops = self.vector_db(&elm_tp, vec);
            // @FR-Col-Concat — a concat in an expression is a value of its own: a fresh
            // vector the parts are appended to, read like any other block value.
            for l in db_ops {
                ls.push(l);
            }
            ls.push(self.cl(
                "OpAppendVector",
                &[Value::Var(vec), code.clone(), Value::Int(rec_tp)],
            ));
            vec
        } else if let Value::Insert(elms) = code {
            for e in elms {
                ls.push(e.clone());
            }
            orig_var
        } else if matches!(self.vars.tp(orig_var), Type::RefVar(t) if matches!(**t, Type::Vector(_, _)))
        {
            // RefVar(Vector): append directly without an identity Set(v, Var(v)).
            // find_written_vars detects the write via the OpAppendVector in the parts loop.
            // The first operand `code` must BE the accumulator (`out = out + x`,
            // in-place grow); a DIFFERENT first operand (`out = a + x`) is a
            // REPLACEMENT.  A whole-value replacement IS expressible — `assign_refvar_vector`
            // lowers `out = a` to clear-and-refill of the shared store — but this path
            // parses the CONCAT, one operand at a time, and never learns whether the
            // statement was `=` or `+=`, so it cannot decide where the clear belongs.
            // Reject it and name the spelling that works.  Reached only under
            // `LOFT_NO_AMP_CONCAT_VALUE`: by default `amp_concat_is_a_value` builds any other
            // first operand as a value of its own, which the whole write then copies in.
            if !self.first_pass && !matches!(code.unspan(), Value::Var(x) if *x == orig_var) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "cannot build a concatenation directly into the `&` vector parameter \
                     '{0}'; assign the concatenation to a local first (`t = …; {0} = t;`) \
                     or append with `{0} += …`",
                    self.vars.name(orig_var)
                );
            }
            orig_var
        } else if matches!(code.unspan(), Value::Var(x) if *x != orig_var) {
            // The concat's first operand is a NAMED LOCAL other than the
            // accumulator (`v = a + b`, `u = v + [9]`).  Emitting `Set(v, Var(a))`
            // would repoint v's runtime slot at a's store — aliasing v to a,
            // mutating a when the parts append, AND orphaning the fresh
            // vector_db store create_vector allocated for v.  Deep-COPY a's
            // elements into v's own store instead (OpAppendVector deep-copies),
            // so a stays intact and v is independent.  The self-reference case
            // (`code == Var(orig_var)`, excluded by `x != orig_var`) keeps the
            // `Set(v, Var(v))` below so create_vector's self_ref / in-place path
            // still fires; a fresh-storage temp (Call/Block, not a Var) also
            // keeps `Set` so v adopts the temp's store with no extra copy.
            ls.push(self.cl(
                "OpAppendVector",
                &[Value::Var(orig_var), code.clone(), Value::Int(rec_tp)],
            ));
            orig_var
        } else if !matches!(code.unspan(), Value::Var(x) if *x == orig_var)
            && !self.concat_may_adopt(code, tp, orig_var)
        {
            // @FR-Col-Concat — `a + b` is a NEW vector and neither operand changes.  A first
            // operand the destination may not adopt (a view of a vector something else holds,
            // or a destination that must keep its own store) is deep-COPIED in, exactly as a
            // named local is above.
            ls.push(self.cl(
                "OpAppendVector",
                &[Value::Var(orig_var), code.clone(), Value::Int(rec_tp)],
            ));
            orig_var
        } else {
            // `orig_var` ADOPTS a fresh-storage temp (`Set(v, Call/Block)`, no copy)
            // — or the self-ref `v = v + x` (code == Var(orig_var)).  For a CALL
            // adopt, record the call's hidden `["??"]` buffer as the store `v` now
            // owns so the return type below carries it (re-pointing `v` off its
            // orphaned create_vector backing).  Self-ref keeps its dep.
            if !self.first_pass && matches!(code.unspan(), Value::Call(_, _)) {
                adopt_dep = Self::collect_hidden_ref_args(code, &self.data)
                    .first()
                    .copied();
            }
            // A first operand that READS `v` (`out = out[0..at] + [g] + …`) is no store `v`
            // adopts: `create_vector` materialises it into a temp and appends that into `v`'s
            // own store.  Typed with the operand's deps, `v` named the slice's scratch store
            // (`__vdb_N`) as its own, and the exit never freed that store, one per call (the
            // self-hosted elaborator's `sorted_groups`; main, both backends).  `v` keeps the
            // deps it has.  `LOFT_NO_SELF_SLICE_DEPS=1` takes the operand's deps again.
            ls.push(v_set(orig_var, code.clone()));
            orig_var
        };
        for (val, part_tp) in &parts_own {
            self.refuse_mixed_elements(tp, part_tp);
            ls.push(self.cl(
                "OpAppendVector",
                &[Value::Var(var_nr), val.clone(), Value::Int(rec_tp)],
            ));
        }
        if orig_var == u16::MAX {
            let res = self.vars.tp(var_nr).clone();
            ls.push(Value::Var(var_nr));
            *code = v_block(ls, res.clone(), "Append Vector");
            return res;
        }
        *code = Value::Insert(ls);
        if let Some(keep) = self_slice_keep {
            return Type::Rewritten(Box::new(tp.with_deps(&crate::data::Deps::frame(keep))));
        }
        match adopt_dep {
            Some(dep) => Type::Rewritten(Box::new(tp.depending(dep))),
            None => Type::Rewritten(Box::new(tp.clone())),
        }
    }

    pub(crate) fn parse_append_text(
        &mut self,
        code: &mut Value,
        tp: &Type,
        parts: &[(Value, Type)],
        orig_var: u16,
    ) -> Type {
        let mut ls = Vec::new();
        // `@FR-E-NullArg` — a null operand makes the whole null, so the text built from one that
        // may be null may itself be absent (`@FR-N-Prop`, either operand).  It is built in a work
        // text of its own, typed so: no later operand is written over the null
        // (`@FR-R-FormatAppend`), and a text return finds its buffer by the dep.
        let absent = std::iter::once(tp)
            .chain(parts.iter().map(|(_, t)| t))
            .find(|t| t.link_nullable());
        let orig_var = if absent.is_some() { u16::MAX } else { orig_var };
        let var_nr = if orig_var == u16::MAX {
            let v = self
                .vars
                .work_text_of(absent.unwrap_or(&Type::Boolean), &mut self.lexer);
            let stack = matches!(self.vars.tp(v).base(), Type::RefVar(_));
            ls.push(self.cl(
                if stack {
                    "OpClearStackText"
                } else {
                    "OpClearText"
                },
                &[Value::Var(v)],
            ));
            self.append_concat_operand(&mut ls, v, code, tp);
            v
        } else {
            self.append_concat_operand(&mut ls, orig_var, code, tp);
            orig_var
        };
        for (val, tp) in parts {
            self.append_concat_operand(&mut ls, var_nr, val, tp);
        }
        let tp = Type::Text(Deps::frame1(var_nr));
        if orig_var == u16::MAX || var_nr != orig_var {
            // A new work text was created (either no orig_var, or orig_var was a
            // Character variable) — wrap in a Block so the work text appears on the stack.
            ls.push(Value::Var(var_nr));
            *code = v_block(ls, tp.clone(), "Add text");
            return if absent.is_some() {
                Type::optional(tp)
            } else {
                tp
            };
        }
        *code = Value::Insert(ls);
        Type::Rewritten(Box::new(tp))
    }

    /// One operand of a text concatenation (`a + b`, `s += x`), appended to the accumulator
    /// `acc` — `@FR-E-NullArg`: an operand that is NULL makes the concatenation null, for
    /// every operand type.  A concatenation is not a
    /// second spelling of interpolation: `"{x}"` renders a null as the word `null`, and
    /// `"a" + x` is null.
    ///
    /// A text operand is appended as it is, and the append (`ops::append_text`) already makes
    /// a null text contagious.  Every other type is asked the language's own null test
    /// (`null_test`, what `x == null` answers): when it holds, the accumulator takes the null
    /// text; otherwise the operand is rendered as before — a character appended, anything
    /// else through `append_data`, the renderer `"{x}"` uses.  An operand that is not free to
    /// read twice is bound to a local first, so it is evaluated once.
    pub(crate) fn append_concat_operand(
        &mut self,
        ls: &mut Vec<Value>,
        acc: u16,
        val: &Value,
        tp: &Type,
    ) {
        // A `&τ` operand appends as a `τ`, and a `τ?` as a `τ` (`peel_link` peels both).
        let dispatch_tp: Type = tp.peel_link().clone();
        let stack = matches!(self.vars.tp(acc).base(), Type::RefVar(_));
        if matches!(dispatch_tp.base(), Type::Text(_)) {
            let op = if stack {
                "OpAppendStackText"
            } else {
                "OpAppendText"
            };
            ls.push(self.cl(op, &[Value::Var(acc), val.clone()]));
            return;
        }
        // The null test and its holder are pass-2 work: pass 1's code is discarded, and a
        // holder minted on pass 1 for an operand whose type is not settled yet (a struct
        // literal is not a heap handle there) shifted the numbering of every later holder, so
        // a pass-2 holder named a pass-1 variable of another scope — no stack slot.
        let repeatable = self.first_pass
            || matches!(val.unspan(), Value::Var(_))
            || Self::concat_operand_repeatable(&self.data, val);
        let (subject, bind) = if repeatable {
            (val.clone(), None)
        } else if Self::is_heap_handle(&dispatch_tp) {
            // A heap operand is held in a WORK-ref, the function-scoped holder a null test
            // binds a built value to (`null_test`), so the scopes pass frees what it built.
            let w = self.vars.work_refs(&dispatch_tp, &mut self.lexer);
            self.vars.mark_inline_ref(w);
            (Value::Var(w), Some(v_set(w, val.clone())))
        } else {
            let tmp = self.create_unique("concat", &dispatch_tp);
            self.vars.defined(tmp);
            (Value::Var(tmp), Some(v_set(tmp, val.clone())))
        };
        let mut present = Vec::new();
        if dispatch_tp == Type::Character {
            let op = if stack {
                "OpAppendStackCharacter"
            } else {
                "OpAppendCharacter"
            };
            present.push(self.cl(op, &[Value::Var(acc), subject.clone()]));
        } else {
            // A non-text operand is rendered by the hole renderer, `append_data`, the
            // dispatch `"…{x}…"` uses for every formattable type.
            self.append_data(
                dispatch_tp.clone(),
                &mut present,
                acc,
                u16::MAX,
                &subject,
                super::OUTPUT_DEFAULT,
            );
        }
        if let Some(b) = bind {
            ls.push(b);
        }
        // `x == null`'s own lowering where it has one; the `??` presence test otherwise (a
        // character, which `==` compares against its sentinel instead).
        if self.first_pass {
            ls.extend(present);
            return;
        }
        let is_null = match self.null_test(subject.clone(), &dispatch_tp, false) {
            Some(test) => Some(test),
            None if !matches!(dispatch_tp, Type::Unknown(_) | Type::Never | Type::Null) => {
                let present = self.coalesce_not_null(&subject, &dispatch_tp);
                Some(self.cl("OpNot", &[present]))
            }
            None => None,
        };
        match is_null {
            Some(is_null) => {
                let null_text = self.cl("OpConvTextFromNull", &[]);
                let op = if stack {
                    "OpAppendStackText"
                } else {
                    "OpAppendText"
                };
                let to_null = self.cl(op, &[Value::Var(acc), null_text]);
                let step = v_if(
                    is_null,
                    to_null,
                    v_block(present, Type::Void, "concat operand"),
                );
                // An accumulator that an earlier operand made null STAYS null: the renderers
                // write into it whatever it holds, so `"a" + ni() + 2` would read "\02".  A
                // text operand's append already keeps it (`ops::append_text`).
                let mut acc_present = Value::Var(acc);
                let acc_tp = self.vars.tp(acc).clone();
                if self.convert_admitting(&mut acc_present, &acc_tp, &Type::Boolean) {
                    ls.push(v_if(acc_present, step, Value::Null));
                } else {
                    ls.push(step);
                }
            }
            None => ls.extend(present),
        }
    }

    /// Is this concatenation operand free to evaluate twice (a null test, then the render)?
    /// A literal, or a place `is_repeatable_place` admits.
    fn concat_operand_repeatable(data: &crate::data::Data, v: &Value) -> bool {
        matches!(
            v.unspan(),
            Value::Int(_) | Value::Long(_) | Value::Float(_) | Value::Boolean(_)
        ) || Self::is_repeatable_place(data, v)
    }

    /// Rewrite boolean operators into an `IF` statement to prevent the calculation of the second
    /// expression when it is unneeded.
    pub(crate) fn boolean_operator(
        &mut self,
        code: &mut Value,
        tp: &Type,
        precedence: usize,
        is_or: bool,
    ) {
        // An operand of `&&`/`||` is a TRUTHINESS position (`@FR-E-Truthy`), the reading an
        // `if` condition gets, so it converts through the SAME home, `convert_condition`:
        // @FR-N-Store admits the read, and `@FR-E-Truthy-1` reads every non-null value as
        // true.  Converted as a plain boolean, a heap operand had no `OpConv*FromX` and
        // reached the jump as its raw `DbRef`: a vector LEFT operand read false on the
        // interpreter (its pointer's first byte) and a RIGHT one did not compile natively.
        let spelled = if is_or { "`||`" } else { "`&&`" };
        if !self.convert_condition_at(code, tp, spelled, None) && !self.first_pass {
            self.can_convert(tp, &Type::Boolean);
        }
        // `@FR-N-Guard` — the right operand runs only where the left one decided it: `a && b`
        // on a's THEN side, `a || b` on its ELSE side, so it reads with the facts `if a` gives
        // that side — a name proven present, an index proven in bounds, a divisor proven
        // non-zero, a sign, a variant.  `i < len(v) && v[i] == x` is the guard `if` already
        // trusts, written as one condition.
        let facts = self.assume_condition(code, !is_or);
        let left_names = self.names_of_left_operand(is_or);
        let mut second_code = Value::Null;
        let mut parent_tp = Type::Unknown(0);
        let second_pos = *self.lexer.peek_pos();
        let second_type = self.parse_operators(
            &Type::Unknown(0),
            &mut second_code,
            &mut parent_tp,
            precedence + 1,
        );
        self.forget_facts(facts);
        self.known_var_or_type(&second_code, &second_pos);
        if !self.convert_condition_at(&mut second_code, &second_type, spelled, Some(&second_pos))
            && !self.first_pass
        {
            self.can_convert(&second_type, &Type::Boolean);
        }
        // `&&`/`||` do not route through `call_op_as`, so its deferral counter cannot see an
        // operand pass 1 failed to type — and `handle_operator` publishes `Type::Boolean` for
        // this expression whatever the operands did, which ERASES the evidence for everything
        // upstream.  An operand still `Unknown` here is that evidence, and this is the only
        // place it exists.  Pass 2 re-parses and types it properly, so it matters only where
        // the source is parsed once; see `Parser::unresolved_types` (loft#1170).
        if self.first_pass && (tp.is_unknown() || second_type.is_unknown()) {
            self.unresolved_types = self.unresolved_types.saturating_add(1);
        }
        // Both operands of `&&`/`||` are TRUTHINESS positions, so the result is a definite
        // two-state boolean — @C73 (`&&`/`||`/`!` coerce `null` to `false`), which is why the
        // caller types this expression the non-null `Type::Boolean`.  The left operand becomes
        // the `if` CONDITION below and a jump coerces it (`OpGotoFalse` tests `!= 1`); the
        // right operand becomes a branch VALUE, which nothing coerces.  `convert` does not
        // close that: it inserts a real conversion for every OTHER nullable type reaching a
        // boolean position (`integer?` picks up `OpConvBoolFromInt`, whose `!= i64::MIN` is
        // already 0/1), but `boolean?` to `boolean` shares a base type, so it converts to
        // nothing at all.  `b == true` is the definite-iser — @C73's raw compare answers
        // `false` for the 255 sentinel and is measured identical on both backends — and it is
        // applied to the one operand the jump never sees.  @FR-E-Truthy, the truthiness
        // exception to @FR-E-NullArg's contagion.
        // Not gated on `!first_pass`: a DEFAULT VALUE — a parameter's or a struct field's —
        // is parsed once, in pass 1, so a pass-2-only wrap left `fn f(b: boolean = t && m())`
        // answering null while every other position was fixed.
        //
        // `Type::Null` is the LITERAL spelling of the same operand (`t && null`), which
        // `convert` turns into `OpConvBoolFromNull` — the 255 sentinel — and then hands on
        // unchanged.  It reaches this position the same way and must answer the same
        // `false`; only the static type differs.  Every OTHER nullable type is already
        // definite by the time it arrives (`integer?` through `OpConvBoolFromInt`), so
        // these two are the whole domain.
        if matches!(&second_type, Type::Optional(inner) if **inner == Type::Boolean)
            || second_type == Type::Null
        {
            second_code = self.cl("OpEqBool", &[second_code, Value::Boolean(true)]);
        }
        self.names_of_both_operands(left_names, &mut second_code, is_or);
        *code = v_if(
            code.clone(),
            if is_or {
                Value::Boolean(true)
            } else {
                second_code.clone()
            },
            if is_or {
                second_code
            } else {
                Value::Boolean(false)
            },
        );
    }

    /// `@FR-B-Ref-AnnotationOnly` — a `&` right after a prefix operator (`!&a`, `-&n`, `~&m`)
    /// is the sub-expression `&` the binding rule refuses.  The prefix parses its operand
    /// directly, past the operand-start check in `parse_operators`, so the `&` was left for
    /// the binary loop: it read as a BINARY `&` (*"No matching operator '&' on 'boolean'
    /// and 'boolean'"*) with an *"Unknown variable"* for the binding beside it.  Refused here
    /// in the binding rule's own words, and consumed, so the operand still parses.
    fn refuse_amp_after_prefix(&mut self) {
        if self.lexer.peek_token("&") && !self.lexer.peek_token("&&") {
            self.lexer.has_token("&");
            self.refuse_amp_operand();
        }
    }

    // <single> ::= '!' <expression> |
    //              '(' <expression> ')' |
    //              <vector> |
    //              'if' <if> |
    //              <identifier:var> |
    //              <number> | <float> | <cstring> |
    //              'true' | 'false' | 'null'
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_single(
        &mut self,
        var_tp: &Type,
        val: &mut Value,
        parent_tp: &mut Type,
    ) -> Type {
        // The reserved-but-unbuilt name, in VALUE position.  The statement-position twin
        // lives in `parse_assign_op_inner`'s keyword chain; both are needed because a
        // keyword token reaches neither an identifier lookup nor a call, so every position
        // that wanted a value reported a missing `;` instead (loft#1167).
        if self.lexer.peek_token("debug_assert") {
            self.lexer.has_token("debug_assert");
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`debug_assert` is reserved for a future release and does nothing yet — \
                     use `assert(…)`, which is checked in every build"
                );
            }
            if self.lexer.has_token("(") {
                while !self.lexer.peek_token(")") && !self.lexer.peek_token(";") {
                    let mut arg = Value::Null;
                    self.expression(&mut arg);
                    if !self.lexer.has_token(",") {
                        break;
                    }
                }
                self.lexer.has_token(")");
            }
            return Type::Void;
        }
        // `@FR-G-Prefix` — a prefix `!`, `~` or `-` takes a PART: a primary with every postfix
        // it carries (`parse_part`), so it binds looser than `.`, `[]`, a call and `?`, and
        // tighter than every binary level, `as` included.
        if self.lexer.has_token("!") {
            let operand_pos = *self.lexer.peek_pos();
            // The operand is a SUB-expression, so the assignment's destination hint does not
            // reach it (loft#1304 — see `Parser::prefix_operand`).
            let outer_prefix = std::mem::replace(&mut self.prefix_operand, true);
            self.refuse_amp_after_prefix();
            let mut t = self.parse_part(var_tp, val, parent_tp);
            self.prefix_operand = outer_prefix;
            // A unary operator reads an abstract operand's representation.
            let unary_fact = std::mem::take(&mut self.operand_fact);
            self.check_binary("!", &unary_fact, &crate::data::AliasFact::Plain);
            // A unary prefix operator must validate its operand like a binary
            // one does, else an undefined name (a pass-1 placeholder Var with no
            // slot) reaches codegen and panics instead of a clean "Unknown
            // variable" diagnostic (@PLN53 F1-1).
            self.known_var_or_type(val, &operand_pos);
            // `@FR-E-Uncomp-Seen` — `!place` in the condition of the `if` DIRECTLY after a store
            // to that same narrow place asks whether the store fit, which is a question the
            // slot cannot answer: `u8` fills its width, so the default it took is
            // indistinguishable from a computed one.  Read the `__fit_N` temp instead;
            // `parse_block_inner` splits the store to bind it once the statement is
            // complete.  The temp is a genuine `integer?`, so the always-false check below
            // sees a nullable operand and stays quiet without being taught this case.
            if let Some(fit) = self.fuse_fit_test(val) {
                *val = Value::Var(fit);
                t = crate::parser::fit::fit_var_type();
                // …and the operand really is nullable now, which is the fact the
                // transient field-read marker was still carrying from the place.
                self.expr_not_null = false;
            } else if self.refuse_truth_of_present(val, &t, "`!`", Some(&operand_pos)) {
                *val = Value::Boolean(false);
                return Type::Boolean;
            }
            let arg = val.clone();
            // LOFT_OPERATORS.md § Type-conversion rules lists `!v` beside `if` / `while` /
            // `assert` for the any-type coercion, and the comment above states what `!x` means on a
            // non-boolean: *"is x null?"*.  A heap handle has no `Not` operator, so
            // without this the documented spelling was refused — `!v` on a vector read
            // *"No matching operator Not on vector<integer>"* while `if v` compiled.
            // Routed through the ONE condition coercion, so the two cannot part ways.  A
            // vector SLICE and an untyped `[]` are vector values too (`@FR-E-Truthy`), typed
            // otherwise until that coercion materialises them.
            if Self::is_heap_handle(&t)
                || (matches!(t.base(), Type::Iterator(..)) && Self::slice_shaped(&arg))
                || Self::is_untyped_empty_literal(&arg, &t)
            {
                let mut present = arg;
                self.convert_condition(&mut present, &t);
                *val = self.cl("OpNot", &[present]);
                return Type::Boolean;
            }
            self.call_op_as(val, "Not", "!", &[arg], &[t])
        } else if self.lexer.has_token("~") {
            let operand_pos = *self.lexer.peek_pos();
            // The operand is a SUB-expression, so the assignment's destination hint does not
            // reach it (loft#1304 — see `Parser::prefix_operand`).
            let outer_prefix = std::mem::replace(&mut self.prefix_operand, true);
            self.refuse_amp_after_prefix();
            let t = self.parse_part(var_tp, val, parent_tp);
            self.prefix_operand = outer_prefix;
            // A unary operator reads an abstract operand's representation.
            let unary_fact = std::mem::take(&mut self.operand_fact);
            self.check_binary("~", &unary_fact, &crate::data::AliasFact::Plain);
            self.known_var_or_type(val, &operand_pos); // @PLN53 F1-1 (see `!` above)
            let arg = val.clone();
            self.call_op_as(val, "BitNot", "~", &[arg], &[t])
        } else if self.lexer.has_token("-") {
            let operand_pos = *self.lexer.peek_pos();
            // The operand is a SUB-expression, so the assignment's destination hint does not
            // reach it (loft#1304 — see `Parser::prefix_operand`).
            let outer_prefix = std::mem::replace(&mut self.prefix_operand, true);
            self.refuse_amp_after_prefix();
            let t = self.parse_part(var_tp, val, parent_tp);
            self.prefix_operand = outer_prefix;
            // A unary operator reads an abstract operand's representation.
            let unary_fact = std::mem::take(&mut self.operand_fact);
            self.check_binary("-", &unary_fact, &crate::data::AliasFact::Plain);
            self.known_var_or_type(val, &operand_pos); // @PLN53 F1-1 (see `!` above)
            // @PLN102 pre-freeze — the leading `-` binds tighter than `**` (loft's uniform
            // rule: a unary prefix binds tighter than any binary op — the `-` is the sign of
            // its operand).  So `-2 ** 2` is `(-2) ** 2` = 4, NOT `-(2 ** 2)` = -4 as in
            // Python/maths (which treat `-` as a weaker OPERATOR).  For a *literal* base this
            // matches the intuition "-2 IS a number" and is unsurprising, so stay silent.
            // We warn only when the base is NOT a literal (`-x ** y`, `-f() ** y`), where the
            // `-` reads as an operator on a subexpression and the grouping is a genuine
            // footgun.  The grammar rule itself stays uniform (no special-case `**`
            // precedence).  `(-x) ** y` (the `-` parses inside the paren primary) and
            // `-(x ** y)` (the operand is a paren primary, so the next token is `)`/`;`, not
            // `**`) never reach here.
            let base_is_literal = matches!(
                val.unspan(),
                Value::Int(_) | Value::Long(_) | Value::Float(_) | Value::Single(_)
            );
            if !self.first_pass && !base_is_literal && self.lexer.peek_token("**") {
                diagnostic!(
                    self.lexer,
                    Level::Warning,
                    code = "unary-minus-binds-tighter",
                    "`-x ** y` parses as `(-x) ** y` — the leading `-` binds to `x` as a sign \
                     (tighter than `**`), not `-(x ** y)`"
                );
                self.lexer.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Conditional,
                    title: "parenthesise as `-(x ** y)`".to_string(),
                    condition: Some("you meant to negate the POWER, not the base".to_string()),
                    edit: None,
                    concept: "operators",
                    concept_ref: "@F37",
                });
            }
            // `@FR-Op-Back` — `-x` on a user type is its `operator negate`.
            if let Some(m) = self.operator_unary("negate", "-", &t) {
                return self.unary_through_operator(val, "negate", m, t);
            }
            let arg = val.clone();
            // `@FR-W-Op` — negating a 32-bit integer under the 32-bit regime stays 32-bit (it
            // cannot leave the range: `i32::MIN` is the null).
            let keep32 = self.data.width32() && Self::width32_int(&t);
            let tp = self.call_op_as(val, "Min", "-", &[arg], &[t]);
            if keep32 && let Type::Integer(spec) = tp.base() {
                let narrow = Type::Integer(crate::narrow::IntegerSpec {
                    not_null: spec.not_null,
                    ..crate::narrow::IntegerSpec::i32()
                });
                return if matches!(tp, Type::Optional(_)) {
                    Type::optional(narrow)
                } else {
                    narrow
                };
            }
            tp
        } else if self.lexer.has_token("(") {
            // A tuple MEMBER's declared type is an expected type like any other
            // (LOFT_LITERALS.md § Closures), so `t: (fn(integer) -> integer, integer) =
            // (|x| { x * 2 }, 1)` can say what `x` is.
            //
            // Only the members on the way to a `fn(…)` seed anything: this deliberately
            // does not thread member types in general, which is a wider question about
            // tuple literal typing and not this rule.
            //
            // The destination arrives on either channel.  A top-level literal is checked
            // against the declaration in `var_tp`; a NESTED one re-enters here through
            // `expression`, which starts its own `var_tp` from `Unknown`, so the member's
            // declared type comes on `⇐` instead.  Reading only `var_tp` is what made the
            // seeding per TOP-LEVEL member: `(fn(integer) -> integer, integer)` inferred
            // `|x|` while `((fn(integer) -> integer, integer), text)` did not.
            let tuple_members: Vec<Type> = match var_tp.base() {
                Type::Tuple(ms) => ms.clone(),
                _ => match self.expected.base() {
                    Type::Tuple(ms) => ms.clone(),
                    _ => Vec::new(),
                },
            };
            // Touch the `⇐` channel ONLY when this destination actually names a `fn(…)`
            // member.  A `(` also opens an ordinary parenthesised expression, and that
            // expression INHERITS the ambient expectation — clearing it unconditionally
            // silently retyped one (`115-snapshot-roundtrip` went from a text build to
            // "No matching operator '&' on 'text' and 'integer'").
            let seeding = tuple_members.iter().any(Self::seeds_tuple_member_hint);
            let saved_expected = if seeding {
                std::mem::replace(&mut self.expected, Type::Unknown(0))
            } else {
                Type::Unknown(0)
            };
            // Member 0 is parsed before the `,` proves this is a tuple at all.  Seeding it
            // is still safe: a parenthesised NON-tuple expression checked against a tuple
            // type is already an error, and only a `fn(…)`-typed member seeds.
            if seeding
                && tuple_members
                    .first()
                    .is_some_and(Self::seeds_tuple_member_hint)
            {
                self.expected = tuple_members[0].base().clone();
            }
            // An assignment's destination variable is the accumulator a heap-building RHS
            // adopts (#501's watermark reuse, and `parse_append_vector`'s `orig_var`).  A
            // parenthesised expression IS that whole value, so adopting is right there —
            // but a tuple MEMBER is not, and member 0 is the one parsed before the `,` can
            // say which this is.  Adopting it typed the destination as the MEMBER
            // (`t = ([10, 20], 9)` → "Variable 't' cannot change type from vector<integer>
            // to (vector<integer>, integer)", refusing a legal program) and, where the
            // member built through the append path instead, left the tuple element reading
            // null with no diagnostic at all (`t = (x + y, 9)`).  Ask the lexer first and
            // give a member its own temp; the built value returns on the normal channel, so
            // everything downstream is unchanged.  A value a postfix follows (`(v + [9]).len()`)
            // is the postfix's operand, not the destination, and is diverted the same way: it
            // was built into the destination and read back as a void insert (P395).
            //
            // A PLACE that is no variable (a field, an element) is never adopted: a literal
            // built in it from inside the parentheses answers no value to them
            // (`b.v = ([7] + w)`, `@FR-E-Asgn`).  Its own type still says what the literal holds.
            let into_place = matches!(val.unspan(), Value::Call(_, _));
            if into_place && !seeding && is_collection(var_tp) {
                self.expected = var_tp.without_deps();
            }
            let divert =
                into_place || matches!(val, Value::Var(_)) && self.peek_paren_value_apart();
            let mut member0 = Value::Null;
            let exits = self.exits_so_far();
            let t = if divert {
                let t = self.expression(&mut member0);
                *val = member0;
                t
            } else {
                self.expression(val)
            };
            if seeding {
                self.expected = Type::Unknown(0);
            }
            if self.lexer.has_token(",") {
                // T1.2: Tuple literal — (expr, expr, ...)
                //
                // A struct-literal member arrives as `Rewritten(Reference(S))`.
                // That wrapper is a parse-internal marker saying the value was built in
                // place, not a type a member can HAVE, and every consumer that matches on
                // the constructor misses it: `set_field` refused "Cannot assign to field
                // '_0' of type S", `get_val` refused "Field access not supported on type
                // S", and a bare `t = (S { … }, k)` reached codegen as the internal error
                // "emit_tuple_put_ops: unsupported elem Rewritten(…)".  `parse_vector` and
                // `parse_vector_for` already peel it from a vector's ELEMENT type for the
                // same reason; a tuple member is the same fact one level in (loft#943).
                let mut values = vec![val.clone()];
                let mut types = vec![t.unrewritten()];
                self.exits_since_stand_in(exits, IN_RECORD);
                let around = self.stands_in(IN_RECORD);
                // Collected only while the check is live: a Vec per literal otherwise
                let facts_on = self.abstract_on();
                let mut facts = Vec::new();
                let fact = std::mem::take(&mut self.operand_fact);
                if facts_on {
                    facts.push(fact);
                }
                let mut written = vec![self.written_tuple.take()];
                loop {
                    if self.lexer.peek_token(")") {
                        break;
                    }
                    let mut v = Value::Null;
                    if seeding
                        && tuple_members
                            .get(values.len())
                            .is_some_and(Self::seeds_tuple_member_hint)
                    {
                        self.expected = tuple_members[values.len()].base().clone();
                    }
                    let t2 = self.expression(&mut v);
                    if seeding {
                        self.expected = Type::Unknown(0);
                    }
                    let fact = std::mem::take(&mut self.operand_fact);
                    if facts_on {
                        facts.push(fact);
                    }
                    written.push(self.written_tuple.take());
                    values.push(v);
                    types.push(t2.unrewritten());
                    if !self.lexer.has_token(",") {
                        break;
                    }
                }
                self.stands_again(around);
                if seeding {
                    self.expected = saved_expected;
                }
                self.lexer.token(")");
                if types.len() < 2 {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Tuple literals require at least 2 elements"
                    );
                } else if types.len() > self.data.limits.count as usize && self.first_pass {
                    // `crate::limits`: a tuple holds at most 300 elements.
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a tuple holds at most {} elements, this literal has {} — use a struct",
                        self.data.limits.count,
                        types.len()
                    );
                }
                // `@FR-T-Cons` — a heap member is COPIED into the tuple, like the two sibling
                // constructors.  Stored as the local's handle, `t = (vl, 9); vl[0] = 41`
                // changed `t.0` — while `S { v: vl }` and `[vl]` both answered the original.  `@FR-B-Copy`
                // is the contract a plain bind already has (*"the bound variable is
                // INDEPENDENT, and mutating it does NOT reach the source"*), and a
                // constructor handing a value to a new name is that same step.
                //
                // NOT when this tuple is an assignment TARGET.  A destructure's left side
                // (`(ca, cb) = t`) and a tuple-place write (`(s.a, s.b) = t`) are parsed by
                // this same branch and are then read back as a list of bare `Var`s; rewriting
                // a target into a copy block leaves that list EMPTY, which surfaces as
                // "Tuple arity mismatch: left has 0 names".  Only a tuple being CONSTRUCTED
                // as a value is a construction.
                if !self.lexer.peek_token("=") {
                    // A `&` member is the VALUE read through its reference, as every other
                    // use of a `&` binding is (LOFT_DECLARATIONS.md § References): the member's type is the
                    // pointee, and the load of the `&` variable reads through the link by that
                    // type.  Kept as the link, the member had a type no tuple slot can hold and
                    // `(n, 2)` over `n: &integer` stopped code generation.  A
                    // destructure TARGET is excluded above: there a `&` names the place.
                    for t in &mut types {
                        if let Type::RefVar(pointee) = t.base() {
                            *t = (**pointee).clone();
                        }
                    }
                    if !self.first_pass {
                        self.refuse_shared_capture_in_tuple(&values, &types);
                    }
                    for (i, v) in values.iter_mut().enumerate() {
                        if !self.first_pass {
                            crate::parser::widen_bare_fn_ref(v, &types[i]);
                        }
                        if let Some(written) = self.record_as_tuple(v, &types[i]) {
                            types[i] = written;
                            continue;
                        }
                        if let Some(owned) = self.tuple_member_owned_copy(v, &types[i]) {
                            types[i] = owned;
                        }
                        if let Some(held) = self.hold_unowned_members(v, &types[i], false) {
                            types[i] = held;
                        }
                    }
                }
                *val = Value::Tuple(values);
                self.written_tuple = Some(super::block_result::WrittenTuple(written));
                self.settle_tuple_literal(facts);
                Type::Tuple(types)
            } else if self.lexer.has_token("..") {
                let incl = self.lexer.has_token("=");
                let open_end = !incl && self.lexer.peek_token(")");
                let mut till = Value::Null;
                let till_tp = if open_end {
                    Type::Null
                } else if self.range_end_casts_to_cursor() {
                    // `@FR-I-Cursor` — `(a..b as iterator<T>)`: refused once, the end stood in
                    // for by the start.
                    self.refuse_range_end_cast();
                    self.expression(&mut till);
                    till = val.clone();
                    t.clone()
                } else {
                    self.expression(&mut till)
                };
                if seeding {
                    self.expected = saved_expected;
                }
                self.lexer.token(")");
                if !self.paren_as_iterator_follows() {
                    if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "a range is not a value — iterate it in a `for` loop or cast it to a \
                             cursor with `(a..b) as iterator<integer>`"
                        );
                    }
                    *val = Value::Null;
                    return Type::Never;
                }
                let from_expr = std::mem::replace(val, Value::Null);
                self.pending_range_cursor = Some(crate::parser::RangeCursorSpec {
                    from: from_expr,
                    from_tp: t.clone(),
                    till,
                    till_tp,
                    inclusive: incl,
                    open_end,
                    rev: false,
                    whole_enum: None,
                });
                Type::Iterator(
                    Box::new(t.base().clone()),
                    Box::new(Type::Null),
                    crate::data::CursorKeeps::NONE,
                )
            } else {
                // A parenthesised value is the value: its fact passes through.
                if self.abstract_on() {
                    self.produced = Some(std::mem::take(&mut self.operand_fact));
                }
                if seeding {
                    self.expected = saved_expected;
                }
                let holds_list = self.list_literal_end == self.next_token_at();
                self.lexer.token(")");
                if holds_list {
                    self.list_literal_end = self.next_token_at();
                }
                t
            }
        } else if self.lexer.peek_token("{") {
            self.parse_block("block", val, &Type::Unknown(0))
        } else if self.lexer.has_token("[") {
            // The literal's own position: the key `literal_chain_lhs` records it under.
            let lit_at = {
                let p = self.lexer.pos();
                (p.line, p.pos)
            };
            // #432 — a bare vector literal in call-argument position arrives with
            // `var_tp` unknown (the parameter type is dropped by `expression`).
            // Build it at the parameter's element width via `vector_hint`, so a
            // `vector<u8>` parameter gets a 1-byte-stride literal instead of a
            // `vector<integer>` (8-byte) the callee silently reinterprets.  A
            // typed context already carries the type in `var_tp` and wins.  Take
            // (clear) the hint so it seeds only this outermost literal — nested
            // literals get their element type threaded through `var_tp`.
            // loft#699 — `vector_hint` answers "may the expected type OVERRIDE what the
            // elements infer?", and #432 answers that narrowly on purpose (a `vector<u8>`
            // parameter must win over the `vector<integer>` a bare `[10, 255]` infers,
            // while a generic or `single` element must not).  An EMPTY literal has no
            // elements to infer from, so there is nothing to override and nothing to get
            // wrong: the expected type is the only thing that can say what to build.
            // Without it `fn mk() -> vector<S> { [] }` typed as Unknown and folded to
            // `void`, so every heap element type but a narrow integer had no empty value
            // form at all — which is what a hoisted `= []` parameter default needs.
            // A KEYED expected type seeds whether or not the literal is empty (loft#703):
            // `[…]` infers `vector<K>`, which is not a narrower or wider version of
            // `hash<K[k]>` but a different container — so there is no inference to
            // override, only the one answer.
            // A literal that is the RECEIVER of a chain (`[1, 2].map(…)`) is not the value the
            // expected type describes, so it takes none (`Lexer::peek_literal_receiver`); a
            // scan that cannot tell keeps the hint.
            let open = self
                .open_literal_element(&self.expected)
                .filter(|_| self.lexer.peek_literal_receiver() != Some(true));
            let hint = if open.is_none()
                && is_collection(&self.expected)
                && (self.lexer.peek_token("]") || is_keyed(&self.expected))
            {
                self.expected.without_deps()
            } else {
                let seed = self.vector_hint();
                if !seed.is_unknown() && self.lexer.peek_literal_receiver() == Some(true) {
                    Type::Unknown(0)
                } else {
                    seed
                }
            };
            self.expected = Type::Unknown(0);
            // #501 — a vector literal parsed as an assignment RHS reuses the LHS var
            // (`val`) as its build accumulator (the watermark optimisation for
            // `v = [..]`).  Remember it, so that after parsing we can detect a trailing
            // `.method(..)` chain that makes the literal a RECEIVER — where that reuse
            // is wrong (the chain's result, assigned to the same LHS, would be
            // discarded → interpret #306 / native E0425).
            let orig_lhs = if let Value::Var(n) = val {
                Some(*n)
            } else {
                None
            };
            // loft#945 — a literal that pass 1 already found to be a RECEIVER takes neither
            // the reuse nor the LHS's type.  The variable table survives the pass boundary,
            // and after the chain the LHS holds the CHAIN's type, not the literal's:
            // `total = [1, 2, 3, 4].reduce(0, …)` leaves an integer, and
            // `d = [1, 2, 3].map(|x| { "n{x}" })` leaves a `vector<text>`.  Pass 2 then built
            // the literal against that and refused it — "cannot change type from integer to
            // vector<integer>", or "cannot store integer elements in a vector<text>".  Below
            // is where the chain is recognised and recorded; here is where the next pass
            // acts on it.  Building into a fresh accumulator is what the chain case does
            // anyway, so this only brings pass 2 forward to the same decision.
            let known_receiver = orig_lhs.is_some_and(|n| {
                self.literal_chain_lhs
                    .contains(&(self.context, n, lit_at.0, lit_at.1))
            });
            // loft#1923 — a SUBSCRIPTED literal (`s = [1, 2][0..1]`, `h.v = [1, 2][1..]`,
            // `a = [10, 20][1]`) is not the value its destination receives: built into that
            // destination — a variable or a FIELD — the subscript then read it back while
            // writing it.  Asked by a scan BEFORE the literal is parsed, so both passes
            // decide alike.  A scan that cannot see past the literal (a string element that
            // opens a hole) leaves a VARIABLE to the post-parse rename below, which catches
            // it; a FIELD has no such rename, so it builds in a temporary of its own — the
            // value written is the same either way.
            //
            // A DECLARED destination still says what the literal is: a slice of it has the
            // destination's own type, and an element of it is one of the literal's elements,
            // so `b: vector<u8> = [1, 2, 3][1..]` builds a `vector<u8>` — unseeded, the literal
            // inferred `vector<integer>` and the store was refused as a retype.
            use crate::lexer::LiteralSubscript as Ls;
            // A list a closure captured is a place too, and has no rename either (loft#3327).
            let is_field =
                orig_lhs.is_none() && (self.is_field(val) || self.is_captured_dbref(val));
            let follow = if orig_lhs.is_some() || is_field {
                self.lexer.peek_literal_subscript()
            } else {
                None
            };
            // A FIELD has no post-parse rename, so a literal the scan cannot see past is
            // recognised after it is parsed, on pass 1, and recorded under the field marker
            // `u16::MAX`; pass 2 then declines up front (see `field_unknown` below).
            let field_recorded = is_field
                && follow.is_none()
                && self
                    .literal_chain_lhs
                    .contains(&(self.context, u16::MAX, lit_at.0, lit_at.1));
            let subscripted =
                matches!(follow, Some(Ls::Index | Ls::Slice | Ls::Unknown)) || field_recorded;
            let field_unknown = is_field && follow.is_none() && !field_recorded;
            let declared_dest = (is_field || orig_lhs.is_some_and(|n| self.author_declared(n)))
                && !var_tp.is_unknown();
            let subscript_seed = match follow {
                Some(Ls::Slice) if subscripted && declared_dest => Some(match var_tp.base() {
                    Type::Iterator(e, ..) => Type::Vector(e.clone(), crate::data::Deps::none()),
                    _ => var_tp.clone(),
                }),
                Some(Ls::Index) if subscripted && declared_dest => Some(Type::Vector(
                    Box::new(var_tp.clone()),
                    crate::data::Deps::none(),
                )),
                _ => None,
            };
            // `@FR-E-Eq` — a compared literal (`c = [1, 2] == v`) is an operand, not the value
            // its destination receives: the comparison's boolean is.
            let compared = matches!(follow, Some(Ls::Compared));
            // `@FR-E-Asgn` — a field receives what the method answers, not its receiver, and so
            // does a variable that has a type already: held to that type, the receiver of
            // `s = [7, 8].len()` was refused as a retype of the integer `s`.  (The receiver of
            // a FIRST bind is renamed after the parse, below.)
            // So does a place that holds no collection: `b.n = [1, 2].len()` stores the count.
            let received = matches!(follow, Some(Ls::Receiver))
                && (is_field || !known_receiver && !var_tp.is_unknown())
                || orig_lhs.is_none()
                    && !var_tp.is_unknown()
                    && !is_collection(var_tp.peel_link())
                    && !matches!(var_tp.base(), Type::Iterator(..));
            let known_receiver = known_receiver || subscripted || compared || received;
            if known_receiver {
                *val = Value::Null;
            }
            // A `&` link to a KEYED collection (`p: &hash<K[k]>`, `?` or not) is not a place to
            // build the literal in: it names the source's store.  Built in an accumulator of its
            // own at the keyed type, the literal is a value the assignment writes THROUGH the
            // link (`(B-Ref-Write)`), as `p = other` already is.  Built into the link against
            // its `&` type, no keyed branch recognised it, a `vector<K>` came out, and the
            // write was refused as a retype (loft#1836).
            let link_keyed = matches!(var_tp.base(), Type::RefVar(_)) && keyed_kind(var_tp);
            if link_keyed {
                *val = Value::Null;
            }
            let orig_lhs = if known_receiver || link_keyed {
                None
            } else {
                orig_lhs
            };
            let lhs_before = orig_lhs.map(|lhs| self.vars.tp(lhs).clone());
            let seeded;
            let unseeded = Type::Unknown(0);
            let link_tp;
            let elem_tp = if let Some(seed) = &subscript_seed {
                seeded = seed.without_deps();
                &seeded
            } else if known_receiver {
                &unseeded
            } else if link_keyed {
                link_tp = var_tp.peel_link().without_deps();
                &link_tp
            } else if var_tp.is_unknown() && is_collection(&hint) {
                seeded = hint;
                &seeded
            } else {
                var_tp
            };
            // A subscripted literal's temp belongs to no field owner: the destination's
            // parent is the FIELD's holder, and a temp minted against it is a borrow of that
            // holder that no scope ever declares.
            let unowned = Type::Unknown(0);
            let lit_parent = if subscripted || compared || received {
                &unowned
            } else {
                &*parent_tp
            };
            self.open_literal = open.filter(|_| elem_tp.is_unknown());
            let t = self.parse_vector(elem_tp, val, lit_parent);
            self.list_literal_end = self.next_token_at();
            // The field half of the post-parse recognition: record it for pass 2, and mint
            // the accumulator pass 2 will build in, so both passes number their temps alike.
            if field_unknown
                && self.first_pass
                && (self.lexer.peek_token("[") || self.lexer.peek_token("."))
            {
                self.literal_chain_lhs
                    .insert((self.context, u16::MAX, lit_at.0, lit_at.1));
                let built = t.unrewritten();
                let acc_tp = if let Type::Vector(e, _) = built.base() {
                    Type::Vector(e.clone(), crate::data::Deps::none())
                } else {
                    Type::Vector(Box::new(Type::Unknown(0)), crate::data::Deps::none())
                };
                self.create_unique("vec", &acc_tp);
            }
            // The literal is now fully parsed (a safe point to peek — no lexer
            // backtrack).  If it reused the LHS var AND a `.method(..)` chain follows
            // (`[1,2,3].map(..)`), rename the accumulator to a fresh synthetic local so
            // the LHS is free to receive the chain's result, and wrap the (now void,
            // in-place) build so it YIELDS that local — making a literal receiver behave
            // exactly like a variable one.  A `.` method chain and a `[` SUBSCRIPT both
            // make the literal a receiver: built into the LHS, `s = [1][1..1]` sliced the
            // LHS into itself (an internal compiler error, or `[]` for a longer literal)
            // and `a = [10, 20][1]` was refused as a retype (loft#1923).  The pass-2 clash
            // of an index's SCALAR with the literal's vector type is what `known_receiver`
            // settles: pass 2 builds the receiver in an accumulator of its own and never
            // types the LHS as the literal.  Runs in both passes so `create_unique`
            // numbering stays aligned.
            // An `as iterator<…>` makes it a receiver too: `it = [1, 2] as iterator<integer>`
            // (`@FR-I-Cursor`).  Any other `as` types the literal (`[] as vector<text>`).
            // So does a comparison: `c = [1, 2] == v` binds the boolean, not the literal
            // (`@FR-E-Eq`).
            if let Some(lhs) = orig_lhs
                && (self.lexer.peek_token(".")
                    || self.lexer.peek_token("[")
                    || self.as_iterator_follows()
                    || ["==", "!=", "<", "<=", ">", ">="]
                        .iter()
                        .any(|op| self.lexer.peek_token(op)))
            {
                // loft#945 — record it, so the NEXT pass knows this literal is a receiver
                // before it starts building (see `known_receiver` above).  By the end of
                // this statement the LHS holds the CHAIN's type, which is not a type the
                // literal can be built against.
                self.literal_chain_lhs
                    .insert((self.context, lhs, lit_at.0, lit_at.1));
                // Inherit the LHS's parsed vector type — it carries the `["__vdb_N"]`
                // borrow dep on the literal's backing store, so the chain BORROWS the
                // receiver and the backing is freed once at scope exit (matching a
                // variable receiver) instead of being double-owned (a store leak).
                let recv_tp = self.vars.tp(lhs).clone();
                let recv = self.create_unique("vec", &recv_tp);
                self.vars.defined(recv);
                // The renamed build immediately assigns `recv` (`recv = OpGetField(__vdb,0)`),
                // so its null-init must be a NON-allocating sentinel — otherwise the eager
                // `OpInitRef` store is orphaned when the build reassigns it (a 1-store leak).
                self.vars.mark_inline_ref(recv);
                crate::parser::collections::rename_var(val, lhs, recv);
                // The literal poisoned the LHS's inferred type (it typed it as the
                // vector); clear it so the outer assignment re-infers from the CHAIN
                // result.  A DECLARED LHS keeps the type its author wrote — `@FR-N-Decl` —
                // and the assignment converts into it: cleared, it was re-inferred from
                // nothing, and `b: vector<integer> = []; b = [1, 2][0..1]` reached the
                // scopes pass with the slice unmaterialised (loft#1923).
                if !self.author_declared(lhs) {
                    self.vars
                        .set_type(lhs, lhs_before.unwrap_or(Type::Unknown(0)));
                }
                let build = std::mem::replace(val, Value::Null);
                *val = v_block(vec![build, Value::Var(recv)], recv_tp.clone(), "Vector");
                recv_tp
            } else {
                t
            }
        } else if self.lexer.has_token("if") {
            self.parse_if(val)
        } else if self.lexer.has_token("match") {
            self.parse_match(val)
        } else if self.lexer.has_token("fn") {
            if self.lexer.peek_token("(") {
                let t = self.parse_lambda(val);
                self.settle_lambda();
                t
            } else {
                // function references use the bare name, not 'fn name'.
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Use the function name directly, without 'fn' prefix"
                );
                self.parse_fn_ref(val)
            }
        } else if self.lexer.has_token("||") {
            // Zero-parameter short lambda: || { body } — `||` already consumed, no closing `|`
            let t = self.parse_lambda_short(val, false);
            self.settle_lambda();
            t
        } else if self.lexer.has_token("|") {
            // Short lambda with parameters: |x: T, …| { body } — opening `|` consumed
            let t = self.parse_lambda_short(val, true);
            self.settle_lambda();
            t
        } else if self.lexer.has_token("sizeof") {
            self.lexer.token("(");
            self.parse_size(val)
        } else if self.lexer.has_token("type_name") {
            self.lexer.token("(");
            self.parse_type_name(val)
        } else if self.lexer.has_token("assert") {
            self.lexer.token("(");
            self.parse_intrinsic_call(val, "assert")
        } else if self.lexer.has_token("panic") {
            self.lexer.token("(");
            self.parse_intrinsic_call(val, "panic")
        } else if !self
            .vars
            .name_exists(crate::variables::VarName::written("rev"))
            && self.rev_as_iterator_follows()
        {
            self.parse_rev_cursor_source(val)
        } else if matches!(&self.lexer.peek().has, crate::lexer::LexItem::Identifier(n)
            if !self.vars.name_exists(crate::variables::VarName::written(n))
                && self.data.def_nr(n) != u32::MAX
                && self.data.def_type(self.data.def_nr(n)) == crate::data::DefType::Enum)
            && self.enum_as_iterator_follows()
        {
            let name = self.lexer.has_identifier().unwrap_or_default();
            if let Some(tp @ Type::Enum(_, struct_enum, _)) =
                self.parse_type_inner(u32::MAX, &name, false)
            {
                *val = Value::Int(0);
                self.pending_range_cursor = Some(crate::parser::RangeCursorSpec {
                    from: Value::Int(0),
                    from_tp: crate::data::I64.clone(),
                    till: Value::Null,
                    till_tp: Type::Null,
                    inclusive: true,
                    open_end: true,
                    rev: false,
                    whole_enum: Some((name, tp.clone(), struct_enum)),
                });
                tp
            } else {
                Type::Unknown(0)
            }
        } else if let Some((name, name_pos)) = self.lexer.has_identifier_pos() {
            // @PLN22 Phase 1 — when the receiver context (`parent_tp`) is not
            // itself an enum, supply the operand's expected enum so a bare
            // value-position variant resolves against it (variants are not in the
            // flat namespace).  `var_tp` carries the enum for typed-local decls,
            // typed reassignment, `==`, and struct-field init; `enum_hint` carries
            // it for call args / return body.  This only feeds parse_var's
            // last-resort variant branch — a name that resolves as a variable,
            // field, function, or `$` is handled by an earlier branch unaffected.
            let outer = parent_tp.clone();
            if !self.enum_context(parent_tp) {
                if self.enum_context(var_tp) {
                    *parent_tp = var_tp.clone();
                } else if self.enum_context(&self.enum_hint()) {
                    *parent_tp = self.enum_hint();
                }
            }
            let t = self.parse_var(val, &name, parent_tp, &name_pos);
            // …and ONLY that branch: a name that resolved as anything but a value of the
            // supplied enum hands the caller back the context it came with.  Left behind, the
            // seed outlived the name: the target `w` of `w: Way = Up` took the function's
            // return enum from the leaving-value hint (the statement is not known not to be
            // the tail), the assignment handed that context to its value, and `Up` was
            // resolved against the return enum and refused (`@FR-T-Chk-Var`: a
            // bare variant is checked against its TARGET's enum).
            if *parent_tp != outer && self.enum_def_of(&t) != self.enum_def_of(parent_tp) {
                *parent_tp = outer;
            }
            t
        } else if self.lexer.peek_token("$") {
            let name_pos = *self.lexer.peek_pos();
            self.lexer.has_token("$");
            self.parse_var(val, "$", parent_tp, &name_pos)
        } else if let Some(nr) = self.lexer.has_integer() {
            *val = Value::Int(nr as i32);
            // `@FR-W-Lit` — a plain literal is an `i32` under the 32-bit regime.
            if self.data.width32() {
                Type::Integer(crate::narrow::IntegerSpec::i32())
            } else {
                self.count_type()
            }
        } else if let Some(nr) = self.lexer.has_long() {
            // `@FR-W-Lit` — a literal past i32 in a regime file is refused with its cure, unless
            // it stands where a 64-bit integer is EXPECTED (`y: i64 = 3000000000`, an `i64`
            // field, element or parameter): "the literal still checks at an expected width".
            let wide = |t: &Type| matches!(t.base(), Type::Integer(s) if s.is_wide());
            let refused = self.data.width32() && !wide(&self.expected);
            if refused && !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    code = "literal-wider-than-32",
                    "`{nr}` does not fit a 32-bit integer, and this file is under the 32-bit \
                     regime — write `{nr}l` for a 64-bit literal, or give the binding the type \
                     (`x: i64 = {nr}`)"
                );
                self.lexer.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Conditional,
                    title: format!("write `{nr}l`, a 64-bit literal"),
                    condition: Some("the number is meant to be 64-bit here".to_string()),
                    edit: None,
                    concept: "integer width",
                    concept_ref: "@F4",
                });
                self.lexer.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Conditional,
                    title: format!("give the binding the type `i64`: `x: i64 = {nr}`"),
                    condition: Some("the value is meant to stay 64-bit".to_string()),
                    edit: None,
                    concept: "integer width",
                    concept_ref: "@F4",
                });
            }
            *val = Value::Long(nr as i64);
            // A refused literal is the regime's i32 on pass 1 as well, so pass 1's guess cannot
            // give an untyped local the i64 a later pass would then expect and accept.
            if refused && self.first_pass {
                Type::Integer(crate::narrow::IntegerSpec::i32())
            } else {
                crate::data::I64.clone()
            }
        } else if let Some(nr) = self.lexer.has_wide() {
            *val = Value::Long(nr as i64);
            Type::Integer(crate::narrow::IntegerSpec::i64())
        } else if let Some(nr) = self.lexer.has_float() {
            // `@FR-W-Lit` — a plain decimal literal is a `single` under the 32-bit regime.
            if self.data.width32() {
                *val = Value::Single(nr as f32);
                Type::Single
            } else {
                *val = Value::Float(nr);
                Type::Float
            }
        } else if let Some(nr) = self.lexer.has_double() {
            *val = Value::Float(nr);
            Type::Float
        } else if let Some(nr) = self.lexer.has_single() {
            *val = Value::Single(nr);
            Type::Single
        } else if let Some(s) = self.lexer.has_cstring() {
            // @PLN124 — does this string BUILD a value rather than render text?
            // `var_tp` carries the target for a typed-local decl, a typed
            // reassignment and a struct-field init; `expected` carries it for a
            // call argument and a return body — the same two-source rule the
            // bare-variant branch above uses, for the same reason.
            let mut target = self.interpolation_target(var_tp);
            // A hole does not see the template's own destination: the hole parser clears
            // `expected` on entry (`@FR-F-Target-Pos`), so what reaches here inside a hole is
            // a destination set within it — a call argument's parameter type.
            if target == u32::MAX {
                target = self.interpolation_target(&self.expected);
            }
            // A string literal written INSIDE a `{…}` interpolates like any
            // other, and `parse_string` decides that from the mode — which by
            // now describes where the LEXER is, not this string: the enclosing
            // loop set `Code` to read its own expression after this literal was
            // already scanned. Ask the lexer whether THIS string still has a
            // hole open instead (loft#767).
            if self.lexer.nested_hole_open() {
                self.lexer.set_mode(crate::lexer::Mode::Formatting);
            }
            self.parse_string(val, &s, target)
        } else if let Some(nr) = self.lexer.has_char() {
            *val = self.cl("OpConvCharacterFromInt", &[Value::Int(nr as i32)]);
            Type::Character
        } else if self.lexer.has_token("true") {
            *val = Value::Boolean(true);
            Type::Boolean
        } else if self.lexer.has_token("false") {
            *val = Value::Boolean(false);
            Type::Boolean
        } else if self.lexer.has_token("null") {
            *val = Value::Null;
            Type::Null
        } else {
            Type::Unknown(0)
        }
    }

    // <fn-ref> ::= 'fn' <identifier>
    // Produces a Type::Function value whose runtime representation is the
    // definition number (d_nr) of the named function stored as an i32.
    pub(crate) fn parse_fn_ref(&mut self, code: &mut Value) -> Type {
        let Some(name) = self.lexer.has_identifier() else {
            if !self.first_pass {
                diagnostic!(self.lexer, Level::Error, "Expect function name after fn");
            }
            return Type::Unknown(0);
        };
        // Try user function (n_<name>) first, then fall back to bare name.
        let d_nr = {
            let nr = self.called_def(u16::MAX, &name);
            if nr == u32::MAX {
                self.data.def_nr(&name)
            } else {
                nr
            }
        };
        if d_nr == u32::MAX {
            if !self.first_pass {
                if let Some(s) = self.suggest_function_name(&name) {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Unknown function '{name}' — did you mean '{s}'?"
                    );
                } else {
                    diagnostic!(self.lexer, Level::Error, "Unknown function '{name}'");
                }
            }
            return Type::Unknown(0);
        }
        if !self.first_pass && !matches!(self.data.def_type(d_nr), DefType::Function) {
            diagnostic!(self.lexer, Level::Error, "'{name}' is not a function");
            return Type::Unknown(0);
        }
        let d_nr = self.fn_value_def(d_nr);
        *code = self.named_fn_value(d_nr);
        self.data.def_used(d_nr);
        let n_args = self.data.attributes(d_nr);
        let arg_types: Vec<Type> = (0..n_args).map(|a| self.data.attr_type(d_nr, a)).collect();
        let consts = crate::data::ConstParams::from_flags(
            (0..n_args).map(|a| self.data.def(d_nr).attributes()[a].value_const),
        );
        let ret_type = self.published_ret_type(d_nr, self.data.def(d_nr).returned().clone());
        Type::Function(arg_types, Box::new(ret_type), Deps::none(), consts)
    }

    /// What a lambda has from the function it is written in, in either form (`fn(x) { … }`,
    /// `|x| { … }`): the frame that builds its closure record (`@FR-L-CapOwn`), the sandbox and
    /// the template.  The short form once left out the frame, so two functions' closures in one
    /// field shared a slot for a capture of the same name, and one freed what the other borrowed
    /// (loft#3527).
    fn note_lambda_written_in(&mut self, outer: u32, lambda: u32) {
        if self.first_pass {
            self.lambda_frames.insert(lambda, outer);
        }
        self.mark_lambda_sandboxed(outer, lambda);
        self.mark_template_lambda(outer, lambda);
    }

    // <lambda> ::= 'fn' '(' [<params>] ')' ['->' <type>] '{' <body> '}'
    // Produces Type::Function; runtime representation is d_nr as i32, same as fn-ref.
    // @F22 — closures & lambdas (value capture, cross-scope)
    /// @PLN86 D-cap-2 — a lambda created inside a sandboxed def is itself restricted:
    /// mark its def sandboxed under the enclosing def's profile so the admission walk
    /// DESCENDS into its body (checks its calls / fn-refs / raw-writes precisely) instead
    /// of treating it as an untagged leaf and rejecting every sandboxed lambda wholesale.
    /// Nested lambdas inherit transitively (each reads its immediate enclosing context's
    /// entry). A captured host fn-ref is still gated at its creation site in the enclosing
    /// def (the `cap = host_fn` Set that `referenced_defs` records). No-op outside a sandbox
    /// (`def_sandbox` is empty). Re-derived each pass, so verdicts stay pass-stable.
    fn mark_lambda_sandboxed(&mut self, enclosing: u32, lambda: u32) {
        if let Some(profile) = self.def_sandbox.get(&enclosing).cloned() {
            self.def_sandbox.insert(lambda, profile);
        }
    }

    /// How THIS scope names a capture it holds only because a nested lambda asked for it — a
    /// read of its own closure record — or `None` when it holds no such thing.
    ///
    /// The scope that BUILDS a closure record fills it from what it can name, and a relayed
    /// capture is not a local here: it arrived through this lambda's own `__closure`
    /// (loft#1236).  Pass 1 answers `None` (no record is synthesised yet) and emits nothing,
    /// which costs nothing — pass 1's IR is rebuilt in pass 2.
    pub(crate) fn relayed_capture_read(&mut self, name: &str) -> Option<Value> {
        if self.first_pass || self.closure_param == u16::MAX {
            return None;
        }
        let rec = self.data.def(self.context).closure_record();
        if rec == u32::MAX {
            return None;
        }
        let fnr = self.capture_attr(self.context, rec, name);
        if fnr == usize::MAX {
            return None;
        }
        Some(self.closure_capture_read(rec, fnr))
    }

    /// The record and attribute index THIS scope names a relayed capture by, or `None` when it
    /// holds no such thing.  The write-side companion to [`Self::relayed_capture_read`].
    ///
    /// A by-VALUE capture is observed by copying the closure record's field back to the outer
    /// binding after the call.  For a lambda nested in a lambda the binding is not a variable
    /// of this scope at all, and the write-back was skipped — silently, so a nullable scalar
    /// (which is captured by value rather than boxed) accumulated nothing: `n? += x` four times
    /// read 0, on both backends.
    ///
    /// Answers the PLACE rather than emitting the write, because the value to write is not free
    /// to build: a caller that emits its side first and discards it on a `None` changes what
    /// other functions compile to — measured, as a native-only silent exit 1 in a script with no
    /// lambda in it.
    pub(crate) fn relayed_capture_attr(&mut self, name: &str) -> Option<(u32, usize)> {
        if self.first_pass || self.closure_param == u16::MAX {
            return None;
        }
        let rec = self.data.def(self.context).closure_record();
        if rec == u32::MAX {
            return None;
        }
        let fnr = self.capture_attr(self.context, rec, name);
        if fnr == usize::MAX {
            return None;
        }
        Some((rec, fnr))
    }

    /// loft#1540 — which of these captures carry a read-only value.  A name bound in the
    /// enclosing scope answers with its own flag (a `const` parameter or local, or a view of
    /// one, is marked value-const at its bind); a name that scope only relays answers with
    /// what the enclosing lambda received.
    fn const_captures(
        &self,
        ctx: &[(String, Type)],
        outer_vars: &Function,
    ) -> std::collections::HashSet<String> {
        ctx.iter()
            // Only a capture that SHARES the value: a scalar or `text` capture is copied or
            // promoted to a cell, and a write to a `const` one is already refused where the
            // closure's mutation is found (`Cannot modify const parameter 'p' from a closure`).
            .filter(|(_, tp)| Self::names_callers_value(tp))
            .filter(|(name, _)| {
                let v = outer_vars.var(crate::variables::VarName::written(name));
                if v == u16::MAX {
                    self.capture_const.contains(name)
                } else {
                    outer_vars.is_value_const(v)
                }
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Install the capture scope a lambda body is parsed in, and return the enclosing one.
    ///
    /// The scope is the enclosing function's variables PLUS, when that function is itself a
    /// lambda, everything IT can see — a lambda nested in a lambda names the grandparent's
    /// locals just as the outer one does.  Without the second half the inner body could not
    /// RESOLVE such a name: where it happened to be a scalar or a collection the resolver made
    /// a fresh binding instead of refusing, so every write landed in a local that dies with the
    /// call and `total` read 0 where it owed 62 — silent, and `--native` would not compile it
    /// (loft#1236).
    ///
    /// The enclosing entries go in AFTER the enclosing function's own variables, so a name
    /// bound in the nearer scope shadows the further one.
    fn enter_capture_scope(
        &mut self,
        outer_vars: &Function,
        outer_context: u32,
    ) -> (Vec<(String, Type)>, std::collections::HashMap<String, u32>) {
        // @FR-L-CapRef — a `&T` parameter offers its POINTEE to a capture, so the peel belongs
        // HERE, at the
        // one place the capture context is built, rather than at each consumer.  `&` is a
        // channel to the CALLER's slot; the capture question — share or copy — is asked of
        // what it points at, and `(L-CapHeap)` / `(L-CapScalar)` then answer it exactly as
        // they do for the bare type.  Peeled at each reader instead, the storage half and
        // the reading half disagreed for a `&vector<τ>`: the body took the attribute's own
        // `Reference(elem)` type and `p += [9]` reported *"No matching operator 'Add' on
        // 'integer' and 'integer'"* — the ELEMENT's type, for an append to the collection,
        // the same shape a `?` had.
        // A variable whose first binding is the statement creating this lambda holds nothing
        // yet, so it is not offered as a capture (`first_bind_targets`).  Nor is one whose
        // binding has ENDED (`@FR-B-Scope`): bound inside a block that closed before this
        // lambda, it does not exist here, so the lambda cannot reach it — a read in the body is
        // refused as it is outside, and a write binds a local of the lambda's own.  Offered, a
        // loop body's local was shared with the closure after the loop.
        let mut links: Vec<String> = Vec::new();
        let mut ctx: Vec<(String, Type)> = outer_vars
            .program_names_and_types()
            .into_iter()
            .filter(|(n, _)| !self.first_bind_targets.contains(n))
            // Nor is one bound further down: pass 1 has not met it, and pass 2 finds it in the
            // table with nothing in it yet.
            .filter(|(n, _)| {
                let v = outer_vars.var(crate::variables::VarName::written(n));
                self.first_pass
                    || v == u16::MAX
                    || outer_vars.is_argument(v)
                    || outer_vars.is_defined(v)
            })
            .filter(|(n, _)| !self.lambda_self_targets.iter().any(|(t, _, _)| t == n))
            .filter(|(n, _)| {
                let v = outer_vars.var(crate::variables::VarName::written(n));
                v == u16::MAX
                    || crate::keys::ended_capture_scope_off()
                    || !self.binding_ended_in(outer_vars, outer_context, v)
            })
            .map(|(n, t)| match t {
                Type::RefVar(inner) => {
                    links.push(n.clone());
                    (n, *inner)
                }
                other => (n, other),
            })
            // A capture's deps are the ENCLOSING function's variable numbers, which name
            // unrelated locals in the lambda (`e: text["a3"]`, or out of range): the placeholder
            // and every read of the capture borrowed one (loft#666's class).  The lambda reaches
            // the value through its closure record (`@FR-L-CapScalar`, `@FR-L-CapHeap`), so the
            // shape is all the type keeps.
            // `LOFT_NO_CAPTURE_DEP_STRIP=1` keeps the enclosing numbers.
            .map(|(n, t)| {
                if crate::env_once!(std::env::var_os("LOFT_NO_CAPTURE_DEP_STRIP").is_some()) {
                    (n, t)
                } else {
                    (n, t.without_deps())
                }
            })
            .collect();
        self.capture_proofs.links.extend(links);
        let mut owner: std::collections::HashMap<String, u32> = ctx
            .iter()
            .map(|(n, _)| (n.clone(), outer_context))
            .collect();
        for (name, tp) in &self.capture_context {
            if !ctx.iter().any(|(n, _)| n == name) {
                ctx.push((name.clone(), tp.clone()));
            }
            // Ownership stays where the BINDING is, even when the enclosing scope has a
            // variable of that name: a lambda that names a capture gets a placeholder in its
            // own table, and a placeholder is a way of reaching the binding rather than being
            // it.  Reading the table alone made the enclosing lambda the owner and boxed the
            // cell in the closure instead of in the frame that holds the variable.
            if let Some(d) = self.capture_owner.get(name) {
                owner.insert(name.clone(), *d);
            }
        }
        // `@FR-B-Scope` — which variable of the owner each name is, where its spelling named
        // another before it.
        let owns: std::collections::HashMap<String, String> = ctx
            .iter()
            .filter_map(|(name, _)| {
                if owner.get(name) != Some(&outer_context) {
                    return self
                        .capture_own
                        .get(name)
                        .map(|o| (name.clone(), o.clone()));
                }
                let v = outer_vars.var(crate::variables::VarName::written(name));
                let own = (v != u16::MAX).then(|| outer_vars.name(v))?;
                own.strip_prefix(name.as_str())
                    .is_some_and(|number| number.starts_with('#'))
                    .then(|| (name.clone(), own.to_string()))
            })
            .collect();
        let saved_own = std::mem::replace(&mut self.capture_own, owns);
        self.capture_own_saved.push(saved_own);
        let consts = self.const_captures(&ctx, outer_vars);
        let saved = std::mem::replace(&mut self.capture_const, consts);
        self.capture_const_saved.push(saved);
        self.enter_capture_constants(&ctx, outer_vars, outer_context);
        // loft#1869 — which lambda each captured fn-ref local holds, read where the outer table is.
        let mut fn_lambdas = self.capture_fn_lambda.clone();
        for (name, tp) in &ctx {
            if !matches!(tp.base(), Type::Function(..)) {
                continue;
            }
            let v = outer_vars.var(crate::variables::VarName::written(name));
            if v == u16::MAX {
                continue;
            }
            // `u32::MAX`: a parameter, or a local not always assigned one known lambda — the
            // record it holds is a run-time fact.
            fn_lambdas.insert(name.clone(), outer_vars.fn_lambda_of(v).unwrap_or(u32::MAX));
        }
        let held = self.held_by_captures(&ctx, outer_vars);
        let saved_held = std::mem::replace(&mut self.capture_held, held);
        self.capture_held_saved.push(saved_held);
        let links = self.captured_links(&ctx, outer_vars, outer_context);
        let saved_links = std::mem::replace(&mut self.capture_links, links);
        self.capture_links_saved.push(saved_links);
        let saved_fn = std::mem::replace(&mut self.capture_fn_lambda, fn_lambdas);
        self.capture_fn_lambda_saved.push(saved_fn);
        (
            std::mem::replace(&mut self.capture_context, ctx),
            std::mem::replace(&mut self.capture_owner, owner),
        )
    }

    /// Refuse a whole-value rebind, made inside a closure, of a captured heap PARAMETER
    /// (@C115).
    ///
    /// A parameter is never the target of `=` (`@FR-F-ParamNoAssign`), and the capture has no
    /// route back to the parameter's SLOT — which is the binding it would have to rebind.
    /// The closure record holds a COPY of the parameter's DbRef, so the write lands in the
    /// store that copy points at, and `(F-ParamHeap)` makes that store the CALLER's: the
    /// caller sees a replacement the rules say is local. Measured before this refusal:
    /// `fn f(p: vector<integer>) { g = fn() { p = [7,7]; }; g(); }` left the caller's
    /// `[1,2]` as `[7,7]`, on both backends, with nothing reported.
    ///
    /// Refusing rather than lowering it is the same call the `&`-scalar shape makes one
    /// rule over (@C115 records both halves as one decided edge),
    /// and for the same reason: making it MEAN what it says needs the binding reachable
    /// from inside the closure plus a write-back, and the cell machinery that gives a
    /// mutated captured SCALAR exactly that cannot serve a heap value — reads in the
    /// enclosing body would see the cell while the caller still sees its own slot.
    ///
    /// Deliberately narrow, and each exclusion is a shape that works today:
    /// * a captured LOCAL — there is no caller for the rebind to reach past;
    /// * a `&` parameter — `(L-CapRef)` captures the pointee and the write-back to the
    ///   caller is the whole point of the annotation;
    /// * a scalar or text parameter — the cell machinery boxes it and the write reaches
    ///   the enclosing slot correctly;
    /// * every MUTATION-through — `p += [x]`, `p[i] = v`, `p.clear()` — which
    ///   `@FR-L-CapHeap` and `@FR-F-ParamGrow` say must reach the caller, and which do.
    fn reject_rebound_heap_parameter_captures(&mut self, lambda: u32) {
        let Some(names) = self.rebound_captures.remove(&lambda) else {
            return;
        };
        for name in names {
            let v_nr = self.vars.var(crate::variables::VarName::written(&name));
            if v_nr == u16::MAX || !self.vars.is_argument(v_nr) {
                continue;
            }
            let tp = self.vars.tp(v_nr).clone();
            // A capture the record SHARES — the one home that decides it is
            // `closure_attr_type`, so a struct-enum, shared as a struct is, is asked too.  A `&`
            // parameter is excluded before it: that function asks it of its pointee.
            if matches!(tp.base(), Type::RefVar(_))
                || !matches!(self.closure_attr_type(&tp).base(), Type::Reference(_, d) if !d.is_empty())
            {
                continue;
            }
            self.lexer.to(self.vars.var_source(v_nr));
            if self.linked_captures.contains(&(lambda, name.clone())) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Cannot link the captured parameter '{name}', which may be null, inside a \
closure — a new record given through the link would reach the caller, where a rebind of a \
parameter is local to this function. Use '{name}' by its own name in the closure, or copy it \
into a local first (`own = {name}`) and link that."
                );
                continue;
            }
            diagnostic!(
                self.lexer,
                Level::Error,
                "Cannot replace the whole value of the captured parameter '{name}' from a \
closure — the closure shares the caller's storage, so the replacement would reach the \
caller, where a rebind of a parameter is local to this function. Change it in place if the \
caller should see it (`{name}.clear()`, `{name} += [...]`, `{name}[i] = ...`), \
or build a local and use that."
            );
        }
    }

    /// `@FR-L-CapLink` — refuse a write, made inside a closure, to a captured LOCAL link to a
    /// scalar (`q = &s`, `q = &o.a`, `q = &v[i]!`), or to any link to a function.
    ///
    /// The capture is a copy of the value ([`Self::closure_attr_type`] captures the pointee), so
    /// the write would stay in the closure while the program's `q = 7` writes the source
    /// everywhere else (`@FR-B-Ref-Write`).  A link to a record or a collection is shared, and
    /// writes through.  A `&` PARAMETER of a scalar is refused where its cell would be made
    /// ([`Self::flip_scalars_to_box_types`]).
    ///
    /// A link to a FUNCTION, parameter or local, is captured as the function it holds, so a write
    /// of it is refused here too (loft#3273).
    ///
    /// Asked in pass 1, right after the lambda: the name still means the binding the closure
    /// captured, where a later block may bind it to something else.  A write a nested lambda
    /// makes was relayed to its encloser, so the frame that binds the link sees it too.
    fn reject_written_link_captures(&mut self, lambda: u32) {
        if !self.first_pass {
            return;
        }
        let mut names = self.data.def(lambda).mutated_captures().to_vec();
        names.extend(
            self.relayed_capture_writes
                .get(&lambda)
                .into_iter()
                .flatten()
                .cloned(),
        );
        names.sort();
        names.dedup();
        for name in names {
            let v_nr = self.vars.var(crate::variables::VarName::written(&name));
            if v_nr == u16::MAX {
                continue;
            }
            let at = *self.data.def(lambda).position();
            // `@FR-L-CapLink` (loft#3279) — so is the name of a function.
            if matches!(self.vars.tp(v_nr).base(), Type::Function(..)) {
                let cure = if self.vars.is_argument(v_nr) {
                    format!("give it a name of its own outside (`{name}2 = choose();`)")
                } else {
                    format!("write it outside (`{name} = choose();`)")
                };
                diagnostic_at!(
                    self.lexer,
                    &at,
                    Level::Error,
                    "Cannot give '{name}' another function from a closure — a closure captures a \
function BY VALUE, so '{name}' would keep the one it holds. Let the closure answer the function and \
{cure}, or keep the function in a field of a struct"
                );
                continue;
            }
            let Type::RefVar(inner) = self.vars.tp(v_nr).base().clone() else {
                continue;
            };
            if matches!(inner.base(), Type::Function(..)) {
                diagnostic_at!(
                    self.lexer,
                    &at,
                    Level::Error,
                    "Cannot give the link '{name}' another function from a closure — a closure \
captures a function BY VALUE, so the write would not reach what '{name}' links to. Let the closure \
answer the function and write it outside (`{name} = choose();`), or write it in a named function \
that takes the link"
                );
                continue;
            }
            if self.vars.is_argument(v_nr) || cell_struct_name(&inner, &self.data).is_none() {
                continue;
            }
            diagnostic_at!(
                self.lexer,
                &at,
                Level::Error,
                "Cannot write through the link '{name}' from a closure — a closure captures a \
scalar BY VALUE, so the write would not reach what '{name}' links to. In the closure, write \
that variable, field or element by its own name"
            );
        }
    }

    /// Take, in THIS scope, every capture the lambda just parsed reaches past it for.
    ///
    /// A closure record is filled by the scope that BUILDS it, from what that scope can name.
    /// An inner lambda capturing a grandparent's local therefore needs its enclosing lambda to
    /// have captured it as well — otherwise there is nothing here to fill the inner record
    /// from, and `emit_lambda_code` silently skips the field (loft#1236).
    ///
    /// Only names this scope does not already bind, and only ones its own capture scope offers:
    /// a name the inner lambda declared, or one that is a local here, relays nothing.
    fn relay_nested_captures(&mut self, inner: &[(String, Type)]) {
        for (name, _) in inner {
            if self.vars.var(crate::variables::VarName::written(name)) != u16::MAX {
                continue;
            }
            let Some((_, ctype)) = self
                .capture_context
                .iter()
                .find(|(n, _)| n == name)
                .cloned()
            else {
                continue;
            };
            if !self.captured_names.iter().any(|(n, _)| n == name) {
                self.captured_names.push((name.clone(), ctype));
            }
        }
    }

    /// The name of the lambda about to be parsed: `__lambda_<enclosing>_<k>`, the `k`-th
    /// lambda of the enclosing function, so a library's lambdas are named by the library
    /// alone and not by whatever a program parsed before its `use` (@PLN199 G0-0).  A lambda
    /// inside a lambda counts in the function the outer one belongs to, and `k` is all
    /// digits, so the enclosing name is what lies between the prefix and the last `_`, and
    /// no two functions' lambdas share a name.  Outside any function: `__lambda_<k>`.
    /// The count is the FILE's (`@FR-F-Order`): two files that each declare `count` number
    /// their lambdas from 0, so a file's unit names them alike whether the build parsed the
    /// other file first or placed it from its header.  The names meet only in the type table,
    /// where the second closure record takes its file's qualifier (`types::declared_name`).
    pub(crate) fn next_lambda_name(&mut self) -> String {
        let root = self.lambda_root();
        self.lambdas_named += 1;
        let k = self
            .lambda_counters
            .entry(format!("{}:{root}", self.data.source))
            .or_insert(0);
        let name = Self::lambda_name(&root, *k);
        *k += 1;
        name
    }

    fn lambda_name(root: &str, k: u32) -> String {
        if root.is_empty() {
            format!("__lambda_{k}")
        } else {
            format!("__lambda_{root}_{k}")
        }
    }

    /// The name lambda `k` of `root` is defined under.
    pub(super) fn lambda_key(root: &str, k: u32) -> String {
        format!("n_{}", Self::lambda_name(root, k))
    }

    /// The function whose lambdas are counted together with the one being parsed; empty
    /// outside any.
    pub(super) fn lambda_root(&self) -> String {
        if self.context == u32::MAX {
            return String::new();
        }
        let def = self.data.def(self.context);
        match def.label().strip_prefix("n___lambda_") {
            Some(rest) => rest.rsplit_once('_').map_or("", |(r, _)| r).to_string(),
            None => def
                .name()
                .strip_prefix("n_")
                .unwrap_or(def.name())
                .to_string(),
        }
    }

    /// The struct literal at `key` is about to be read a second time; `named` is
    /// [`Parser::lambdas_named`] from before its first read.  A lambda in it is the definition
    /// pass 1 made under its ordinal, so pass 2 gives the ordinals back where pass 1 read the
    /// literal once: numbered on, the second read asked for a lambda nobody defined.
    pub(crate) fn reread_literal(&mut self, key: (u32, u32, u32), named: u32) {
        if self.first_pass {
            self.reread_literals.insert(key);
            return;
        }
        let taken = self.lambdas_named - named;
        if taken == 0 || self.reread_literals.contains(&key) {
            return;
        }
        let root = format!("{}:{}", self.data.source, self.lambda_root());
        if let Some(k) = self.lambda_counters.get_mut(&root) {
            *k = k.saturating_sub(taken);
        }
    }

    /// loft#2188 — a lambda's body is a return position of its own, not the bind around it;
    /// neither does the outer assignment's destination slot refer to a variable in the
    /// lambda's own frame (`assign_target` / `assign_replaces` / `append_dest`).
    pub(crate) fn parse_lambda(&mut self, code: &mut Value) -> Type {
        let outer_bind_rhs = std::mem::replace(&mut self.in_bind_rhs, false);
        let outer_assign_target = std::mem::replace(&mut self.assign_target, u16::MAX);
        let outer_assign_replaces = std::mem::replace(&mut self.assign_replaces, false);
        let outer_append_dest = std::mem::replace(&mut self.append_dest, u16::MAX);
        // `@FR-N-Guard` — a lambda is a function of its own: no proof of the enclosing one
        // reaches its names, which are numbered apart; its captures keep the proofs that hold
        // at the build.
        let outer_facts = self.enter_lambda_facts();
        // A call named before the lambda is no tail of its body (`late_lambda_returns`).
        let outer_forward = self.last_forward_call.take();
        let tp = self.parse_lambda_body(code);
        self.leave_lambda_facts(outer_facts);
        self.last_forward_call = outer_forward;
        self.in_bind_rhs = outer_bind_rhs;
        self.assign_target = outer_assign_target;
        self.assign_replaces = outer_assign_replaces;
        self.append_dest = outer_append_dest;
        tp
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn parse_lambda_body(&mut self, code: &mut Value) -> Type {
        if self.discovering > 0 {
            return self.lambda_signature();
        }
        let lambda_name = self.next_lambda_name();
        let stored_name = format!("n_{lambda_name}");

        let outer_context = self.context;
        self.split_rebound_names();
        let mut outer_vars = std::mem::replace(
            &mut self.vars,
            Function::new(&lambda_name, self.lexer.pos().file.as_str()),
        );
        let outer_loop = self.in_loop;
        self.in_loop = false;
        // save outer scope variable names/types for capture detection.
        let (outer_capture, outer_owner) = self.enter_capture_scope(&outer_vars, outer_context);
        // clear captured_names so we collect only this lambda's captures.
        let outer_captured = std::mem::take(&mut self.captured_names);

        let nested_name = self
            .nested_fns
            .get(&nested_fn_key(self.lexer.peek_pos()))
            .map(|(name, _)| name.clone());
        self.lexer.token("(");
        let mut arguments = Vec::new();
        self.parse_arguments(&lambda_name, &mut arguments);
        self.lexer.token(")");

        self.context = if self.first_pass {
            self.data
                .add_made_fn(&mut self.lexer, &lambda_name, &arguments)
        } else {
            self.data.made_nr(&stored_name)
        };
        self.store_lambda_param_facts();
        if self.context == u32::MAX {
            self.context = outer_context;
            self.vars = outer_vars;
            self.in_loop = outer_loop;
            // …and the capture state, which the short form already restored here.  Left
            // standing, this lambda's `capture_context` is what the NEXT thing parsed sees as
            // its enclosing scope.
            self.capture_context = outer_capture;
            self.capture_const = self.capture_const_saved.pop().unwrap_or_default();
            self.capture_constants = self.capture_constants_saved.pop().unwrap_or_default();
            self.capture_own = self.capture_own_saved.pop().unwrap_or_default();
            self.capture_fn_lambda = self.capture_fn_lambda_saved.pop().unwrap_or_default();
            self.capture_held = self.capture_held_saved.pop().unwrap_or_default();
            self.capture_links = self.capture_links_saved.pop().unwrap_or_default();
            self.capture_owner = outer_owner;
            self.captured_names = outer_captured;
            return Type::Unknown(0);
        }
        let d_nr = self.context;
        self.pending_reduce_fwd_init = None;
        self.note_lambda_written_in(outer_context, d_nr);

        // Parse optional return type annotation.
        let (result, ret_ref, ret_const) = if self.lexer.has_token("->") {
            let (tp, rr, rc, _) = self.parse_def_return_type(d_nr);
            (tp, rr, rc)
        } else {
            (Type::Void, false, false)
        };
        // A lifetime-bearing tuple return is boxed exactly as a named function's is
        // (loft#1349) — see `Parser::boxed_tuple_return`.
        let result = self.boxed_tuple_return(result);
        if self.first_pass {
            self.data.set_returned(d_nr, result);
            self.data.definitions[d_nr as usize].returned_ref = ret_ref;
            self.data.definitions[d_nr as usize].returned_const = ret_const;
        } else {
            self.begin_final_body(d_nr);
        }

        self.vars
            .append(&mut self.data.bodies[d_nr as usize].variables);
        // `@FR-O-Borrow-Final`: a lambda's pass 2 starts from clean lists, as a function's does.
        if !self.first_pass {
            self.vars.strip_carried_deps();
        }
        for (a_nr, a) in arguments.iter().enumerate() {
            if self.first_pass {
                let v_nr = self.create_var(a.var_name(), &a.typedef);
                if v_nr != u16::MAX {
                    self.vars.become_argument(v_nr);
                    self.var_usages(v_nr, false);
                    // loft#1540 — `fn(p: const T) { … }` is value-const in its body exactly as
                    // a named function's parameter is (`parse_function`); set on both passes.
                    if a.constant {
                        self.vars.set_value_const(v_nr);
                    }
                }
            } else {
                self.change_var_type(a_nr as u16, &a.typedef);
                if a.constant {
                    self.vars.set_value_const(a_nr as u16);
                }
            }
        }
        // `@FR-F-ParamValue`, `@FR-F-ParamTuple`, `@FR-F-ParamScalar` — a lambda's by-value
        // parameters are its own, as a function's are.  The enclosing body's tuple seeds wait
        // for its preamble, built after this lambda: they are put back once its body is read.
        let outer_seeds = std::mem::take(&mut self.tuple_param_seeds);
        self.shadow_by_value_params();
        // @PLN115 tail — record each `fn(e: T)` lambda parameter's DECLARATION (pass 2,
        // recording on), consuming the positions `parse_arguments` captured, now that
        // the lambda's def_nr is known.  Same arg-index == var_nr as a plain fn param.
        if !self.first_pass {
            for (idx, pos, len) in std::mem::take(&mut self.pending_param_positions) {
                self.record_decl(
                    &pos,
                    len,
                    crate::resolution::Resolution::Local {
                        fn_def: d_nr,
                        var_nr: idx,
                    },
                );
            }
        }

        // loft#2614 — a lambda's declared parameters are the user's, as a function's are
        // (`parse_function`): named before the hidden `__closure` parameter exists, so an
        // unread `_x` still lists in `stack_trace()` and `__closure` does not.
        self.vars.mark_declared_parameters(&self.data, d_nr);
        // `@FR-I-Break` — a parameter written `iterator<T[#break]>`: its flag right after the
        // visible parameters, before the work buffers and `__closure`.
        self.declare_break_flags();
        // The codegen (line 40-46) reads definition attributes to assign argument positions.
        let outer_closure_param = self.closure_param;
        if !self.first_pass {
            let closure_rec = self.data.def(d_nr).closure_record();
            if closure_rec != u32::MAX {
                // #686 — repair any attribute pass 1 had to leave unresolved BEFORE the
                // body reads it for its type-check and storage shape.
                self.resolve_forward_captures(d_nr, closure_rec);
                let closure_tp = Type::Reference(closure_rec, Deps::none());
                // Add as definition attribute so codegen positions it on the stack.
                let a =
                    self.data
                        .add_attribute(&mut self.lexer, d_nr, "__closure", closure_tp.clone());
                self.data.definitions[d_nr as usize].attributes[a].name_made = true;
                let v_nr =
                    self.create_var(crate::variables::VarName::made("__closure"), &closure_tp);
                self.vars.become_argument(v_nr);
                self.closure_param = v_nr;
            }
        }

        // `@FR-L-CapWrite` — a local of this lambda that a closure nested in it writes is boxed
        // in a cell, as a function's is (`parse_function`): pass 1 listed it, pass 2 flips it
        // before the body reads it (P17-D12).
        if !self.first_pass
            && !crate::env_once!(std::env::var_os("LOFT_NO_LAMBDA_CLOSURE_PARENT").is_some())
        {
            self.flip_scalars_to_box_types();
        }
        self.seed_abstract_params();
        // Inside a nested `fn` its name is the function itself, so a lambda in the body may
        // capture it: the bind it stands for (`@FR-L-CapSelf`) is none of the body's.
        let self_targets = self.lambda_self_targets.clone();
        let first_binds = self.first_bind_targets.clone();
        let own_name = nested_name.map(|name| {
            self.lambda_self_targets.retain(|(t, _, _)| *t != name);
            self.first_bind_targets.retain(|t| *t != name);
            self.capture_context.retain(|(n, _)| *n != name);
            self.capture_owner.remove(&name);
            self.name_in_own_body(&name, &arguments)
        });
        self.parse_code();
        self.lambda_self_targets = self_targets;
        self.first_bind_targets = first_binds;
        if let Some(v) = own_name {
            self.bind_own_name(d_nr, v);
        }
        self.tuple_param_seeds = outer_seeds;
        self.closure_param = outer_closure_param;
        self.data.op_code(d_nr);
        if !self.first_pass {
            // A capture read on pass 1 made a placeholder variable; pass 2 reads the closure
            // record instead, so the placeholders its code does not name are retired.
            self.vars
                .retire_capture_placeholders(self.data.body(d_nr).code());
        } else if !crate::env_once!(std::env::var_os("LOFT_NO_LAMBDA_CLOSURE_PARENT").is_some()) {
            self.closure_parent_end(d_nr);
        }
        if !self.first_pass && self.lexer.diagnostics().error_count() == 0 {
            self.vars.refuse_untyped_members(
                &mut self.lexer,
                &self.data,
                &self.data.bodies[d_nr as usize].code,
            );
        }
        self.body_end(d_nr);
        self.data.bodies[d_nr as usize]
            .variables
            .append(&mut self.vars);

        // Plan-22 phase 02c (2026-05-12): collect mutations BEFORE
        // synthesize_closure_record so the synthesise step can
        // consult `data.def(d_nr).mutated_captures` to pick the
        // right attribute type (auto-Reference for mutated
        // Reference captures vs inline-bytes for everything else).
        // The collect helper accepts a missing closure_record and
        // takes the lambda's capture list instead.
        self.hand_out_held_defaults(d_nr, outer_context, &outer_vars);
        self.capture_chosen_closures(d_nr, &mut outer_vars);
        self.note_captured_own(d_nr);
        if !self.captured_names.is_empty() {
            collect_mutated_captures(
                &mut self.data,
                d_nr,
                &self.captured_names,
                self.rebound_captures.get(&d_nr).map_or(&[], Vec::as_slice),
            );
            self.note_relayed_capture_writes(outer_context, d_nr);
            // Plan-22 phase 02d-i (2026-05-12): accumulate scalar
            // mutated-captures onto the parent function's
            // `scalars_to_box` field.  Phase 02d-iii will use this
            // to rewrite outer bindings to hidden cells.  Detection-
            // only at this phase — no behavior change.
            accumulate_scalars_to_box(
                &mut self.data,
                outer_context,
                d_nr,
                &self.captured_names,
                &self.capture_owner,
                &self.capture_own,
                self.rebound_captures.get(&d_nr).map_or(&[], Vec::as_slice),
            );
            // Plan-22 phase 02d-ii — ensure a `__cell_<T>` struct
            // exists for every scalar-typed mutated capture, so
            // 02d-iii's outer-binding rewrite has a target type to
            // allocate.  Idempotent across all lambdas in the
            // compilation; gated on first_pass.
            self.synthesize_cell_structs(d_nr);
            // Plan-22 phase 02d-iii.e — pre-box `captured_names`
            // entries for names in the parent's scalars_to_box
            // BEFORE `synthesize_closure_record` builds the
            // record's attributes.  Without this, pass 1 freezes
            // the attribute as the un-flipped scalar (Integer)
            // and the closure record's storage layout uses 8B
            // inline instead of 12B share-by-DbRef — runtime
            // then misroutes writes through `OpSetInt` and
            // crashes on the locked store.
            box_captured_names_for_outer_scalars(
                &mut self.captured_names,
                &self.data,
                outer_context,
                &self.capture_owner,
                &self.capture_own,
            );
            self.note_value_capture_writes(d_nr, outer_context);
            self.synthesize_closure_record(d_nr, &lambda_name);
            // #314: remember this lambda so the enclosing body's end
            // can reject shared-mutable-scalar captures once
            // `scalars_to_box` is complete.
            if self.first_pass {
                self.fn_lambdas.entry(outer_context).or_default().push(d_nr);
            }
        }
        let captured = std::mem::replace(&mut self.captured_names, outer_captured);

        self.context = outer_context;
        self.vars = outer_vars;
        self.in_loop = outer_loop;
        self.capture_context = outer_capture;
        self.capture_const = self.capture_const_saved.pop().unwrap_or_default();
        self.capture_constants = self.capture_constants_saved.pop().unwrap_or_default();
        self.capture_own = self.capture_own_saved.pop().unwrap_or_default();
        self.capture_fn_lambda = self.capture_fn_lambda_saved.pop().unwrap_or_default();
        self.capture_held = self.capture_held_saved.pop().unwrap_or_default();
        self.capture_links = self.capture_links_saved.pop().unwrap_or_default();
        self.capture_owner = outer_owner;
        // The enclosing table is back, so a captured name can finally be asked what it is
        // bound to out here (@C115).
        self.vp_closure_census(d_nr);
        self.reject_written_link_captures(d_nr);
        self.reject_rebound_heap_parameter_captures(d_nr);
        self.relay_nested_captures(&captured);
        self.note_captured_vars(&captured);

        self.data.def_used(d_nr);

        // A lambda's own emit is the ONLY thing that may answer this question about it.
        // `emit_lambda_code` sets `last_closure_work_var` for a CAPTURING lambda and leaves
        // it alone for a non-capturing one, so a capturing lambda nested in the body just
        // parsed would otherwise still be the answer — and the assignment site would map
        // THIS fn-ref to a closure variable that lives in the inner lambda's table.  Native
        // then emits `var_??` for the closure argument and the program does not compile.
        // The named-function reset in `definitions.rs` states the same rule one scope out
        // (*"a lambda inside make_adder leaks last_closure_work_var into the next function
        // parsed"*); a lambda inside a lambda is the same leak within one body.
        self.last_closure_work_var = u16::MAX;
        self.emit_lambda_code(code, d_nr);

        // Build the user-visible function type from the declared arguments only.
        // Using data.attributes(d_nr) is wrong here: text_return() registers text work
        // variables (e.g. __work_1) as definition attributes for stack allocation, and
        // the second-pass closure injection also adds a hidden __closure attribute.
        // Neither should appear in the public Function type — only declared params do.
        let arg_types: Vec<Type> = arguments.iter().map(|a| a.typedef.clone()).collect();
        let ret_type = self.published_ret_type(d_nr, self.data.def(d_nr).returned().clone());
        // include the closure work var dep so that get_free_vars knows
        // a local ___clos_N variable owns the closure (and will free it).  Without
        // this dep, the Function arm in get_free_vars would emit a duplicate free.
        let dep = if self.last_closure_work_var == u16::MAX {
            Deps::none()
        } else {
            Deps::frame1(self.last_closure_work_var)
        };
        let consts = crate::data::ConstParams::from_flags(arguments.iter().map(|a| a.constant))
            .with_ret_ref(
                self.data.def(d_nr).returned_ref,
                self.data.def(d_nr).returned_const,
            );
        Type::Function(arg_types, Box::new(ret_type), dep, consts)
    }

    /// `@FR-L-FnNested` — the local a nested `fn` reads its own name as inside its body: the
    /// function itself over the captures THIS call was handed, borrowed for the call.  It is no
    /// capture, so the closure's record never holds the closure.
    fn name_in_own_body(&mut self, name: &str, arguments: &[Argument]) -> u16 {
        let ret =
            self.published_ret_type(self.context, self.data.def(self.context).returned().clone());
        let deps = if self.closure_param == u16::MAX {
            Deps::none()
        } else {
            Deps::frame1(self.closure_param)
        };
        let consts = crate::data::ConstParams::from_flags(arguments.iter().map(|a| a.constant))
            .with_ret_ref(
                self.data.def(self.context).returned_ref,
                self.data.def(self.context).returned_const,
            );
        let tp = Type::Function(
            arguments.iter().map(|a| a.typedef.clone()).collect(),
            Box::new(ret),
            deps,
            consts,
        );
        let v = self.create_var(crate::variables::VarName::written(name), &tp);
        // Pass 2 finds pass 1's local, typed before the captures were known.
        self.vars.set_type(v, tp);
        self.vars.defined(v);
        self.var_usages(v, true);
        v
    }

    /// Bind the name [`Self::name_in_own_body`] made, ahead of the body that reads it.
    fn bind_own_name(&mut self, d_nr: u32, v: u16) {
        let value = Value::FnRef(
            d_nr as i32,
            self.closure_param,
            Box::new(self.vars.tp(v).clone()),
        );
        let code = &mut self.data.bodies[d_nr as usize].code;
        if code.reads_var(v)
            && let Value::Block(body) = code.unspan_mut()
        {
            body.operators.insert(0, v_set(v, value));
        }
    }

    /// The type a `fn(…) -> τ { … }` lambda's header spells, for a generic literal reading its
    /// values to learn its instance (`Parser::discovering`): that read defines nothing, and a
    /// lambda parsed as one is a definition.  The body is still READ — a walk over its tokens
    /// would record ones no parse reads (a format string's holes) for the literal's second
    /// read to replay — against a table of its own, which the literal's read puts back.
    fn lambda_signature(&mut self) -> Type {
        let file = self.lexer.pos().file;
        let outer_vars =
            std::mem::replace(&mut self.vars, Function::new("__lambda", file.as_str()));
        self.lexer.token("(");
        let mut arguments = Vec::new();
        self.parse_arguments("__lambda", &mut arguments);
        self.lexer.token(")");
        let (result, ret_ref, ret_const) = if self.lexer.has_token("->") {
            let (tp, rr, rc, _) = self.parse_return_type(self.context);
            (tp, rr, rc)
        } else {
            (Type::Void, false, false)
        };
        let result = self.boxed_tuple_return(result);
        self.read_lambda_body(&arguments);
        self.vars = outer_vars;
        let arg_types: Vec<Type> = arguments.iter().map(|a| a.typedef.clone()).collect();
        let consts = crate::data::ConstParams::from_flags(arguments.iter().map(|a| a.constant))
            .with_ret_ref(ret_ref, ret_const);
        Type::Function(arg_types, Box::new(result), Deps::none(), consts)
    }

    /// A `|…| { … }` lambda for the same read: its parameter types come from the type that
    /// read is looking for, so it answers none, and the value holding it binds nothing
    /// (`Parser::discovery_skipped_lambda`).  Read as [`Self::lambda_signature`] reads a body.
    fn skip_short_lambda(&mut self, expect_close: bool) {
        let file = self.lexer.pos().file;
        let outer_vars =
            std::mem::replace(&mut self.vars, Function::new("__lambda", file.as_str()));
        let mut arguments = Vec::new();
        if expect_close {
            while let Some(name) = self.lexer.has_identifier() {
                arguments.push(Argument {
                    name,
                    typedef: Type::Unknown(0),
                    default: Value::Null,
                    constant: false,
                    ref_pos: (0, 0),
                    const_pos: (0, 0),
                    name_made: false,
                });
                if !self.lexer.has_token(",") {
                    break;
                }
            }
            self.lexer.token("|");
        }
        self.read_lambda_body(&arguments);
        self.vars = outer_vars;
        self.discovery_skipped_lambda = true;
    }

    /// Read a discovered lambda's body with its parameters in scope; what it reports is the
    /// lambda's own second read's to say.
    fn read_lambda_body(&mut self, arguments: &[Argument]) {
        let mark = self.lexer.diagnostics().mark();
        for a in arguments {
            self.create_var(a.var_name(), &a.typedef);
        }
        let outer_loop = self.in_loop;
        self.in_loop = false;
        let mut body = Value::Null;
        self.parse_block("lambda", &mut body, &Type::Unknown(0));
        self.in_loop = outer_loop;
        self.lexer.rewind_diagnostics(mark);
    }

    // <short-lambda> ::= '||' ['->' type] block              (expect_close=false)
    //                  | '|' [param {',' param}] '|' ['->' type] block  (expect_close=true)
    // param ::= ident [':' type]
    // `expect_close` is true when the opening `|` was consumed (params may follow);
    // false when `||` was consumed (zero params, no closing `|`).
    // Types are inferred from `lambda_hint` (set by the call-site parser) when omitted.
    // Produces Type::Function; runtime representation is d_nr as i32, same as fn-ref.
    /// loft#2188 — a lambda's body is a return position of its own, not the bind around it;
    /// neither does the outer assignment's destination slot refer to a variable in the
    /// lambda's own frame (`assign_target` / `assign_replaces` / `append_dest`).
    pub(crate) fn parse_lambda_short(&mut self, code: &mut Value, expect_close: bool) -> Type {
        let outer_bind_rhs = std::mem::replace(&mut self.in_bind_rhs, false);
        let outer_assign_target = std::mem::replace(&mut self.assign_target, u16::MAX);
        let outer_assign_replaces = std::mem::replace(&mut self.assign_replaces, false);
        let outer_append_dest = std::mem::replace(&mut self.append_dest, u16::MAX);
        // `@FR-N-Guard` — a lambda is a function of its own: no proof of the enclosing one
        // reaches its names, which are numbered apart; its captures keep the proofs that hold
        // at the build.
        let outer_facts = self.enter_lambda_facts();
        // A call named before the lambda is no tail of its body (`late_lambda_returns`).
        let outer_forward = self.last_forward_call.take();
        let tp = self.parse_lambda_short_body(code, expect_close);
        self.leave_lambda_facts(outer_facts);
        self.last_forward_call = outer_forward;
        self.in_bind_rhs = outer_bind_rhs;
        self.assign_target = outer_assign_target;
        self.assign_replaces = outer_assign_replaces;
        self.append_dest = outer_append_dest;
        tp
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one context save/restore spans the whole body; a split would need unsafe borrowing"
    )]
    fn parse_lambda_short_body(&mut self, code: &mut Value, expect_close: bool) -> Type {
        if self.discovering > 0 {
            self.skip_short_lambda(expect_close);
            return Type::Unknown(0);
        }
        let lambda_name = self.next_lambda_name();
        let stored_name = format!("n_{lambda_name}");

        // Capture hint types before entering the new context.  The overload set this lambda is
        // a direct argument of (`Self::unhinted_set`) is taken here, so a lambda in its body
        // does not read it as its own call's.
        let unhinted_set = self.unhinted_set.take();
        let hint_params_ret = self.lambda_hint();
        let (hint_params, hint_consts): (Vec<Type>, crate::data::ConstParams) =
            if let Type::Function(pts, _, _, consts) = &hint_params_ret {
                (pts.clone(), *consts)
            } else {
                (Vec::new(), crate::data::ConstParams::NONE)
            };

        // Parse parameter list from `|p1 [: T], p2 [: T], …|`.
        // When expect_close=false (`||` was consumed), there are no params and no closing `|`.
        let mut param_names: Vec<String> = Vec::new();
        let mut param_types: Vec<Type> = Vec::new();
        if expect_close {
            while !self.lexer.peek_token("|") && !self.lexer.peek_token("{") {
                let Some(pname) = self.lexer.has_identifier() else {
                    break;
                };
                let idx = param_names.len();
                let tp = if self.lexer.has_token(":") {
                    // type annotations are not allowed in |x| short-form lambdas (@C62).
                    // Use the long form fn(x: type) -> ret { body } instead.
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Type annotations are not allowed in |x| lambdas — \
                         use fn({pname}: <type>) {{ ... }} instead \
                         (add `-> <ret>` only for non-void returns; \
                         `-> void` is not a valid type)"
                    );
                    // Consume the type token so parsing can continue.
                    let _ = self.lexer.has_identifier();
                    // Infer from hint to keep parsing viable.
                    hint_params.get(idx).cloned().unwrap_or(Type::Unknown(0))
                } else {
                    // Infer from hint.
                    hint_params.get(idx).cloned().unwrap_or(Type::Unknown(0))
                };
                param_names.push(pname);
                param_types.push(tp);
                if !self.lexer.has_token(",") {
                    break;
                }
            }
            self.lexer.token("|"); // consume closing `|`
        }

        // Build Argument list for function registration.
        let arguments: Vec<Argument> = param_names
            .iter()
            .zip(param_types.iter())
            .enumerate()
            .map(|(i, (n, t))| Argument {
                name: n.clone(),
                typedef: t.clone(),
                default: Value::Null,
                constant: hint_consts.is(i),
                ref_pos: (0, 0),
                const_pos: (0, 0),
                name_made: false,
            })
            .collect();

        // Error on second pass for any parameter whose type is still Unknown.
        if !self.first_pass {
            for a in &arguments {
                if a.typedef.is_unknown()
                    && let Some(set) = unhinted_set.as_ref()
                {
                    // `@FR-Disp-Hint` — the call is to a name with several definitions, so none
                    // of them types the lambda; the refusal names them, as a free set's does.
                    self.unhinted_set_refused = true;
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        code = "untyped-lambda-at-overload-set",
                        "cannot infer the type of lambda parameter '{}': {set}, so no single \
                         definition types the lambda — write its types, `fn({}: <type>) -> <ret> {{ … }}`",
                        a.name,
                        a.name
                    );
                    self.lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Conditional,
                        title: format!(
                            "spell the lambda `fn({}: <type>) -> <ret> {{ … }}` with the types the intended definition takes",
                            a.name
                        ),
                        condition: Some(
                            "the type picks the definition the call is meant to reach".to_string(),
                        ),
                        edit: None,
                        concept: "multiple dispatch",
                        concept_ref: "@F122",
                    });
                } else if a.typedef.is_unknown() {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Cannot infer type for lambda parameter '{}'; pass the lambda where the expected type is known, or use fn(name: <type>) {{ ... }} (add `-> <ret>` only for non-void returns)",
                        a.name
                    );
                }
            }
        }

        let outer_context = self.context;
        self.split_rebound_names();
        let mut outer_vars = std::mem::replace(
            &mut self.vars,
            Function::new(&lambda_name, self.lexer.pos().file.as_str()),
        );
        let outer_loop = self.in_loop;
        self.in_loop = false;
        // save outer scope variable names/types for capture detection.
        let (outer_capture, outer_owner) = self.enter_capture_scope(&outer_vars, outer_context);
        let outer_captured = std::mem::take(&mut self.captured_names);

        self.context = if self.first_pass {
            self.data
                .add_made_fn(&mut self.lexer, &lambda_name, &arguments)
        } else {
            self.data.made_nr(&stored_name)
        };
        if self.context == u32::MAX {
            self.context = outer_context;
            self.vars = outer_vars;
            self.in_loop = outer_loop;
            self.capture_context = outer_capture;
            self.capture_const = self.capture_const_saved.pop().unwrap_or_default();
            self.capture_constants = self.capture_constants_saved.pop().unwrap_or_default();
            self.capture_own = self.capture_own_saved.pop().unwrap_or_default();
            self.capture_fn_lambda = self.capture_fn_lambda_saved.pop().unwrap_or_default();
            self.capture_held = self.capture_held_saved.pop().unwrap_or_default();
            self.capture_links = self.capture_links_saved.pop().unwrap_or_default();
            self.capture_owner = outer_owner;
            self.captured_names = outer_captured;
            return Type::Unknown(0);
        }
        let d_nr = self.context;
        if self.first_pass
            && let Some(callee) = self.pending_reduce_fwd_init.take()
        {
            self.late_lambda_returns.push((d_nr, callee, true));
        }
        self.note_lambda_written_in(outer_context, d_nr);

        // return-type annotations are not allowed in |x| short-form lambdas.
        let has_arrow = self.lexer.has_token("->");
        let result = if has_arrow {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Return-type annotations are not allowed in |x| lambdas — \
                 use fn(…) -> <ret> {{ ... }} instead"
            );
            self.parse_type_full(d_nr, true).unwrap_or(Type::Void)
        } else if let Type::Function(_, ret, ..) = &hint_params_ret {
            *ret.clone()
        } else {
            Type::Void
        };
        if self.first_pass {
            // loft#945 — pass 1 takes the hint's return type too, not only an explicit
            // `->`.  Storing `Void` here and letting pass 2 force the hint meant the two
            // passes parsed the body against different return types: a text-returning
            // callback promotes a work buffer into a hidden PARAMETER while its body
            // parses, so the signature grew on pass 2 alone and
            // `xs.reduce("", |a, x| { "{a}{x}" })` died on the H5 two-pass contract.
            // Left `Void` only when nothing names the return — `block_result` infers it
            // from the body then, at the same point on both passes.
            let known = if has_arrow || !(result.is_unknown() || matches!(result, Type::Void)) {
                result.clone()
            } else {
                Type::Void
            };
            // A lifetime-bearing tuple return is boxed exactly as a named function's is
            // (loft#1349) — see `Parser::boxed_tuple_return`; the same step on both
            // passes, so the signature does not move between them.
            let known = self.boxed_tuple_return(known);
            self.data.set_returned(d_nr, known);
        } else if !result.is_unknown() && !matches!(result, Type::Void) {
            // On second pass, force-update the return type from hint or annotation.
            let boxed = self.boxed_tuple_return(result.clone());
            self.data.definitions[d_nr as usize].returned = boxed;
        }

        self.vars
            .append(&mut self.data.bodies[d_nr as usize].variables);
        // `@FR-O-Borrow-Final`: a lambda's pass 2 starts from clean lists, as a function's does.
        if !self.first_pass {
            self.vars.strip_carried_deps();
        }
        for (a_nr, a) in arguments.iter().enumerate() {
            if self.first_pass {
                let v_nr = self.create_var(a.var_name(), &a.typedef);
                if v_nr != u16::MAX {
                    self.vars.become_argument(v_nr);
                    self.var_usages(v_nr, false);
                    // loft#1540 — a parameter the hint says is `const` (an element of a const
                    // collection handed to `map`'s callback) is read-only in the body.
                    if a.constant {
                        self.vars.set_value_const(v_nr);
                    }
                }
            } else {
                self.widen_lambda_parameter(a_nr as u16, &a.typedef, arguments.len());
                self.change_var_type(a_nr as u16, &a.typedef);
                if a.constant {
                    self.vars.set_value_const(a_nr as u16);
                }
                // Force-update the data definition with the inferred type.
                // `set_attr_type` panics on non-unknown, so write directly.
                // (First pass stored Unknown(0); typedef.rs may have resolved that to a
                // concrete type before the second pass, so we can't rely on is_unknown().)
                if !a.typedef.is_unknown() {
                    self.data.definitions[d_nr as usize].attributes[a_nr].typedef =
                        a.typedef.clone();
                }
            }
        }

        // `@FR-F-ParamValue`, `@FR-F-ParamTuple`, `@FR-F-ParamScalar` — by-value parameters
        // are the lambda's own, as in the `fn(…)` form (`parse_lambda_body`).
        let outer_seeds = std::mem::take(&mut self.tuple_param_seeds);
        self.shadow_by_value_params();
        // loft#2614 — the declared parameters are the user's (`parse_lambda_body` above).
        self.vars.mark_declared_parameters(&self.data, d_nr);
        // Mirror `parse_lambda` (the `fn(){}` form): on the second pass, add the
        // `__closure` attribute + set `closure_param` so the body reads captured
        // outer variables from the closure record.  Without this the short `|x|`
        // form could not capture (formal D-clo-1) — the two lambda syntaxes are now
        // captured identically (pure sugar), matching what a user expects.  INERT for
        // a non-capturing lambda: no captures ⇒ no closure record ⇒ `closure_rec ==
        // u32::MAX` ⇒ the block is a no-op, so an ordinary `|x| { x*2 }` map callback
        // lowers exactly as before.
        let outer_closure_param = self.closure_param;
        if !self.first_pass {
            let closure_rec = self.data.def(d_nr).closure_record();
            if closure_rec != u32::MAX {
                let closure_tp = Type::Reference(closure_rec, Deps::none());
                let a =
                    self.data
                        .add_attribute(&mut self.lexer, d_nr, "__closure", closure_tp.clone());
                self.data.definitions[d_nr as usize].attributes[a].name_made = true;
                let v_nr =
                    self.create_var(crate::variables::VarName::made("__closure"), &closure_tp);
                self.vars.become_argument(v_nr);
                self.closure_param = v_nr;
            }
        }

        // loft#945 — with no `-> τ` (the short form forbids one) and no return in the
        // hint that placed this lambda (`map`'s callback: its `U` is free), the body IS
        // the declaration.  `block_result` adopts the tail's type at the tail, where the
        // return machinery can still act on it; see `Parser::infer_ret_defs` for why
        // anywhere later is the H5 two-pass contract violation.
        // Nothing named the return: no `-> τ`, and the hint either is not a function type
        // at all (`Void` here) or names no return (`Unknown` — `map`'s callback).
        let infer_ret = !has_arrow && (result.is_unknown() || matches!(result, Type::Void));
        if infer_ret {
            self.infer_ret_defs.insert(d_nr);
        }
        // `@FR-L-CapWrite` — as in `parse_lambda_body`: a local a nested closure writes is a cell.
        if !self.first_pass
            && !crate::env_once!(std::env::var_os("LOFT_NO_LAMBDA_CLOSURE_PARENT").is_some())
        {
            self.flip_scalars_to_box_types();
        }
        self.seed_abstract_params();
        self.parse_code();
        self.tuple_param_seeds = outer_seeds;
        if infer_ret {
            self.infer_ret_defs.remove(&d_nr);
        }
        self.closure_param = outer_closure_param;
        self.data.op_code(d_nr);
        if !self.first_pass {
            // A capture read on pass 1 made a placeholder variable; pass 2 reads the closure
            // record instead, so the placeholders its code does not name are retired.
            self.vars
                .retire_capture_placeholders(self.data.body(d_nr).code());
        } else if !crate::env_once!(std::env::var_os("LOFT_NO_LAMBDA_CLOSURE_PARENT").is_some()) {
            self.closure_parent_end(d_nr);
        }
        if !self.first_pass && self.lexer.diagnostics().error_count() == 0 {
            self.vars.refuse_untyped_members(
                &mut self.lexer,
                &self.data,
                &self.data.bodies[d_nr as usize].code,
            );
        }
        self.body_end(d_nr);
        self.data.bodies[d_nr as usize]
            .variables
            .append(&mut self.vars);

        // synthesize closure record if any captures were detected.
        // Plan-22 phase 02c (2026-05-12): collect mutations BEFORE
        // synthesize_closure_record so the synthesise step can
        // consult `data.def(d_nr).mutated_captures` to pick the
        // right attribute type (auto-Reference for mutated
        // Reference captures vs inline-bytes for everything else).
        // The collect helper accepts a missing closure_record and
        // takes the lambda's capture list instead.
        self.hand_out_held_defaults(d_nr, outer_context, &outer_vars);
        self.capture_chosen_closures(d_nr, &mut outer_vars);
        self.note_captured_own(d_nr);
        if !self.captured_names.is_empty() {
            collect_mutated_captures(
                &mut self.data,
                d_nr,
                &self.captured_names,
                self.rebound_captures.get(&d_nr).map_or(&[], Vec::as_slice),
            );
            self.note_relayed_capture_writes(outer_context, d_nr);
            // Plan-22 phase 02d-i (2026-05-12): accumulate scalar
            // mutated-captures onto the parent function's
            // `scalars_to_box` field.  Phase 02d-iii will use this
            // to rewrite outer bindings to hidden cells.  Detection-
            // only at this phase — no behavior change.
            accumulate_scalars_to_box(
                &mut self.data,
                outer_context,
                d_nr,
                &self.captured_names,
                &self.capture_owner,
                &self.capture_own,
                self.rebound_captures.get(&d_nr).map_or(&[], Vec::as_slice),
            );
            // Plan-22 phase 02d-ii — ensure a `__cell_<T>` struct
            // exists for every scalar-typed mutated capture, so
            // 02d-iii's outer-binding rewrite has a target type to
            // allocate.  Idempotent across all lambdas in the
            // compilation; gated on first_pass.
            self.synthesize_cell_structs(d_nr);
            // Plan-22 phase 02d-iii.e — pre-box `captured_names`
            // entries for names in the parent's scalars_to_box
            // BEFORE `synthesize_closure_record` builds the
            // record's attributes.  Without this, pass 1 freezes
            // the attribute as the un-flipped scalar (Integer)
            // and the closure record's storage layout uses 8B
            // inline instead of 12B share-by-DbRef — runtime
            // then misroutes writes through `OpSetInt` and
            // crashes on the locked store.
            box_captured_names_for_outer_scalars(
                &mut self.captured_names,
                &self.data,
                outer_context,
                &self.capture_owner,
                &self.capture_own,
            );
            self.note_value_capture_writes(d_nr, outer_context);
            self.synthesize_closure_record(d_nr, &lambda_name);
            // #314: remember this lambda so the enclosing body's end
            // can reject shared-mutable-scalar captures once
            // `scalars_to_box` is complete.
            if self.first_pass {
                self.fn_lambdas.entry(outer_context).or_default().push(d_nr);
            }
        }
        let captured = std::mem::replace(&mut self.captured_names, outer_captured);

        self.context = outer_context;
        self.vars = outer_vars;
        self.in_loop = outer_loop;
        self.capture_context = outer_capture;
        self.capture_const = self.capture_const_saved.pop().unwrap_or_default();
        self.capture_constants = self.capture_constants_saved.pop().unwrap_or_default();
        self.capture_own = self.capture_own_saved.pop().unwrap_or_default();
        self.capture_fn_lambda = self.capture_fn_lambda_saved.pop().unwrap_or_default();
        self.capture_held = self.capture_held_saved.pop().unwrap_or_default();
        self.capture_links = self.capture_links_saved.pop().unwrap_or_default();
        self.capture_owner = outer_owner;
        // The enclosing table is back, so a captured name can finally be asked what it is
        // bound to out here (@C115).
        self.vp_closure_census(d_nr);
        self.reject_written_link_captures(d_nr);
        self.reject_rebound_heap_parameter_captures(d_nr);
        self.relay_nested_captures(&captured);
        self.note_captured_vars(&captured);

        self.settle_lambda_answer(d_nr);
        self.data.def_used(d_nr);

        // See the twin in `parse_lambda`: only this lambda's own emit may answer.
        self.last_closure_work_var = u16::MAX;
        self.emit_lambda_code(code, d_nr);

        // The public Function type is the DECLARED parameters only — the first
        // `param_names.len()` attributes.  Later attributes are hidden injections
        // (text `__work_*` work-refs, the `__closure` record param added above for a
        // capturing lambda) and must NOT appear in the type, or the arity check at a
        // `.map(f)` call site would see the extra param and reject (matches the
        // `fn(){}` form, which builds its type from `arguments`, not `data.attributes`).
        let n_params = param_names.len();
        let arg_types: Vec<Type> = (0..n_params)
            .map(|a| self.data.attr_type(d_nr, a))
            .collect();
        let ret_type = self.published_ret_type(d_nr, self.data.def(d_nr).returned().clone());
        // include closure work var dep (same as fn-form lambda).
        let dep = if self.last_closure_work_var == u16::MAX {
            Deps::none()
        } else {
            Deps::frame1(self.last_closure_work_var)
        };
        let consts = crate::data::ConstParams::from_flags(arguments.iter().map(|a| a.constant))
            .with_ret_ref(
                self.data.def(d_nr).returned_ref,
                self.data.def(d_nr).returned_const,
            );
        Type::Function(arg_types, Box::new(ret_type), dep, consts)
    }

    // emit the lambda value — plain Int(d_nr) for non-capturing
    // lambdas, or an Insert block that allocates and populates the closure record.
    /// @C38 — the record is filled here, at the definition: a read-only scalar capture is the value
    /// it has now.
    fn emit_lambda_code(&mut self, code: &mut Value, d_nr: u32) {
        self.emit_lambda_code_in(code, d_nr, None);
    }

    /// [`Self::emit_lambda_code`], with the closure record built into `reuse_w` when given —
    /// the `__clos` variable an instance inherited from its template, re-emitted for the
    /// instance's own record ([`Parser::instantiate_template_lambda`]).
    #[allow(clippy::similar_names)]
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn emit_lambda_code_in(
        &mut self,
        code: &mut Value,
        d_nr: u32,
        reuse_w: Option<u16>,
    ) {
        let closure_rec_d = self.data.def(d_nr).closure_record();
        self.last_closure_lambda = if closure_rec_d == u32::MAX {
            u32::MAX
        } else {
            d_nr
        };
        if closure_rec_d != u32::MAX
            && self.first_pass
            && self.context != u32::MAX
            && !crate::env_once!(std::env::var_os("LOFT_NO_UNSETTLED_COPY").is_some())
            && !self.data.def(self.context).returned().is_optional()
            && let Type::Function(params, ret, _, consts) =
                self.data.def(self.context).returned().base()
        {
            // `@FR-O-Borrow-Final` — pass 2 publishes the closure work var below; pass 1 builds no
            // record, so it publishes the placeholder a caller reads in its place.
            let tp = Type::Function(
                params.clone(),
                ret.clone(),
                Deps::callee_frame_seen(),
                *consts,
            );
            self.data.definitions[self.context as usize].returned = tp;
        }
        if closure_rec_d != u32::MAX && self.first_pass {
            self.note_captured_head_candidates(closure_rec_d);
        }
        if closure_rec_d != u32::MAX && !self.first_pass {
            // A5.6-1/2 (16-byte fn-ref + embedded closure):
            // Allocate and populate the closure record at lambda DEFINITION time.
            // Embed the closure DbRef into a 16-byte fn-ref slot so the closure
            // travels with the fn-ref even when it escapes its defining scope.
            //
            // Layout of the 16-byte fn-ref frame slot:
            //   bytes  0.. 4: d_nr (i32, function definition number)
            //   bytes  4..16: closure DbRef (12 bytes; null = no closure)
            //
            // w (___clos_N) is added to work_refs so parse_code inserts Set(w,Null)
            // at the START of the enclosing function body, pre-reserving w's slot
            // in the outer scope — FreeStack cannot clobber it.
            //
            // The fn_ref_var (__fn_ref_N) holds [d_nr, closure DbRef] as 16 bytes.
            // At call sites, fn_call_ref reads the embedded DbRef and pushes it as
            // the hidden __closure arg automatically — no explicit injection needed.
            let rec_tp = Type::Reference(closure_rec_d, Deps::none());
            let w = if let Some(w) = reuse_w {
                self.vars.set_type(w, rec_tp.clone());
                w
            } else {
                let w = self.create_unique("__clos", &rec_tp);
                self.vars.defined(w);
                // Register w as a work-ref so parse_code inserts Set(w,Null) at fn start.
                self.vars.add_to_work_refs(w);
                w
            };
            let tp_nr = i32::from(self.data.def(closure_rec_d).known_type());
            // Build fn_type for fn_ref_var: visible params (excluding __closure) + ret.
            let n_all_attrs = self.data.attributes(d_nr);
            let has_closure_attr =
                n_all_attrs > 0 && self.data.attr_label(d_nr, n_all_attrs - 1) == "__closure";
            let n_visible = if has_closure_attr {
                n_all_attrs - 1
            } else {
                n_all_attrs
            };
            let visible_params: Vec<Type> = (0..n_visible)
                .map(|aid| self.data.attr_type(d_nr, aid).clone())
                .collect();
            let ret_tp = self.published_ret_type(d_nr, self.data.def(d_nr).returned().clone());
            // fn-ref depends on closure work var `w` so that
            // get_free_vars does not emit OpFreeRef for the closure record
            // before the fn-ref escapes the defining scope.
            let visible_consts = crate::data::ConstParams::from_flags(
                (0..n_visible).map(|aid| self.data.def(d_nr).attributes()[aid].value_const),
            );
            let fn_type = Type::Function(
                visible_params,
                Box::new(ret_tp.clone()),
                Deps::frame1(w),
                visible_consts,
            );
            let mut alloc_steps: Vec<Value> = Vec::new();
            // `@FR-L-CapOwn` — the stores this rebuild DISPLACES, spliced in front below.
            let mut displaced: Vec<Value> = Vec::new();
            // Allocate and populate the closure record w.
            alloc_steps.push(crate::data::v_set(w, Value::Null));
            alloc_steps.push(self.cl("OpDatabase", &[Value::Var(w), Value::Int(tp_nr)]));
            let n_attrs = self.data.attributes(closure_rec_d);
            let mut captured_var_nrs: Vec<u16> = Vec::new();
            // loft#1874 — a fn field's UNION record carries every lambda's captures; this build
            // fills only its own lambda's, which are the attributes of that lambda's own record.
            // Filled by name from this scope, another lambda's capture would be taken too
            // wherever a local happens to share its name.
            let own_rec = if self.data.def(closure_rec_d).is_union_record() {
                let lambda = &self.data.def(d_nr).name;
                let bare = lambda.strip_prefix("n_").unwrap_or(lambda);
                self.data
                    .made_nr(&bare.replacen("__lambda_", "__closure_", 1))
            } else {
                u32::MAX
            };
            for aid in 0..n_attrs {
                let slot_name = self.data.attr_name(closure_rec_d, aid);
                // The name this lambda captures the slot as: the slot's own, or the one its
                // alias stands for (loft#1874).
                let cap_name = self
                    .capture_alias
                    .iter()
                    .find(|((l, _), alias)| *l == d_nr && **alias == slot_name)
                    .map_or_else(
                        || self.spelled_slot(d_nr, &slot_name),
                        |((_, orig), _)| orig.clone(),
                    );
                if own_rec != u32::MAX
                    && (self.data.attr(own_rec, &self.own_slot(d_nr, &cap_name)) == usize::MAX
                        || self.capture_attr(d_nr, closure_rec_d, &cap_name) != aid)
                {
                    continue;
                }
                // loft#2131 — an OWNER slot (`add_capture_owner_slots`) is written by the scope
                // pass, from the capture's owner witness, and by nothing here.
                if slot_name
                    .strip_suffix("__own")
                    .is_some_and(|base| self.data.attr(closure_rec_d, base) != usize::MAX)
                {
                    continue;
                }
                if let Some(name) = cap_name.strip_suffix(super::closures::LINK_SLOT) {
                    let fill = self.relayed_capture_read(&cap_name).or_else(|| {
                        let v = self.vars.var(crate::variables::VarName::written(name));
                        (v != u16::MAX).then_some(Value::Var(v))
                    });
                    if let Some(fill) = fill {
                        alloc_steps.push(self.set_field_no_check(
                            closure_rec_d,
                            aid,
                            0,
                            Value::Var(w),
                            fill,
                        ));
                    }
                    continue;
                }
                // loft#1869 — a fn-ref's closure half fills from the record local behind it,
                // named as the capture is (a frame's own slot, loft#2886, is `f<frame>__<name>`).
                let fn_ref_half = slot_name
                    .strip_suffix("__clos")
                    .filter(|base| self.data.attr(closure_rec_d, base) != usize::MAX)
                    .and_then(|_| cap_name.strip_suffix("__clos"))
                    .map(str::to_string);
                let v_nr = self.vars.var(crate::variables::VarName::written(
                    fn_ref_half.as_deref().unwrap_or(&cap_name),
                ));
                // `@FR-L-CapScalar` — a value struct held inline is a copy the record owns, not a
                // store it shares: the variable stays its frame's own (`Parser::capture_storage`).
                let attr_tp = self.data.attr_type(closure_rec_d, aid);
                let inline_copy = self.data.inline_value_capture(&attr_tp);
                let inline_nullable = match attr_tp.base() {
                    Type::Enum(syn, true, _) if inline_copy => Some(*syn),
                    _ => None,
                };
                self.note_watched_read(v_nr, true);
                if v_nr != u16::MAX && !inline_copy {
                    captured_var_nrs.push(v_nr);
                    *self
                        .closure_capture_builds
                        .entry((self.context, v_nr))
                        .or_insert(0) += 1;
                    // mark as captured so test_used does not emit
                    // a false "never read" warning.  Do NOT call var_usages —
                    // that would interfere with the dead-assignment check.
                    self.vars.set_captured(v_nr);
                } else if v_nr != u16::MAX {
                    // The copy reads the variable here, as `b = a` does.
                    self.var_usages(v_nr, true);
                }
                // loft#1236 — fill from however THIS scope NAMES the capture, and its own
                // closure field comes first: a lambda that names an outer binding gets a
                // placeholder variable in its own table, which pass 2 never assigns because
                // the read goes through the record.  Filling from that placeholder handed the
                // inner record an unallocated slot (an internal compiler error) and, where it
                // survived, an inline scalar where the outer half had a boxed cell.  A name
                // this scope really OWNS is not in its record, so it falls through to the
                // local — which is every one-level capture.
                let fill = self.relayed_capture_read(&cap_name).or_else(|| {
                    (v_nr != u16::MAX).then(|| {
                        if fn_ref_half.is_some() {
                            self.cl("OpFnRefClosure", &[Value::Var(v_nr)])
                        } else if self.vars.is_store_text_link(v_nr) {
                            // `@FR-L-CapScalar` — a link to a text field or element holds the
                            // slot's `DbRef`, so its text is read as the field's is.
                            self.store_text_link_place(v_nr)
                        } else {
                            let held = self.captured_link_fill(&cap_name);
                            if let Some(h) = held {
                                self.vars.set_captured(h);
                            }
                            Value::Var(held.unwrap_or(v_nr))
                        }
                    })
                });
                if let Some(fill) = fill {
                    if v_nr != u16::MAX {
                        // `@FR-L-CapHeap` — give a NULL collection capture its slot BEFORE the fill
                        // below copies the handle, or there is nothing for the lambda to share.
                        let backing = self.null_local_slot(v_nr);
                        alloc_steps.extend(backing);
                    }
                    // `@FR-L-CapOwn` — release the store this capture slot DISPLACES.
                    // A capture whose type owns a droppable gives the record a drop cascade,
                    // and the record's rebuild then releases what it displaces through a
                    // snapshot: the hook, then the store (`Scopes::displaced_drop`).  A free
                    // here ran first, without the hook, and the snapshot's cascade read the
                    // store it had freed (a record capture in a loop).
                    // `@FR-H-FreeTwice` — the snapshot releases EVERY slot of the record, so the
                    // question is the record's: a cell beside a droppable capture (`k += 1` next
                    // to `w: vector<H>`) was released here and again by the snapshot's cascade.
                    let snapshot_releases = self
                        .data
                        .type_owns_droppable_anywhere(&self.data.attr_type(closure_rec_d, aid))
                        || (crate::keys::record_snapshot_releases()
                            && self.data.type_owns_droppable_anywhere(&Type::Reference(
                                closure_rec_d,
                                crate::data::Deps::none(),
                            )));
                    if v_nr != u16::MAX
                        && !inline_copy
                        && self.assign_target != v_nr
                        && !snapshot_releases
                        && !crate::parser::vectors::is_collection(self.vars.tp(v_nr))
                        && matches!(
                            self.data.attr_type(closure_rec_d, aid).base(),
                            Type::Reference(_, _) | Type::Enum(_, true, _)
                        )
                    {
                        let pos = self
                            .database
                            .position(self.data.def(closure_rec_d).known_type(), &slot_name);
                        let held =
                            self.cl("OpGetDbRef", &[Value::Var(w), Value::Int(i32::from(pos))]);
                        let release = self.cl("OpFreeRefIfDistinct", &[held, fill.clone()]);
                        let is_null = self.cl("OpRefIsNull", &[Value::Var(w)]);
                        let has_store = self.cl("OpConvBoolFromRef", &[Value::Var(w)]);
                        let exists = crate::data::v_if(is_null, Value::Boolean(false), has_store);
                        displaced.push(crate::data::v_if(exists, release, Value::Null));
                    } else if v_nr != u16::MAX
                        && !inline_copy
                        && self.assign_target != v_nr
                        && snapshot_releases
                        && crate::keys::snapshot_keeps_refill()
                        && matches!(
                            self.data.attr_type(closure_rec_d, aid).base(),
                            Type::Reference(_, _) | Type::Enum(_, true, _)
                        )
                    {
                        // `@FR-L-CapOwn` — the record's snapshot releases what the rebuild
                        // DISPLACES, and a slot naming the store it is filled with again is not
                        // displaced: the old slot lets go of it first, so the snapshot's cascade
                        // skips it, as `OpFreeRefIfDistinct` does on the route without one.
                        let pos = self
                            .database
                            .position(self.data.def(closure_rec_d).known_type(), &slot_name);
                        let at = Value::Int(i32::from(pos));
                        let held = self.cl("OpGetDbRef", &[Value::Var(w), at.clone()]);
                        let same = self.cl("OpDistinctStore", &[held, fill.clone()]);
                        let null = self.cl("OpNullRefSentinel", &[]);
                        let detach = self.cl("OpSetDbRef", &[Value::Var(w), at, null]);
                        let keep = crate::data::v_if(same, Value::Null, detach);
                        let is_null = self.cl("OpRefIsNull", &[Value::Var(w)]);
                        let has_store = self.cl("OpConvBoolFromRef", &[Value::Var(w)]);
                        let exists = crate::data::v_if(is_null, Value::Boolean(false), has_store);
                        displaced.push(crate::data::v_if(exists, keep, Value::Null));
                    }
                    if let Some(syn) = inline_nullable {
                        // `@FR-L-CapScalar` — a `V?` held inline is the tagged slot a struct's
                        // `V?` field is, written as one (`emit_nullable_slot_write`); the record
                        // was minted just above, so the slot holds nothing yet.
                        let pos = self
                            .database
                            .position(self.data.def(closure_rec_d).known_type(), &slot_name);
                        let enum_kt = i32::from(self.data.def(syn).known_type());
                        let slot = self.cl(
                            "OpGetField",
                            &[
                                Value::Var(w),
                                Value::Int(i32::from(pos)),
                                Value::Int(enum_kt),
                            ],
                        );
                        // A slot relayed from the enclosing lambda's record is that record's
                        // tagged slot: copied whole, tag and payload.
                        let relayed_slot = self.relayed_capture_attr(&cap_name).is_some_and(
                            |(rec, fnr)| matches!(self.data.attr_type(rec, fnr).base(), Type::Enum(s, true, _) if *s == syn),
                        );
                        if relayed_slot {
                            alloc_steps
                                .push(self.cl("OpCopyRecord", &[fill, slot, Value::Int(enum_kt)]));
                        } else {
                            let write = self.emit_nullable_slot_write(syn, &slot, fill, true);
                            alloc_steps.extend(write);
                        }
                    } else {
                        alloc_steps.push(self.set_field_no_check(
                            closure_rec_d,
                            aid,
                            0,
                            Value::Var(w),
                            fill,
                        ));
                    }
                    if v_nr != u16::MAX && self.vars.rebind_must_mint(v_nr) {
                        let pos = self
                            .database
                            .position(self.data.def(closure_rec_d).known_type(), &slot_name);
                        let held = self
                            .capture_records
                            .entry((self.first_pass, self.context, v_nr))
                            .or_default();
                        if !held.contains(&(w, pos)) {
                            held.push((w, pos));
                        }
                    }
                    // P259 / Plan-57 Phase B (Mechanism B): the closure record now
                    // holds a DbRef into the captured heap cell (`Reference(__cell_*,
                    // _)`) via the auto-Reference attribute, and the record OWNS that
                    // cell — `Stores::free_named`'s cascade (allocation.rs:301) frees
                    // it when the closure value dies.  No `OpIncRc` is emitted: the
                    // defining-frame `OpFreeRef` on the cell is suppressed in
                    // `get_free_vars` (scopes.rs) instead, so a captured cell survives
                    // a factory return without an rc bump.  This was the last
                    // load-bearing `OpIncRc`; dropping it unblocks removing the
                    // ref-count entirely (Phase C).
                }
            }
            if !displaced.is_empty() {
                alloc_steps.splice(0..0, displaced);
            }
            self.closure_captures
                .insert((self.first_pass, self.context, w), captured_var_nrs.clone());
            self.last_closure_captured_vars = captured_var_nrs;
            // Block result: push d_nr (4B via OpConstInt) + closure DbRef (12B via OpVarRef).
            // Together these 16 bytes constitute the fn-ref slot value.
            // `Parser::fn_value_def` — a lambda answering an out-of-line child's slot is called
            // through its twin, which forwards the closure and takes the step to the record.
            let value_d = self.fn_value_def(d_nr);
            alloc_steps.push(Value::FnRef(value_d as i32, w, Box::new(fn_type.clone())));
            *code = crate::data::v_block(alloc_steps, fn_type, "fn_ref_with_closure");
            // A5.6-1/2: closure is embedded in fn-ref — no explicit call-site injection.
            self.last_closure_alloc = None;
            // propagate closure dep and work-buffer info to the
            // enclosing function's declared return type.  Two things are needed:
            // 1. The closure work var `w` in the Function dep list, so
            //    get_free_vars does not emit OpFreeRef for the closure record.
            // 2. The lambda's actual return type (with work-buffer deps), so
            //    try_fn_ref_call at the call site creates the right number of
            //    work buffers.  Without this, cross-scope fn-ref calls to
            //    text-returning lambdas crash because the work buffer is missing.
            // (A parameter's default is read before its function is recorded, and has no such type.)
            if self.context != u32::MAX
                && let Type::Function(params, declared, _, consts) =
                    self.data.def(self.context).returned().clone()
            {
                let ret_tp = self.declared_answer(&params, *declared, d_nr, &ret_tp);
                // H2 step 5: `w` is a FRAME var stored in the DEF-space home
                // (`Definition.returned`) — write it as a tagged
                // callee-frame note so readers decode the space instead of
                // guessing by attr-range position (`Deps::entries`).
                self.data.definitions[self.context as usize].returned =
                    Type::Function(params, Box::new(ret_tp), Deps::callee_frame1(w), consts);
            }
            // record the work var so parse_assign can populate closure_vars
            // (used by write-back and native codegen's closure_var_of lookup).
            self.last_closure_work_var = w;
        } else if self.data.def_type(d_nr) == DefType::Generic {
            // A TEMPLATE lambda answers a distinct node rather than its bare number, so an
            // instance finds it by shape ([`Parser::rewrite_generic_type_defaults`]) and never
            // mistakes an integer for it.  A template emits no code, so nothing runs this.
            let params: Vec<Type> = self
                .data
                .def(d_nr)
                .attributes()
                .iter()
                .filter(|a| !a.hidden && a.label() != "__closure")
                .map(|a| a.typedef.clone())
                .collect();
            let ret = self.data.def(d_nr).returned().clone();
            let tp = Type::Function(
                params,
                Box::new(ret),
                Deps::none(),
                crate::data::ConstParams::NONE,
            );
            *code = Value::FnRef(d_nr as i32, u16::MAX, Box::new(tp));
        } else if closure_rec_d != u32::MAX {
            // Pass 1 builds no record, but the build's PLACE is a fact the body end reads
            // (`Parser::share_unchanged_value_captures`): a capturing lambda answers the node
            // pass 2 builds it with, `FnRef`, never its bare number, which an integer the
            // program wrote would match.
            let value_d = self.fn_value_def(d_nr);
            let tp = self.lambda_fn_type(value_d);
            *code = Value::FnRef(value_d as i32, u16::MAX, Box::new(tp));
        } else {
            let d_nr = self.fn_value_def(d_nr);
            *code = self.named_fn_value(d_nr);
        }
    }

    /// `@FR-F-Ret` — what calling the answer of a function declared `-> fn(params) -> declared`
    /// gives, now that its body builds the closure `d_nr` answering `built`: the DECLARED type,
    /// whichever closures the body holds beside the one it answers.  A closure of the declared
    /// type adds the hidden buffers a call of it hands along, which no signature can write.
    fn declared_answer(
        &mut self,
        params: &[Type],
        declared: Type,
        d_nr: u32,
        built: &Type,
    ) -> Type {
        let delivered = self.boxed_tuple_return(declared.clone());
        let Type::Function(taken, ..) = self.lambda_fn_type(d_nr) else {
            return declared;
        };
        let of_the_type = delivered.base().is_equal(built.base())
            && taken.len() == params.len()
            && taken.iter().zip(params).all(|(t, p)| t.is_equal(p));
        if of_the_type {
            delivered.with_deps_of(built)
        } else {
            declared
        }
    }

    /// The value a function named without a call is: `d_nr` by its bare number, or — in a body
    /// other files' units copy (`Data::body_travels`) — as the typed node a lambda's value is.
    /// A header numbers a definition anew for each program that places it, and a bare number
    /// cannot be told from an integer the author wrote.
    pub(crate) fn named_fn_value(&self, d_nr: u32) -> Value {
        self.fn_number_value(d_nr as i32, &self.lambda_fn_type(d_nr))
    }

    /// [`Self::named_fn_value`] of the function numbered `d`, of type `tp`.
    fn fn_number_value(&self, d: i32, tp: &Type) -> Value {
        if self.context != u32::MAX && self.data.body_travels(self.context) {
            Value::FnRef(d, u16::MAX, Box::new(tp.clone()))
        } else {
            Value::Int(d)
        }
    }

    /// The `fn(…) -> …` type of lambda `d_nr`: its written parameters and its return.
    fn lambda_fn_type(&self, d_nr: u32) -> Type {
        let params: Vec<Type> = self
            .data
            .def(d_nr)
            .attributes()
            .iter()
            .filter(|a| !a.hidden && a.label() != "__closure")
            .map(|a| a.typedef.clone())
            .collect();
        Type::Function(
            params,
            Box::new(self.data.def(d_nr).returned().clone()),
            Deps::none(),
            crate::data::ConstParams::NONE,
        )
    }

    /// A lambda written inside a TEMPLATE is a template itself (`interfaces.md (G-Mono)`): its
    /// parameters, its captures and its body mention the template's type variables, so it has
    /// no one body until the enclosing instance binds them.  It shares the template's bounds,
    /// so a bound method or operator on the variable resolves inside it as it does outside.
    fn mark_template_lambda(&mut self, outer: u32, d_nr: u32) {
        if outer == u32::MAX || self.data.def_type(outer) != DefType::Generic {
            return;
        }
        self.data.definitions[d_nr as usize].def_type = DefType::Generic;
        let bounds = self.data.def(outer).bounds.clone();
        self.data.definitions[d_nr as usize].bounds = bounds;
    }

    /// Read the capture at field `fnr` of the closure record `rec` through this lambda's
    /// `__closure` parameter.  Inside a TEMPLATE lambda the record's layout is the template's
    /// — a capture typed by a type variable has no width yet — so the read is stamped
    /// [`Parser::TV_CAPTURE`] with the capture's NAME and re-lowered against the instance's
    /// own record.
    pub(crate) fn closure_capture_read(&mut self, rec: u32, fnr: usize) -> Value {
        let read = self.get_field(rec, fnr, Value::Var(self.closure_param));
        if self.data.def_type(self.context) != DefType::Generic {
            return read;
        }
        let name = self.data.attr_name(rec, fnr);
        crate::data::v_block(
            vec![Value::Var(self.closure_param), Value::Text(name), read],
            self.data.attr_type(rec, fnr),
            Self::TV_CAPTURE,
        )
    }

    /// loft#1715, `@FR-L-CapHeap` — a nullable vector local that HAS a backing may still hold
    /// null when a closure captures it: the null arrived as a value (`c = f()` answering null,
    /// `c = [1]; c = null`).  The closure copies the handle, so a null handle shares nothing
    /// and its appends are lost.  At run time, while the local holds null, it is pointed at an
    /// ABSENT slot in the store its backing already names — never a store minted beside it.
    ///
    /// Reusing the backing is what keeps `@FR-O-Latest` true: the store a record adopts is the
    /// one the capture names at the build, read off the local's backing, and a mint in a
    /// second variable made that reading right only on the run where the mint fired (an
    /// escaping closure over a non-null local then adopted the empty mint while the frame
    /// freed what it held — the `1439` e4 cell).  With one backing, both runs hold it.
    ///
    /// One backing arrives here: a call's return BUFFER (`__ref_N`), the local's only
    /// dependency and a vector handle that is live after the call.  A local reset by `= null`
    /// never needs it — @C118's rewrite of `= null` gives the local a fresh backing with an
    /// ABSENT slot, so it does not hold null at run time; pointing a capture into that backing
    /// as well double-freed the first one.  Anything else is left as it was: this only ever
    /// replaces a null handle.
    ///
    /// Only the CAPTURE reuses the backing.  An append onto the local while it holds null keeps
    /// its own fresh mint (`absent_append_mint`): after `c = null` detaches a local a closure
    /// already captured, the backing IS that closure's store, and building in it would hand the
    /// closure the rebind (`an-append-to-an-absent-vector-local-builds-it.loft`, the control).
    fn null_backing_home(&mut self, v_nr: u16, slot: i32) -> Vec<Value> {
        let deps = self.vars.tp(v_nr).depend();
        let [home] = deps[..] else {
            return Vec::new();
        };
        // `@FR-N-Shape` — a shape question, through `base()`.
        let home_tp = self.vars.tp(home).clone();
        let v_null = self.cl("OpRefIsNull", &[Value::Var(v_nr)]);
        let mark =
            |p: &mut Self, at: Value| p.cl("OpSetInt4", &[at, Value::Int(0), Value::Int(slot)]);
        match home_tp.base().clone() {
            Type::Vector(elm, _) if self.vars.label(home).starts_with("__ref_") => {
                // Spelled as a PROJECTION of the buffer, not a bare read of it: the slot is the
                // same, and a projection is what `@FR-O-Latest`'s walk records as the store the
                // local names (a bare local read is the `(B-Copy)` shape and records none).
                let vec_def = self.data.vector_def(&mut self.lexer, &elm);
                let point = v_set(v_nr, self.get_field(vec_def, 0, Value::Var(home)));
                let absent_slot = mark(self, Value::Var(home));
                vec![crate::data::v_if(
                    v_null,
                    Value::Insert(vec![point, absent_slot]),
                    Value::Null,
                )]
            }
            _ => Vec::new(),
        }
    }

    /// The slot a NULL collection local needs before anything can SHARE it — a closure
    /// capture, a `&` argument, a `c = &a` binding — empty for every other local.
    ///
    /// A captured collection is shared as a DbRef, and `vector::is_absent_collection`'s header
    /// states what that DbRef is: *"a collection field or local is addressed by a DbRef aimed
    /// AT its 4-byte slot, not at the collection"*, with absence read out of the SLOT because
    /// the value-level null "can never appear there".  A `τ?` local still holding the
    /// value-level null has no slot to aim at, so the closure record was handed `DbRef::NULL`
    /// and the append inside the lambda had no destination: silently lost for a vector, a NULL
    /// DbRef fault for a keyed kind (loft#1218).
    ///
    /// So the local is given its slot here, marked ABSENT.  That changes the REPRESENTATION
    /// and not the value — `v == null` still answers true, because absence is what the slot
    /// now says — and an append on EITHER side then materialises in place, which is what an
    /// absent FIELD has always done (`@FR-Col-Insert-Absent`).  Materialising the COLLECTION
    /// instead is the cheaper-looking alternative and is wrong: it would make `v == null` answer
    /// false because a lambda mentioned `v`.
    ///
    /// Not gated on the lambda MUTATING the capture.  `(L-CapHeap)` shares a captured heap
    /// value whatever the body does with it, and the mutation walker cannot see a collection
    /// append in any case: `v += [x]` lowers to `OpNewRecord` / `OpFinishRecord` on the
    /// capture and neither is in its mutating-op set, so it reported the element TEMP as the
    /// mutated name and the capture as untouched.  A read-only capture pays one store for a
    /// representation it shares with every other collection capture.
    ///
    /// @C118 — a LINK is the same sharing: `(Col-Insert-Absent)` says a parameter
    /// instantiates like a local, and a `&τ?` parameter or `c = &a` handed a slot-less null
    /// lost the append for a vector and faulted for a keyed kind, exactly as the capture did.
    pub(crate) fn null_local_slot(&mut self, v_nr: u16) -> Vec<Value> {
        if self.first_pass || v_nr == u16::MAX || self.vars.is_argument(v_nr) {
            return Vec::new();
        }
        // Asked on the borrowed type first: this runs at every `&` argument and link, and
        // almost none of them is a null collection local.
        let (base, nullable) = self.vars.tp(v_nr).peel_optional();
        if !nullable || !Self::is_collection_type(base) {
            return Vec::new();
        }
        // A local with a backing may still hold null at run time (loft#1715); the vector
        // branch below points it into that backing, and a keyed one keeps its store as it is.
        let tp = self.vars.tp(v_nr).clone();
        let (base, _) = tp.peel_optional();
        #[allow(clippy::cast_possible_wrap)]
        let absent = crate::keys::DbRef::ABSENT_REC as i32;
        if let Type::Vector(elm, _) = base {
            let elm = (**elm).clone();
            // No dependency: nothing backs the local yet, so it gets a slot of its own.
            if tp.depend().is_empty() {
                return self.vector_db_init(&elm, v_nr, absent, true);
            }
            return self.null_backing_home(v_nr, absent);
        }
        // A dep means the local already owns a backing — a `= []` capture, or one an earlier
        // statement built.  Its slot is already there to share.
        if !tp.depend().is_empty() {
            return Vec::new();
        }
        // A KEYED local has no wrapper record: its store IS the collection, so the slot it must
        // gain is the one `OpDatabase` hands it.  Built with the guarded emission a keyed WRITE
        // already uses, and then marked ABSENT — the store exists to be shared, the collection
        // does not exist yet, and `h == null` is still true.
        //
        // The mark is what makes this the same change of REPRESENTATION the vector branch
        // above makes.  Without it the mint alone is a change of VALUE: `h == null` answers
        // false straight after the capture, which is the reading this whole function exists to
        // avoid.
        //
        // Guarded on the HANDLE, and NOT through `keyed_local_materialise`, whose guard is
        // `OpVectorIsNull` — the right test for a WRITE, which wants the empty collection built
        // whenever there is no collection.  Here the mint leaves the collection ABSENT on
        // purpose, so that test still answers true afterwards: a closure built inside a loop
        // would re-mint and re-MARK on every pass, and the second pass's mark would wipe what
        // the first one's appends had put in.  `OpRefIsNull` asks the question this site means
        // — does the local have a store at all — and is false from the first pass on.
        let Some(kt) = self.keyed_known_type(&tp) else {
            return Vec::new();
        };
        let mint = self.cl("OpDatabase", &[Value::Var(v_nr), Value::Int(i32::from(kt))]);
        let mark = self.cl(
            "OpSetInt4",
            &[Value::Var(v_nr), Value::Int(0), Value::Int(absent)],
        );
        let test = self.cl("OpRefIsNull", &[Value::Var(v_nr)]);
        vec![crate::data::v_if(
            test,
            Value::Insert(vec![mint, mark]),
            Value::Null,
        )]
    }

    /// Synthesize an anonymous struct definition for the captured variables
    /// of a lambda. Emits a diagnostic with the record layout for test verification.
    ///
    /// Plan-22 phase 02c (2026-05-12): for each mutated Reference
    /// capture (per phase 01's `mutated_captures` walker, populated
    /// in pass 1 by phase 02a), the attribute type is
    /// `Reference(d, [u16::MAX])` instead of `Reference(d, [])`.
    /// The non-empty dep activates phase 02b's auto-Reference
    /// storage encoding (12-byte DbRef + OpSetDbRef + OpGetDbRef
    /// instead of inline-bytes + OpCopyRecord + OpGetField).
    /// Mutations made inside the closure body propagate to the
    /// outer scope through the shared store record.
    ///
    /// The dep value `u16::MAX` is a SENTINEL meaning
    /// "auto-Reference share-marker" — it's not a real outer-var
    /// nr (we're inside the lambda's scope at synthesis time, so
    /// the outer var nr isn't directly accessible).  Phase 03
    /// (Case C) refines the dep value to the actual outer-var nr
    /// for proper liveness tracking.  For phase 02c's case-B
    /// scope (closure stays within capture's scope), the sentinel
    /// is sufficient — the closure record itself is freed at the
    /// outer scope's exit, after which the captured value is no
    /// longer reachable.
    /// Plan-22 phase 02d-ii — ensure a `__cell_<T>` struct exists
    /// for every scalar-typed mutated capture in
    /// `self.captured_names`.
    ///
    /// Idempotent: a cell struct created for one lambda is reused
    /// by every subsequent lambda that captures the same scalar
    /// type.  Gated on `self.first_pass` because struct definitions
    /// must be created in pass 1; pass 2 looks them up via
    /// `data.def_nr(name)` (no creation).
    ///
    /// Cells whose `cell_struct_name` returns `None` (Reference / Function / Vector /
    /// etc.) are skipped — phase 02d-iii's outer-binding rewrite detects the missing
    /// cell at the use site and falls back to stack-slot codegen.  No SCALAR is
    /// declined, so that fallback never carries one (`@FR-L-CapWrite`).
    fn synthesize_cell_structs(&mut self, lambda_d_nr: u32) {
        if !self.first_pass {
            return;
        }
        let captures = self.captured_names.clone();
        let mutated: Vec<String> = self.data.def(lambda_d_nr).mutated_captures().to_vec();
        for (name, tp) in &captures {
            if !mutated.iter().any(|m| m == name) {
                continue;
            }
            if nullable_record(tp, &self.data)
                && !self
                    .rebound_captures
                    .get(&lambda_d_nr)
                    .is_some_and(|r| r.contains(name))
            {
                continue;
            }
            let Some(cell_name) = cell_struct_name(tp, &self.data) else {
                continue;
            };
            self.ensure_cell_struct(&cell_name, tp);
        }
    }

    /// The record type `cell_name` with one `value` field for a `tp`, made in the first pass
    /// where it is not there yet.
    pub(crate) fn ensure_cell_struct(&mut self, cell_name: &str, tp: &Type) {
        if self.first_pass && self.data.made_nr(cell_name) == u32::MAX {
            let cell_d_nr = self
                .data
                .add_made_def(cell_name, self.lexer.pos(), DefType::Struct);
            let value_tp = cell_value_type(tp);
            // A tuple field inlines the synthetic `__tuple<…>` struct, which has to exist
            // before the cell is laid out.
            self.data.ensure_tuple_defs(&mut self.lexer, &value_tp);
            // The FLAG has to say what the TYPE says.  `add_attribute` marks every
            // attribute nullable, and a dense cell's `value` is not: that is the whole
            // reason a nullable capture takes a `__cell_opt_` of its own rather than
            // widening this one (`@FR-N-Store` — a `τ` field may not hold the sentinel).
            // Left disagreeing, the field's width is read two ways — the declared width
            // from the type, a sentinel-reserving one from the flag — which agree at 8
            // bytes and part company at every narrow width: a `u8` cell registered as
            // `byte<0,true>` in the compiler and `short<0,true>` in generated `init()`,
            // one byte against two, with the ids past it renamed (loft#739).
            let nullable = matches!(value_tp, Type::Optional(_));
            let a_nr = self
                .data
                .add_attribute(&mut self.lexer, cell_d_nr, "value", value_tp);
            self.data.set_attr_nullable(cell_d_nr, a_nr, nullable);
        }
    }

    /// Plan-22 phase 02d-iii.a — at the start of pass 2 for the
    /// parent function, replace each scalar local in
    /// `Definition.scalars_to_box` with its boxed
    /// `Reference(__cell_<T>, [])` type.  Runs AFTER the
    /// pass-1 vars are restored via `Function::append`, so the
    /// helper sees every local that pass 1 added (including the
    /// names queued by phase 02d-i's accumulator).
    ///
    /// Foundation step: NO read or write rewriting yet.
    /// Subsequent sub-phases (02d-iii.b read auto-deref, 02d-iii.c
    /// first-set allocation, 02d-iii.d closure-body write rewrite,
    /// 02d-iii.e type-check gate) build on this type-flip.
    ///
    /// Today's behavior with this commit alone: the variables
    /// table reports the boxed type, but every emit site still
    /// treats `n` as a stack-slot scalar.  Any function with
    /// mutating scalar captures will hit a type-mismatch
    /// diagnostic at the first `n = …` site (RHS scalar vs LHS
    /// `Reference(__cell_<T>, _)`).
    ///
    /// `change_var_type` (in `src/parser/expressions.rs`) is
    /// taught to PRESERVE the flipped Reference type when the
    /// new type is the cell's value type; without that guard,
    /// `change_var(to, &s_type)` in `parse_assign_op` would
    /// revert `n` back to Integer on every `n = …` line.
    ///
    /// Idempotent + scoped:
    /// - No-op when `scalars_to_box` is empty (the common case
    ///   for every function in the standard library and existing
    ///   tests).
    /// - Skips arguments — boxing a function parameter would
    ///   change its call-site signature.  Argument boxing is a
    ///   follow-up sub-step (matrix row M / Case-B-on-arg uses
    ///   the explicit `Mutable<T>` path in phase 05).
    /// - Skips names whose `cell_struct_name` returns `None` — no
    ///   scalar type is among them.
    /// - Skips names already flipped on a re-entry (defensive).
    #[allow(
        dead_code,
        reason = "Helper exists for 02d-iii.e activation; only invoked from tests for now."
    )]
    pub(crate) fn flip_scalars_to_box_types(&mut self) {
        if self.context == u32::MAX || (self.context as usize) >= self.data.definitions.len() {
            return;
        }
        // Plan-22 phase 02d-vii's blanket "skip text when the parent returns text" is
        // RETIRED (#687).  It stood in for one real case — a text local that is the
        // function's RETURN SOURCE, which the text-return machinery has already given a
        // hidden `&text` out-parameter — and the `RefVar` test below names that case
        // directly.  As a proxy it was both too wide (it also skipped a text local the
        // function does not return, which boxes fine) and useless for a PARAMETER, which
        // has no indirection of its own to reuse.
        let names = self.data.def(self.context).scalars_to_box().to_vec();
        for name in &names {
            let mut v_nr = self.vars.var_by_own_name(name);
            if v_nr == u16::MAX {
                continue;
            }
            // #685 — an ARGUMENT cannot be flipped in place: its slot receives the
            // caller's scalar, and giving it a 12-byte cell DbRef type would change
            // the call ABI.  Promote it to a shadow LOCAL seeded from the argument
            // instead (the same move the text-argument promotion in
            // `parse_assign_op` makes), and flip that.  This runs before the body is
            // parsed, so the name remap sends every later read, write and capture to
            // the shadow — leaving the argument case indistinguishable from the local
            // case that already works for every boxable type.
            //
            // Without it the two halves of "is this capture boxed?" disagreed:
            // `box_captured_names_for_outer_scalars` gave the closure record a
            // 12-byte DbRef field while the argument stayed an 8-byte stack scalar,
            // so `emit_lambda_code`'s `OpSetDbRef` read 12 bytes out of an 8-byte
            // slot and corrupted the fn-ref being built beside it.
            //
            // A `RefVar` argument is excluded: it already HAS its own indirection.  It is
            // either a user `&T` out-parameter (whose writes must reach the caller, so a
            // private cell would swallow them) or a text local the return machinery
            // promoted to a hidden `&text` out-parameter — and for that one the record
            // stores the value inline and the existing write-back propagates it, which is
            // the pairing `finalize_capture_storage` keeps in step (#687).
            // A DECLARED `&` SCALAR parameter written from inside a closure is the one
            // capture shape that cannot be made to mean what it says, and it is refused HERE
            // rather than allowed to compute quietly (the decision and why no code change
            // closes it are @C115).
            //
            // Everything else about a `&` capture works, because `closure_attr_type` captures
            // the POINTEE: a `&S` / `&vector<τ>` shares its DbRef, so a field write, an
            // element write, an append and even a whole-record rebind all reach the caller
            // (`(L-CapHeap)`), and a `&integer` / `&text` READ copies at closure creation
            // (`(L-CapScalar)`).  A scalar WRITE is different in kind: the value lives in the
            // CALLER's slot, the capture holds a copy of it, and there is no shared record for
            // the write to land in.  The cell promotion below is what makes this work for a
            // plain local — and a cell cannot serve a `&`, because reads in the enclosing body
            // would then see the cell while the caller still sees its own slot.
            //
            // Measured before the refusal existed: `fn bump(p: &integer) { g = fn() { p += 1;
            // }; g(); p = p + 10; }` on `n = 5` answered 15 instead of 16 — the closure's
            // increment silently dropped, through a parameter whose whole purpose is the
            // write-back.
            //
            // A HIDDEN `&` argument is not a user parameter: `text_return` / `ref_return`
            // promote a returned text local to a hidden out-parameter, and that one is served
            // by the existing per-call write-back (#687).  The type cannot tell the two apart
            // — `fn f(a: &const integer)` is a declared `RefVar` too — so the definition's
            // `hidden` flag is asked, which is where the fact lives.
            let is_user_ref_param = matches!(self.vars.tp(v_nr), Type::RefVar(_))
                && self.vars.is_argument(v_nr)
                && self
                    .data
                    .def(self.context)
                    .attributes()
                    .get(v_nr as usize)
                    .is_some_and(|a| !a.hidden);
            if is_user_ref_param
                && let Type::RefVar(inner) = self.vars.tp(v_nr).clone()
                && cell_struct_name(&inner, &self.data).is_some()
            {
                self.lexer.to(self.vars.var_source(v_nr));
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Cannot write to the `&` parameter '{name}' from a closure — a \
closure captures a scalar BY VALUE, so the write would not reach the caller. Capture a \
local copy and write it back after the closure runs: `local = {name}; …; {name} = local;`"
                );
                continue;
            }
            if self.vars.is_argument(v_nr) && !matches!(self.vars.tp(v_nr), Type::RefVar(_)) {
                // A value-const parameter is read-only, and the closure-side write never
                // reaches `validate_write`'s guard — inside the lambda `name` is a
                // capture, not a binding that carries the const flag.  This is the first
                // point that knows a closure mutates it, so the guard belongs here;
                // without it the promotion below would quietly hand the closure a
                // writable cell (the crash it replaced at least failed loudly).
                if self.vars.is_value_const(v_nr) {
                    // `const_report_var` — see loft#1250.  `name` is the captured
                    // spelling, which is the source one here; the KIND still has to come
                    // from the original, because a promoted `__tp_` local is not marked an
                    // argument and would demote "const parameter" to "const variable".
                    let report = self.vars.const_report_var(v_nr);
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Cannot modify {} '{}' from a closure; remove 'const' or \
                         capture a local copy",
                        self.const_noun(report),
                        self.vars.name(report)
                    );
                    continue;
                }
                match self.promote_boxed_scalar_arg(name, v_nr) {
                    Some(shadow) => v_nr = shadow,
                    None => continue,
                }
            }
            let original_tp = self.vars.tp(v_nr).clone();
            // Skip if already flipped.
            if boxed_cell_def(&original_tp, &self.data).is_some() {
                continue;
            }
            // Plan-22 phase 02d-iii.e / 02d-v / 02d-vi — all
            // boxable scalar types now flip cleanly:
            //
            // - Direct shapes (Integer / Float / Single /
            //   Character / Text / plain Enum): auto-deref
            //   produces `Call(OpGet<T>, [Var, 0])`,
            //   `maybe_prepend_cell_alloc`'s
            //   `extract_boxed_var_from_lhs` recognises this
            //   shape, `call_to_set_op` maps `OpGet<T>` →
            //   `OpSet<T>` for the write side.
            //
            // - Boolean: auto-deref wraps in
            //   `Call(OpEqInt, [Call(OpGetByte, [Var, 0, 0]),
            //   Int(1)])`; phase 02d-v's `extract_boxed_var_from_lhs`
            //   recognises this nested shape too; writes route
            //   through towards_set's existing boolean branch
            //   (collections.rs:493) which produces the right
            //   OpSetByte IR with bool→byte conversion.
            //
            // - Text: phase 02d-vi added a bypass guard in
            //   `parse_assign_op` that skips the text-special
            //   branch when the LHS is auto-deref'd boxed text.
            //   The general path then handles re-assignment
            //   (`log = "after"`) and append (`log += s` lowered
            //   to `log = log + s`) via `OpSetText` writes
            //   through the cell DbRef.
            let Some(cell_name) = cell_struct_name(&original_tp, &self.data) else {
                continue;
            };
            let cell_d_nr = self.data.made_nr(&cell_name);
            if cell_d_nr == u32::MAX {
                continue;
            }
            self.vars
                .set_type(v_nr, Type::Reference(cell_d_nr, Deps::none()));
        }
    }

    /// #685 — replace a boxable scalar ARGUMENT with a shadow local of the same
    /// type, seeded from the argument at function entry, and point `name` at it.
    /// Returns the shadow, or `None` for a type with no cell struct (the caller
    /// then leaves the argument alone, as before).
    ///
    /// This is what the hand-written workaround did — `acc = n;` as the first
    /// statement — so the shadow inherits whichever lowering the LOCAL case uses:
    /// a `__cell_<T>` for integer / float / boolean / character, or the text
    /// write-back path when the flip below skips text.  Nothing here needs to know
    /// which.
    ///
    /// The seed is emitted by the promoted-argument preamble in `parse_code`, which
    /// already exists for text-argument promotion.  The shadow is marked `defined`
    /// so the body's first write does not ALSO prepend an allocation
    /// (`maybe_prepend_cell_alloc`) — a second `OpDatabase` would replace the
    /// seeded cell and lose the argument's value.
    ///
    /// Const-ness travels with it: a `const` parameter's shadow stays const, so the
    /// guard that rejects mutating it still fires on the shadow instead of being
    /// silently dropped along with the argument.
    fn promote_boxed_scalar_arg(&mut self, name: &str, arg: u16) -> Option<u16> {
        let tp = self.vars.tp(arg).clone();
        cell_struct_name(&tp, &self.data)?;
        let shadow = self.vars.add_variable(
            crate::variables::VarName::made(&format!("__bx_{name}")),
            &tp,
            &mut self.lexer,
        );
        if shadow == u16::MAX || shadow == arg {
            return None;
        }
        self.vars.set_promoted_from(shadow, arg);
        self.vars.defined(shadow);
        if self.vars.is_value_const(arg) {
            self.vars.set_value_const(shadow);
        }
        if self.vars.is_const_binding(arg) {
            self.vars.set_const_binding(shadow);
        }
        // The argument is now read only by the seed, which the preamble inserts
        // after `test_used` would otherwise have flagged it unused.
        self.vars.mark_used(arg);
        self.vars
            .remap_name(crate::variables::VarName::written(name), shadow);
        Some(shadow)
    }

    /// #314 (closed by decision @C74): a mutated scalar captured by MORE THAN ONE closure
    /// is rejected at compile time.
    ///
    /// The shape only worked through shared heap cells with no defined
    /// owner ("first death wins" — `free_named` frees the cell at the
    /// first record's death and silently no-ops for the rest), and the
    /// closure-record attribute types freeze at each lambda's pass-1
    /// epilogue while `scalars_to_box` keeps accumulating until the
    /// parent's body end — so a reader lambda parsed before the writer
    /// baked in the unboxed layout and crashed at runtime.  No
    /// consumer needs the shape; shared mutable state belongs in a
    /// struct, which also makes the sharing visible in the source.
    ///
    /// Runs at the parent's pass-1 body end — the first moment the
    /// accumulation is final — for the same parents whose locals
    /// `flip_scalars_to_box_types` flips in pass 2 (named fns; the
    /// caller in `definitions.rs` is the flip's sibling).  The
    /// single-closure accumulator (one record, one owner) stays
    /// supported.
    /// #687 — settle how each mutated scalar capture is STORED, now that the parent's
    /// pass-1 body is complete.
    ///
    /// A mutated capture is normally boxed into a shared `__cell_<T>` so writes from the
    /// closure and reads from the enclosing body see one location.  The exception is a
    /// binding that already has an indirection of its own: a text local the function
    /// RETURNS, which the text-return machinery promotes to a hidden `&text`
    /// out-parameter so the caller supplies the buffer.  That binding cannot also be a
    /// cell, and it does not need to be — the record stores the value inline and the
    /// existing per-call write-back propagates the closure's changes.
    ///
    /// Both halves must agree, and this is the first moment either could be right:
    /// `box_captured_names_for_outer_scalars` types the record's attribute at the
    /// LAMBDA's epilogue, where a to-be-returned text local still looks like a plain
    /// `Text`, while `flip_scalars_to_box_types` (pass 2) sees the finished `RefVar` and
    /// skips it.  That disagreement is what plan-22 02d-vii papered over with "skip text
    /// when the parent returns text" — too wide (it also skipped a text local the
    /// function does not return) and no help at all for a PARAMETER, which has no
    /// indirection to reuse.  Asking the binding instead covers all three.
    ///
    /// Runs before `fill_all`, so the corrected attribute is what gets laid out.
    pub(crate) fn finalize_capture_storage(&mut self, parent_d: u32) {
        if !self.first_pass
            || parent_d == u32::MAX
            || (parent_d as usize) >= self.data.definitions.len()
        {
            return;
        }
        let Some(lambdas) = self.fn_lambdas.get(&parent_d).cloned() else {
            return;
        };
        for name in self.data.def(parent_d).scalars_to_box().to_vec() {
            let v_nr = self.vars.var_by_own_name(&name);
            // `RefVar` is the fact: this binding already carries its own indirection.
            if v_nr == u16::MAX || !matches!(self.vars.tp(v_nr), Type::RefVar(_)) {
                continue;
            }
            if self.withdraw_written_text_buffer(parent_d, v_nr, &name) {
                continue;
            }
            let inline_tp = match self.vars.tp(v_nr) {
                Type::RefVar(inner) => (**inner).clone(),
                other => other.clone(),
            };
            for lam in &lambdas {
                let rec = self.data.def(*lam).closure_record();
                if rec == u32::MAX {
                    continue;
                }
                let a_nr = self.variable_attr(*lam, rec, &name);
                if a_nr == usize::MAX {
                    continue;
                }
                // Only undo the provisional boxing; anything else is already right.
                let is_cell = boxed_cell_def(&self.data.attr_type(rec, a_nr), &self.data).is_some();
                if is_cell {
                    self.data.retype_capture_attr(rec, a_nr, inline_tp.clone());
                }
            }
        }
        self.share_record_cells(parent_d, &lambdas);
        // `@FR-L-CapOwn` — if a captured fn-ref local was rebound to another closure later in
        // `parent_d` (after an inner lambda's record had provisionally typed `<name>__clos` to the
        // first lambda's record on pass 1), widen `<name>__clos` to `FN_RECORD` so `_OpDropAll`
        // dispatches dynamically through the stored `d_nr`.
        for lam in &lambdas {
            let rec = self.data.def(*lam).closure_record();
            if rec == u32::MAX {
                continue;
            }
            let attr_len = self.data.def(rec).attributes().len();
            for c_nr in 0..attr_len {
                let cname = self.data.attr_name(rec, c_nr);
                let Some(base) = cname.strip_suffix("__clos") else {
                    continue;
                };
                if self.data.attr(rec, base) == usize::MAX {
                    continue;
                }
                // The local the slot holds: a frame's own slot of a union record (loft#2886)
                // is named for the frame, and `capture_alias` names its capture.
                let local = self
                    .capture_alias
                    .iter()
                    .find(|((l, _), alias)| *l == *lam && alias.as_str() == base)
                    .map_or_else(
                        || self.spelled_slot(*lam, base),
                        |((_, orig), _)| orig.clone(),
                    );
                let v_nr = self.captured_variable(*lam, &local);
                if v_nr != u16::MAX && self.vars.fn_lambda_of(v_nr).is_none() {
                    let fn_rec = self.fn_record_def();
                    self.data.retype_capture_attr(
                        rec,
                        c_nr,
                        Type::Reference(fn_rec, Deps::share_sentinel()),
                    );
                }
            }
        }
    }

    /// loft#2350, `@FR-L-CapWrite` — a text local that pass 1 made the HIDDEN `&text` return
    /// buffer, at a `return s` it met before any closure of the function was parsed, and that a
    /// closure then WRITES.  As the buffer it is a `RefVar` the scalar-capture flip never boxes,
    /// so the closure would write its own copy and the frame return the original.  The buffer
    /// keeps its place in the signature (callers lower against it on pass 2) under a compiler
    /// name, the author's name becomes an ordinary local again (pass 2 binds only names pass 1
    /// created), and the closures' boxed capture stays boxed: pass 2's flip boxes the local, and
    /// each `return` delivers into the buffer pass 1 published (`text_return` promotes nothing on
    /// pass 2 that pass 1 did not).  `false` for any other `RefVar` binding —
    /// a user's `&` parameter, refused where it is written.
    fn withdraw_written_text_buffer(&mut self, parent_d: u32, v_nr: u16, name: &str) -> bool {
        let Some(a) = self.data.def(parent_d).attr_names.get(name).copied() else {
            return false;
        };
        let attr = &self.data.def(parent_d).attributes()[a];
        if !attr.hidden
            || !matches!(attr.typedef.base(), Type::RefVar(t) if matches!(t.base(), Type::Text(_)))
        {
            return false;
        }
        let new_name = format!("__tret_w_{name}");
        let def = &mut self.data.definitions[parent_d as usize];
        def.attributes[a].name.clone_from(&new_name);
        def.attributes[a].name_made = true;
        def.attr_names.remove(name);
        def.attr_names.insert(new_name.clone(), a);
        self.vars
            .rename_binding(v_nr, crate::variables::VarName::made(&new_name));
        let local = self.vars.add_variable(
            crate::variables::VarName::written(name),
            &Type::Text(Deps::none()),
            &mut self.lexer,
        );
        self.vars.mark_used(local);
        true
    }

    /// Does another closure of `lambda`'s own file, read before this, go into the fn field that
    /// `lambda` goes into?  Their record is a union, which a file built on its own makes only
    /// between the passes (`settle_field_fills`).
    fn fills_a_shared_field(&self, lambda: u32) -> bool {
        if !self.data.per_file {
            return false;
        }
        let fills = &self.deferred_lambda_fields;
        let source = self.data.def(lambda).source;
        fills
            .iter()
            .filter(|(.., l)| *l == lambda)
            .any(|(d, f, _)| {
                fills.iter().any(|(other, field, l)| {
                    other == d && field == f && *l != lambda && self.data.def(*l).source == source
                })
            })
    }

    /// `@FR-L-CapOwn`, `@FR-O-Witness` — give each record-typed capture
    /// of a LOCAL an OWNER slot beside it, `<name>__own`, hidden.
    ///
    /// The capture slot holds what the closure READS, and `@FR-L-CapHeap` makes that the store
    /// the local names at the build — shared, never copied.  Whether the record also OWNS that
    /// store is a fact about the run, not the binding: a local bound from a value branch
    /// (`r = if p { mk(5) } else { base.inner }`) or rebound before the build
    /// (`x = mk(1); x = base.inner`) holds a store of its own on one run and a view of the
    /// caller's on another.  The frame already answers that per run with the local's owner
    /// witness, and the scope pass hands the witness to this slot at the build, so the record's
    /// cascade releases exactly the store the frame owned there, or nothing.
    ///
    /// Added for every such capture, at the parent's pass-1 body end, because only the scope
    /// pass knows which locals carry a witness and the record is laid out before it runs.  A
    /// slot whose local has no witness is never written, and the scope pass marks it borrowed,
    /// so it leaves the record's cascade.  A fn field's UNION record (loft#1874) is left alone:
    /// its captures keep the record's static adoption.
    pub(crate) fn add_capture_owner_slots(&mut self, parent_d: u32) {
        if !self.first_pass
            || parent_d == u32::MAX
            || (parent_d as usize) >= self.data.definitions.len()
        {
            return;
        }
        let Some(lambdas) = self.fn_lambdas.get(&parent_d).cloned() else {
            return;
        };
        for lam in lambdas {
            let rec = self.data.def(lam).closure_record();
            if rec == u32::MAX
                || self.data.def(rec).is_union_record()
                || self.fills_a_shared_field(lam)
            {
                continue;
            }
            let mut slots: Vec<(String, u32)> = Vec::new();
            for a in 0..self.data.attributes(rec) {
                if self.data.def(rec).attributes[a].hidden {
                    continue;
                }
                let name = self.data.attr_name(rec, a);
                // A captured FN-REF parameter gets one too (@C180): the capture keeps
                // the function in `<p>` and its closure record in `<p>__clos`; the owner slot
                // holds that record where the caller hands it over, released by the cascade's
                // dispatch on `<p>`'s d_nr (`push_closure_releases`).
                if matches!(self.data.attr_type(rec, a).base(), Type::Function(..))
                    && !name.starts_with("__")
                    && self.data.attr(rec, &format!("{name}__clos")) != usize::MAX
                    && let v = self.vars.var_by_own_name(&name)
                    && v != u16::MAX
                    && self.vars.is_argument(v)
                {
                    let fn_record = self.fn_record_def();
                    slots.push((name, fn_record));
                    continue;
                }
                let Type::Reference(d, _) = self.data.attr_type(rec, a).base().clone() else {
                    continue;
                };
                if name.starts_with("__") {
                    continue;
                }
                let v = self.vars.var_by_own_name(&name);
                if v == u16::MAX {
                    continue;
                }
                // A captured VECTOR parameter gets one too (@C180): the capture slot
                // holds the vector's DbRef (`closure_attr_type`), and the owner slot the store
                // the caller hands over — typed as the capture is, since the cascade releases
                // it by `OpFreeRef` alone (`push_closure_releases`).  A vector LOCAL is not
                // given one: its release is the frame's own (`(L-CapOwn)`'s first half).
                let vector_param = self.vars.is_argument(v)
                    && matches!(self.vars.tp(v).peel_link().base(), Type::Vector(..));
                if !vector_param
                    && (self.data.def(d).def_type != DefType::Struct
                        || self.data.def(d).name.starts_with("__"))
                {
                    continue;
                }
                // A captured PARAMETER gets one too (@C180): its caller hands the store over
                // where the closure outlives the argument's owner (`capture_takeover`).
                if !vector_param && !matches!(self.vars.tp(v).base(), Type::Reference(_, _)) {
                    continue;
                }
                slots.push((name, d));
            }
            for (name, d) in slots {
                let own = format!("{name}__own");
                if self.data.attr(rec, &own) != usize::MAX {
                    continue;
                }
                let o = self.data.add_attribute(
                    &mut self.lexer,
                    rec,
                    &own,
                    Type::Reference(d, Deps::share_sentinel()),
                );
                self.data.definitions[rec as usize].attributes[o].hidden = true;
            }
        }
    }

    /// Box the capture attribute of every lambda NESTED inside this function's lambdas, for
    /// each name this function boxes.
    ///
    /// Pass 1 freezes a closure record's storage at the lambda's own end, and a nested lambda
    /// ends BEFORE the enclosing one — so when the enclosing lambda is what mutates the name,
    /// the inner record was laid out before anyone knew the binding would be boxed.  The inner
    /// half then read an inline scalar out of a field the outer half filled with a cell DbRef:
    /// `OpSetInt(clos, 0, OpGetDbRef(…))` on one side and `OpGetInt(closure, 0)` on the other,
    /// which wrote a handle through an integer setter and landed on the const store
    /// (loft#1236).
    ///
    /// The repair runs at the OWNER's body end, which is the first moment `scalars_to_box` is
    /// complete, and walks `fn_lambdas` transitively because a nested lambda is registered
    /// against its enclosing LAMBDA rather than against this function.  It is the mirror of
    /// [`Self::finalize_capture_storage`], which un-boxes at the same moment for the binding
    /// that turned out to carry its own indirection.
    pub(crate) fn box_nested_capture_attrs(&mut self, parent_d: u32) {
        if !self.first_pass
            || parent_d == u32::MAX
            || (parent_d as usize) >= self.data.definitions.len()
        {
            return;
        }
        let scalars = self.data.def(parent_d).scalars_to_box().to_vec();
        if scalars.is_empty() {
            return;
        }
        // Only lambdas NESTED inside this function's lambdas.  A direct child is
        // `finalize_capture_storage`'s to decide, and it has just run: re-boxing what it
        // deliberately un-boxed is two indirections for one binding, which is the crash #687
        // exists to prevent.
        let direct: Vec<u32> = self.fn_lambdas.get(&parent_d).cloned().unwrap_or_default();
        let mut todo: Vec<u32> = direct
            .iter()
            .filter_map(|d| self.fn_lambdas.get(d).cloned())
            .flatten()
            .collect();
        let mut seen: Vec<u32> = Vec::new();
        while let Some(lam) = todo.pop() {
            if seen.contains(&lam) || direct.contains(&lam) {
                continue;
            }
            seen.push(lam);
            if let Some(inner) = self.fn_lambdas.get(&lam) {
                todo.extend(inner.iter().copied());
            }
        }
        for name in &scalars {
            // The same exemption `finalize_capture_storage` applies: a binding that already
            // carries its own indirection (a hidden `&text` out-parameter) must stay inline.
            let v_nr = self.vars.var_by_own_name(name);
            if v_nr != u16::MAX && matches!(self.vars.tp(v_nr), Type::RefVar(_)) {
                continue;
            }
            for lam in &seen {
                let rec = self.data.def(*lam).closure_record();
                if rec == u32::MAX {
                    continue;
                }
                let a_nr = self.variable_attr(*lam, rec, name);
                if a_nr == usize::MAX {
                    continue;
                }
                let tp = self.data.attr_type(rec, a_nr);
                if boxed_cell_def(&tp, &self.data).is_some() {
                    continue;
                }
                let Some(cell_name) = cell_struct_name(&tp, &self.data) else {
                    continue;
                };
                let cell_d_nr = self.data.made_nr(&cell_name);
                if cell_d_nr == u32::MAX {
                    continue;
                }
                // A record's cell is shared at every depth (P17-R1 stage 2, ruled A).
                let deps = if self.record_cell_name(name).is_some() {
                    Deps::share_sentinel()
                } else {
                    Deps::none()
                };
                self.data
                    .retype_capture_attr(rec, a_nr, Type::Reference(cell_d_nr, deps));
            }
        }
    }

    /// `@FR-L-CapWrite`, P17-R1 stage 2 (ruled A) — a record one closure of `parent_d` replaces
    /// whole is one cell for every closure over it: one that only reads it, built before the
    /// writer was parsed, still captures the record itself and is given the cell here.
    fn share_record_cells(&mut self, parent_d: u32, lambdas: &[u32]) {
        for name in self.data.def(parent_d).scalars_to_box().to_vec() {
            for lam in lambdas {
                let rec = self.data.def(*lam).closure_record();
                if rec == u32::MAX {
                    continue;
                }
                let a_nr = self.variable_attr(*lam, rec, &name);
                if a_nr == usize::MAX {
                    continue;
                }
                let tp = self.data.attr_type(rec, a_nr);
                // The record itself is held as a shared reference, its `?` already taken off.
                let held = match tp.base() {
                    Type::Reference(d, _) => Type::Reference(*d, Deps::none()),
                    Type::Enum(d, true, _) => Type::Enum(*d, true, Deps::none()),
                    _ => continue,
                };
                if boxed_cell_def(&held, &self.data).is_some() {
                    continue;
                }
                let Some(cell_name) = self.record_cell_name(&name) else {
                    continue;
                };
                let cell_d_nr = self.data.made_nr(&cell_name);
                if cell_d_nr != u32::MAX {
                    self.data.retype_capture_attr(
                        rec,
                        a_nr,
                        Type::Reference(cell_d_nr, Deps::share_sentinel()),
                    );
                }
            }
        }
    }

    /// The cell a captured nullable record `name` of the body being parsed takes, by the type
    /// its variable has here.
    fn record_cell_name(&self, name: &str) -> Option<String> {
        let v = self.vars.var_by_own_name(name);
        if v == u16::MAX || !nullable_record(self.vars.tp(v), &self.data) {
            return None;
        }
        cell_struct_name(self.vars.tp(v), &self.data)
    }

    /// Pass 1, at the end of a body that builds closures — a function's or a lambda's
    /// (`@FR-L-CapWrite`, P17-D12): the facts its closures' storage depends on are final now.
    /// Every step reads `fn_lambdas` and none empties it: a lambda ends before the body around
    /// it, whose own end still has to reach the records nested in that lambda
    /// (`box_nested_capture_attrs`, `share_unchanged_value_captures`).
    pub(crate) fn closure_parent_end(&mut self, parent_d: u32) {
        self.finalize_capture_storage(parent_d);
        self.share_unchanged_value_captures(parent_d);
        self.add_capture_owner_slots(parent_d);
        self.add_captured_link_slots(parent_d);
        self.box_nested_capture_attrs(parent_d);
        self.reject_shared_mutable_scalar_captures(parent_d);
        self.unrename_mixed_mid_return_locals(parent_d);
    }

    /// @C74 — a mutated scalar may be captured by one closure on a run; a second that can
    /// coexist with it is refused.
    pub(crate) fn reject_shared_mutable_scalar_captures(&mut self, parent_d: u32) {
        if !self.first_pass
            || parent_d == u32::MAX
            || (parent_d as usize) >= self.data.definitions.len()
        {
            return;
        }
        let Some(lambdas) = self.fn_lambdas.get(&parent_d).cloned() else {
            return;
        };
        let scalars = self.data.def(parent_d).scalars_to_box().to_vec();
        if scalars.is_empty() {
            return;
        }
        for name in &scalars {
            let capturing: Vec<u32> = lambdas
                .iter()
                .copied()
                .filter(|&lam| {
                    // The lambda's own captures: a fn field's lambdas share a union record that
                    // holds every one's (loft#1874), so two counters over a variable each,
                    // kept in one struct type, read as two closures over each (P17-G3).
                    let rec = self
                        .own_closure_record
                        .get(&lam)
                        .copied()
                        .filter(|_| {
                            !crate::env_once!(
                                std::env::var_os("LOFT_NO_OWN_CAPTURE_COUNT").is_some()
                            )
                        })
                        .unwrap_or_else(|| self.data.def(lam).closure_record());
                    let spelled = self.captured_as(lam, name);
                    rec != u32::MAX
                        && spelled.is_some_and(|spelled| {
                            (0..self.data.attributes(rec))
                                .any(|a_nr| self.data.attr_name(rec, a_nr) == spelled)
                        })
                })
                .collect();
            // `@FR-L-CapOne` — closures that cannot both be built on one run (opposite arms, or
            // an arm that returns and the code after it) leave the cell one owner on each run,
            // which is all @C74 asks for (P17-G4).  Refused where two of them can coexist.
            let body = self.data.body(parent_d).code().clone();
            let cell = self.vars.var_by_own_name(name);
            let coexist = |a: u32, b: u32| {
                crate::env_once!(std::env::var_os("LOFT_NO_EXCLUSIVE_CAPTURERS").is_some())
                    || !crate::scopes::lambdas_are_mutually_exclusive(&self.data, &body, a, b, cell)
            };
            let pair = capturing.iter().enumerate().find_map(|(i, &a)| {
                capturing[i + 1..]
                    .iter()
                    .find(|&&b| coexist(a, b))
                    .map(|&b| (a, b))
            });
            let capturers = capturing.len();
            // P17-R1 stage 2, ruled A: every closure over a record's cell reads through it.
            let record_cell = capturing.first().is_some_and(|&lam| {
                let rec = self.data.def(lam).closure_record();
                let a = self.variable_attr(lam, rec, name);
                a != usize::MAX
                    && boxed_cell_def(&self.data.attr_type(rec, a), &self.data)
                        .and_then(|c| self.data.def(c).attributes().first())
                        .is_some_and(|v| record_cell_value(&v.typedef, &self.data))
            });
            if let Some((_, second)) = pair
                && !record_cell
            {
                // At the SECOND closure that captures it — the one that makes the variable
                // shared — not wherever the lexer stands when the function ends (loft#2089).
                let at = *self.data.def(second).position();
                let name = crate::variables::author_spelling(name);
                diagnostic_at!(
                    self.lexer,
                    &at,
                    Level::Error,
                    "variable `{name}` is mutated through a closure and captured by \
                     {capturers} closures; sharing a mutable variable between closures \
                     is not supported — hold the shared state in a struct field instead \
                     (e.g. `state = State {{ {name}: ... }}` captured by all closures)"
                );
            }
        }
    }

    /// `@FR-L-CapScalar`, `@FR-L-CapHeap` (@C198) — the storage of capture `name` of type `tp` in
    /// lambda `lambda_d_nr`'s record.  A value struct the closure does not write is stored
    /// INLINE: the build copies it into the record, so the closure answers the value it had at
    /// creation and the record releases the copy with itself.  One the closure writes — or a
    /// lambda nested in it writes through it — is shared as every heap capture is
    /// ([`Self::closure_attr_type`]), so the write reaches the variable.  A `V?` is held as the
    /// tagged slot a struct's `V?` field is.  A `&V` parameter is shared whatever the closure
    /// does (`@FR-L-CapRef`): the `&` is the link to the caller's value
    /// ([`Self::note_value_capture_writes`] counts it written).
    pub(crate) fn capture_storage(&mut self, lambda_d_nr: u32, name: &str, tp: &Type) -> Type {
        if let Type::Reference(d, _) = tp.base()
            && !crate::keys::value_capture_copy_off()
            && self.data.is_value_struct(*d)
            && !self
                .value_capture_writes
                .get(&lambda_d_nr)
                .is_some_and(|w| w.iter().any(|n| n == name))
        {
            let inline = Type::Reference(*d, Deps::none());
            return if tp.is_optional() {
                Type::optional(inline)
            } else {
                inline
            };
        }
        self.closure_attr_type(tp)
    }

    /// `@FR-L-CapScalar` — record the value-struct captures lambda `d_nr` writes (its
    /// `mutated_captures`, and every write `find_written_vars` sees: a `&` hand-off, a callee
    /// that writes the parameter), with a `&V` it captures and those its nested lambdas wrote
    /// through it, and hand them to the enclosing definition `outer`: a capture a nested
    /// lambda writes is written by every lambda that relays it.  Pass 1, before the record is
    /// synthesized; a nested lambda's record is synthesized before its enclosing one's.
    fn note_value_capture_writes(&mut self, d_nr: u32, outer: u32) {
        let mut written = self
            .value_capture_writes
            .get(&d_nr)
            .cloned()
            .unwrap_or_default();
        for (name, tp) in &self.captured_names {
            let value_struct =
                matches!(tp.base(), Type::Reference(d, _) if self.data.is_value_struct(*d));
            // A `&V` the lambda captures stays shared whatever it does (`@FR-L-CapRef`): the
            // capture context holds the pointee, so the `&` is read off the parameter of the
            // definition that binds the name.
            // (`u32::MAX` owns the names of a parameter's default, whose function is not recorded
            // yet: read there, the lambda is read again in the default's own function.)
            let linked = self.capture_owner.get(name).is_some_and(|&o| {
                if o == u32::MAX {
                    return false;
                }
                let a = self.data.attr(o, name);
                a != usize::MAX && matches!(self.data.attr_type(o, a).base(), Type::RefVar(_))
            });
            if value_struct
                && !written.contains(name)
                && (linked
                    || self.data.def(d_nr).mutated_captures.contains(name)
                    || capture_written(&self.data, d_nr, name))
            {
                written.push(name.clone());
            }
        }
        if outer != u32::MAX {
            let up = self.value_capture_writes.entry(outer).or_default();
            for n in &written {
                if !up.contains(n) {
                    up.push(n.clone());
                }
            }
        }
        self.value_capture_writes.insert(d_nr, written);
    }

    /// The closure-record ATTRIBUTE type for a capture whose logical type is `tp` —
    /// the STORAGE encoding, which is deliberately not the same thing.
    ///
    /// P260 (2026-05-13): ALL Reference captures store as a 12-byte `Parts::DbRef`
    /// pointing at the live original (`typedef::fill_database`'s arm fires on non-empty
    /// deps).  Inline-byte storage was wrong even for a read-only capture — the closure
    /// then reads a stale snapshot when the outer scope mutates a non-scalar field of
    /// the source struct, and closure-side writes to compound fields (a vector field, a
    /// nested struct, an element) silently no-op against the inline copy.  The arm was
    /// once gated on `is_mutated(name)`, and that gate was wrong: this is an
    /// architectural decision ("don't deep-copy a possibly-large struct into a closure
    /// record"), not a property of whether THIS closure writes to the capture.
    ///
    /// @PLN93 (#511): a captured COLLECTION borrows the outer collection, so it takes
    /// the same shared-DbRef representation — the whole schema / read / write path on
    /// both backends then reuses the proven Reference-DbRef machinery, and the body
    /// recovers the real collection type from `capture_context` (`parser/objects.rs`).
    /// The `Reference` content def is inert for a DbRef field (never laid out inline);
    /// carrying the collection's content def keeps it meaningful.
    ///
    /// The share marker itself is only read by `fill_database` and by `generation`'s
    /// native mirror, and closure records are its sole producer, so none of this reaches
    /// user-defined struct fields.  Ownership (which marker) is decided later, after
    /// scope analysis — see `scopes::mark_borrowed_captures` (#682).
    ///
    /// A value struct no closure writes is the exception, decided before this is asked
    /// ([`Self::capture_storage`]): a value, so a copy is what the closure must hold (@C198).
    pub(crate) fn closure_attr_type(&mut self, tp: &Type) -> Type {
        // `@FR-L-CapHeap` — a capture whose type names a type declared further down is
        // unresolved in pass 1, wherever the stub sits: a record, a vector's element, a `?`.
        // Its storage form is decided by what it resolves to, so the attribute stays the
        // `Unknown(0)` sentinel `resolve_forward_captures` re-types in pass 2.  Kept as the
        // stub instead, the end of pass 1 resolves it as a plain field (`copy_unknown_fields`):
        // a record is stored INLINE, so the closure reads a copy where it must share the
        // caller's store, and a vector's element has no definition to answer (loft#2867).
        if tp.has_unknown() {
            return Type::Unknown(0);
        }
        // A NULLABLE heap value takes the same storage as its dense twin, and that is the
        // whole of `@FR-L-CapHeap` rather than a special case: `S?` IS a `DbRef` whose `rec == 0`
        // means absent, so sharing it needs no wrapper.  Left to fall through, the `S?`
        // spelling kept its `__nullable<S>` enum type, was COPIED into the closure record
        // inline while `S` was SHARED as a DbRef, and the body's read then applied the
        // enum's payload offset on top of a record the write had placed without one — a
        // garbage read out of a lambda that looked like a capture problem.
        if let Some(d) = self.data.nullable_struct_payload(tp) {
            return Type::Reference(d, Deps::share_sentinel());
        }
        // …and the same for a nullable COLLECTION, which is the other half of that rule and
        // was the half left behind: `.base()`, so `vector<τ>?` / `hash<τ[k]>?` share exactly
        // as their dense twins do.  Unpeeled it fell to `_ => tp.clone()`, the attribute kept
        // the collection type and was stored INLINE, and the body's read came back an
        // `OpGetField` where the dense capture reads an `OpGetDbRef` — so an append inside
        // the lambda was taken for a STRUCT FIELD append, resolved its parent against
        // `Type::Null`, and asked `Data::def` for `u32::MAX`: an internal compiler error on
        // three lines of ordinary source.
        // @FR-L-CapRef — a `&T` parameter captures as its POINTEE, and that is the rule
        // rather than a
        // convenience: `&` is a channel to the CALLER's slot, so the capture question is
        // asked of what it points at.  `(L-CapHeap)` then shares a `&S` / `&vector<τ>`
        // exactly as its bare twin — the DbRef is the same one either way — and
        // `(L-CapScalar)` copies a `&integer` / `&text` at closure creation.  Unpeeled,
        // every `&` shape fell to `_ => tp.clone()`, kept `RefVar(τ)` as the attribute
        // type, and reached `get_val`'s catch-all: *"Field access not supported on type
        // &integer"*, on a lambda body containing no field access.
        //
        // ⚠ What this does NOT give back is the `&` itself.  A write THROUGH the capture
        // to the caller's slot — a scalar write, or a whole-value rebind of a heap
        // capture — needs the ref in the record and a write-back, which the language does
        // not have (@C115); `reject_ref_capture_write` refuses those at the
        // capture site rather than letting them land in a copy.
        let tp = match tp {
            Type::RefVar(inner) => inner.as_ref(),
            other => other,
        };
        match tp.base() {
            Type::Reference(d, _) => Type::Reference(*d, Deps::share_sentinel()),
            Type::Hash(c, _, _)
            | Type::Sorted(c, _, _)
            | Type::Index(c, _, _)
            | Type::Radix(c, _, _)
            | Type::Trie(c, _, _) => Type::Reference(*c, Deps::share_sentinel()),
            Type::Vector(elm, _) => {
                Type::Reference(self.data.type_elm(elm), Deps::share_sentinel())
            }
            // A STRUCT-ENUM is a record in a store like a struct, so it is shared like one.
            // Copied in, the closure missed a write through the variable, its own rebind
            // reached nowhere, and the local stayed a capture while no record held its store,
            // so a rebind freed that store twice (P17-D3).
            Type::Enum(d, true, _) if !crate::keys::enum_capture_share_off() => {
                Type::Reference(*d, Deps::share_sentinel())
            }
            _ => tp.clone(),
        }
    }

    /// #686 — re-type any closure-record attribute that pass 1 had to leave UNRESOLVED,
    /// now that pass 2 knows what the capture really is.
    ///
    /// A capture whose type mentions a type declared LATER in the file is
    /// `Unknown(0)` when pass 1 freezes the record's attributes (`ch = w.chunks[1]`
    /// where `World` comes further down).  Pass 2 has the resolved type in
    /// `capture_context`, and the body is about to read the attribute for BOTH its own
    /// type-check (`parser/objects.rs`) and the field's storage shape — so the repair
    /// has to happen here, before `parse_code`, not at the record-synthesis epilogue
    /// that runs after the body.
    ///
    /// Attributes are matched by NAME against `capture_context`, which holds every
    /// enclosing binding: `captured_names` is still empty at this point (it fills as
    /// the body parses).  Only unresolved attributes are touched, so a record that
    /// pass 1 typed correctly is left exactly as it was.
    ///
    /// The record is then laid out here rather than by `fill_all`.  `fill_all` runs at
    /// the END of the pass, but `emit_lambda_code` needs the record's `known_type` for
    /// its `OpDatabase` the moment this lambda finishes — and `typedef` deliberately
    /// deferred the layout while the attribute was unresolved
    /// (`has_nameless_unknown_attr`), because registering it then bakes a field with no
    /// position.  Field positions still come from `Stores::finish()` at the end of the
    /// pass, so laying out early only fixes the ORDER, not the mechanism.
    fn resolve_forward_captures(&mut self, lambda_d_nr: u32, closure_rec: u32) {
        if self.first_pass || closure_rec == u32::MAX {
            return;
        }
        let unresolved: Vec<(usize, String)> = (0..self.data.attributes(closure_rec))
            .filter(|&a| self.data.attr_type(closure_rec, a).is_unknown())
            .map(|a| (a, self.data.attr_name(closure_rec, a)))
            .collect();
        if unresolved.is_empty() {
            return;
        }
        for (a_nr, name) in unresolved {
            let Some((_, ctype)) = self
                .capture_context
                .iter()
                .find(|(n, _)| *n == name)
                .cloned()
            else {
                continue;
            };
            if ctype.is_unknown() {
                continue;
            }
            ensure_tuple_defs_for_capture(&mut self.data, &mut self.lexer, &ctype);
            let attr_tp = self.capture_storage(lambda_d_nr, &name, &ctype);
            self.data.set_attr_type(closure_rec, a_nr, attr_tp);
            self.note_shared_vector(closure_rec, &name, &ctype);
        }
        // Laid out as soon as nothing BLOCKS it, in the layout's own reading of that
        // (`typedef::lay_out_late`).  `Type::is_unknown` is not that reading: it takes a
        // `Reference` to definition 0 for an unresolved one, and a shared `vector<boolean>`
        // capture is stored as exactly that (`boolean` is definition 0), so a record holding
        // one beside a repaired capture was never laid out and the body's first read of the
        // repaired capture found no storage (loft#2496).
        crate::typedef::lay_out_late(&mut self.data, &mut self.database, closure_rec);
    }

    /// Record that the closure record `rec`'s attribute `name` shares the captured vector or keyed
    /// collection of type `tp` — see [`Data::closure_shared_vectors`].  A `&vector<τ>` capture
    /// shares its pointee, as `closure_attr_type` stores it.
    pub(super) fn note_shared_vector(&mut self, rec: u32, name: &str, tp: &Type) {
        let tp = tp.peel_link();
        if matches!(tp, Type::Vector(_, _)) || is_keyed(tp) {
            self.data
                .closure_shared_vectors
                .insert((rec, name.to_string()), tp.clone());
        }
    }

    /// The record type a captured fn-ref's closure half is typed with when the lambda it holds
    /// is a run-time fact (loft#1869): a parameter, or a local assigned more than one closure.
    /// It owns nothing, so nothing is released through the type; an adopted one is released by
    /// the d_nr it holds (`push_closure_releases`).
    pub(crate) fn fn_record_def(&mut self) -> u32 {
        let d = self.data.made_nr(FN_RECORD);
        if d != u32::MAX {
            return d;
        }
        let pos = *self.lexer.pos();
        self.data.add_made_def(FN_RECORD, &pos, DefType::Struct)
    }

    fn synthesize_closure_record(&mut self, lambda_d_nr: u32, lambda_name: &str) {
        let record_name = lambda_name.replace("__lambda_", "__closure_");
        let captures = self.captured_names.clone();

        if self.first_pass {
            // Create the struct definition in the first pass.
            let record_d_nr =
                self.data
                    .add_made_def(&record_name, self.lexer.pos(), DefType::Struct);
            for (name, tp) in &captures {
                // P216: ensure the synthetic `__tuple<…>` struct exists
                // for any tuple-typed capture before `fill_database`
                // walks the closure record's attributes — without this,
                // `type_elm(&Type::Tuple(_))` returns `u32::MAX` and the
                // closure record's tuple-typed attribute is silently
                // skipped at `typedef.rs:381`, leaving the closure
                // record with size 0 and the `OpDatabase` allocation
                // panicking with "Incomplete record" at
                // `src/store.rs:227`.
                ensure_tuple_defs_for_capture(&mut self.data, &mut self.lexer, tp);
                let attr_tp = self.capture_storage(lambda_d_nr, name, tp);
                // `@FR-B-Scope` — the slot bears the variable's own name: two variables of one
                // spelling are two captures (loft#3017).
                let slot = self.own_slot(lambda_d_nr, name);
                let a_nr = self
                    .data
                    .add_attribute(&mut self.lexer, record_d_nr, &slot, attr_tp);
                self.note_shared_vector(record_d_nr, &slot, tp);
                // loft#1869, `@FR-L-CapHeap` — a captured fn-ref that holds a closure keeps its
                // d_nr in the attribute and its closure RECORD beside it, a shared heap capture
                // like any struct: `<name>__clos`, adopted or borrowed as `(L-CapOwn)` says.
                if let Some(&inner) = self.capture_fn_lambda.get(name) {
                    let rec = if inner == u32::MAX {
                        self.fn_record_def()
                    } else {
                        self.data.def(inner).closure_record()
                    };
                    let clos = format!("{slot}__clos");
                    let c = self.data.add_attribute(
                        &mut self.lexer,
                        record_d_nr,
                        &clos,
                        Type::Reference(rec, Deps::share_sentinel()),
                    );
                    self.data.definitions[record_d_nr as usize].attributes[c].hidden = true;
                }
                let _ = a_nr;
                // loft#1540 — a capture of a read-only value is a read-only FIELD of the
                // record: the body reaches it through `__closure.<name>`, and a write through
                // a value-const field is refused at the write (`frozen_through`).
                if self.capture_const.contains(name) {
                    let a = self.data.attr(record_d_nr, &slot);
                    if a != usize::MAX {
                        self.data.definitions[record_d_nr as usize].attributes[a].value_const =
                            true;
                    }
                }
            }
            // Store the closure record def_nr on the lambda's definition.
            self.data.definitions[lambda_d_nr as usize].closure_record = record_d_nr;
        } else {
            let record_d_nr = self.data.made_nr(&record_name);
            // A lambda written into a fn field beside others keeps the union record pass 1
            // gave it (loft#1874, `Parser::unite_field_closure_records`).
            let current = self.data.def(lambda_d_nr).closure_record();
            let united = current != u32::MAX && self.data.def(current).is_union_record();
            if record_d_nr != u32::MAX && !united {
                self.data.definitions[lambda_d_nr as usize].closure_record = record_d_nr;
            }
        }
    }

    // <for-vector> ::= 'for' <id> 'in' <range> ['if' <cond>] '{' <expr> '}'
    /// A `for` comprehension beside other elements — `[0, for x in v { … }]`, `[for x in v { … },
    /// 5]`.  A comprehension is a whole vector literal, so this is reported once, naming the form
    /// that builds the same vector, and the rest of the literal is skipped to its closing `]`, so
    /// the parse resumes after it instead of cascading ("Expect token ;").
    fn refuse_mixed_comprehension(&mut self) {
        // The caret goes on the token that makes the literal mixed (the `for`, or the `,` after
        // a comprehension), read before the skip moves the scan past it.
        let at = self.lexer.peek().position;
        if !self.first_pass {
            diagnostic_at!(
                self.lexer,
                &at,
                Level::Error,
                "a `for` comprehension is a whole vector literal and takes no other elements \
                 beside it — build it on its own, `[for x in v {{ … }}]`, and add the others \
                 with `+=`"
            );
        }
        let mut depth = 0i32;
        loop {
            match &self.lexer.peek().has {
                crate::lexer::LexItem::None => break,
                crate::lexer::LexItem::Token(t) if depth == 0 && *t == "]" => break,
                crate::lexer::LexItem::Token(t) if matches!(*t, "(" | "[" | "{") => {
                    depth += 1;
                }
                crate::lexer::LexItem::Token(t) if matches!(*t, ")" | "]" | "}") => {
                    depth -= 1;
                }
                _ => {}
            }
            self.lexer.cont();
        }
    }

    // Implements [for n in range { body }] vector comprehensions.
    #[allow(clippy::too_many_arguments)]
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_vector_for(
        &mut self,
        vec: u16,
        elm: u16,
        in_t: &mut Type,
        val: &mut Value,
        is_var: bool,
        is_field: bool,
        block: bool,
        parent_tp: &Type,
    ) -> Type {
        let open = self.open_literal.take();
        // The same question `parse_vector` asks of this type before handing it over: is the
        // element type the destination's (a typed local, a field, a parameter, a return) or
        // still to be inferred from the body?
        let declared = declared_element(in_t);
        // `(I-Comp)` — the comprehension's header IS a `for` loop's, so it destructures as one
        // does: `[for (a, b) in v { … }]` binds the members, through the loop statement's own
        // binder code (`destructure_binders`).
        let Ok(destructure_names) = self.parse_destructure_names() else {
            return Type::Null;
        };
        let src_id = if destructure_names.is_some() {
            let pos = self.lexer.peek().position;
            self.vars.destructure_label(pos.line, pos.pos)
        } else if let Some(id) = self.lexer.has_identifier() {
            id
        } else {
            diagnostic!(self.lexer, Level::Error, "Expect variable after for");
            return Type::Null;
        };
        // loft#915 — the name this comprehension's loop BINDS.  Its variable and its
        // `#index` / `#next` companions all hang off it, so a second comprehension over
        // the same name in one function shares nothing with the first.
        let id = self.vars.loop_binding(&src_id);
        self.lexer.token("in");
        let loop_nr = self.vars.start_loop();
        let mut expr = Value::Null;
        // Bind the range bounds to THIS comprehension.  `last_range_*` is parser-wide
        // state written by whichever range was parsed last, so it is only trustworthy
        // in the window between clearing it and reading it back: cleared here, it is
        // `Some` after the parse below exactly when the iterable IS a range
        // (`parse_in_range_body` is the only writer), so a text or keyed iterable
        // cannot inherit an earlier loop's bounds.
        // Snapshotting BEFORE the body is parsed matters just as much — the body
        // may contain ranges of its own, and they would otherwise be read as this
        // comprehension's length.
        self.last_range_from = None;
        self.last_range_till = None;
        let mut in_type = self.parse_in_range(&mut expr, &mut Value::Null, &Type::Null, &id);
        let slice_subj = self.slice_source(&expr);
        self.walk_chain_cursor(&mut expr, &mut in_type);
        // `@FR-I-Done` — a `&vector` ends on its length, as the vector does.
        Self::walk_link_as_vector(&mut in_type);
        let orig_coll_expr = expr.clone();
        let iterable_fact = std::mem::take(&mut self.operand_fact);
        let range_ends = (self.last_range_from.take(), self.last_range_till.take());
        let range_bounds = range_ends.0.clone().zip(range_ends.1.clone());
        let walk_src = self.extract_walk_source(&expr, &in_type);
        let mut comp_scratch_var: u16 = u16::MAX;
        let mut fill = Value::Null;
        let named_source = self.name_loop_source(&id, &mut expr, &mut in_type);
        if matches!(in_type, Type::Vector(_, _)) {
            let vec_var = self.create_unique("vector", &in_type);
            // The loop iterates THIS temp, so its identity is load-bearing: materialising it
            // would walk a copy while the body's `#remove` empties the original.
            self.vars.set_iteration_source(vec_var);
            // `create_unique` hands pass 2 the temp pass 1 minted, with pass 1's TYPE, and a
            // source's deps can exist only on pass 2: a lambda's capture read
            // (`[for x in ys …]` over a captured `ys`) is typed `vector["__closure"]` there.
            // Without them the temp reads as an OWNER and scope analysis frees it — the
            // capture's store, on the first call — so every later reader of `ys` met a freed
            // store (empty on the interpreter, garbage on native).  The `for` loop has always
            // re-typed its temp here (`collections.rs`); the comprehension now does too.
            if !self.first_pass {
                self.vars.set_type(vec_var, in_type.clone());
            }
            in_type = in_type.depending(vec_var);
            fill = v_set(vec_var, expr);
            expr = Value::Var(vec_var);
        } else if let Some((sv, snapshot)) = self.keyed_snapshot(&mut expr, &mut in_type, false) {
            // A keyed source is walked through its ordered snapshot, as a `for` walks it.
            comp_scratch_var = sv;
            fill = snapshot;
        } else if matches!(in_type.base(), Type::Sorted(..) | Type::Index(..))
            && self.ir_has_user_call(&expr)
        {
            // loft#2579 — an ordered keyed source is handed to every step: held once, as a
            // `for` statement holds it (`hold_loop_source`).
            fill = self.hold_loop_source(&mut expr, &mut in_type);
        }
        let var_tp = self.for_type(&in_type);
        // A `_` loop's counters are its own, as a `for` statement's are: by name, every `_`
        // comprehension's `_#index` was one variable, and a nested one advanced the outer's.
        let counter = |p: &mut Self, suffix: &str| {
            if id == "_" {
                p.create_unique(suffix, &p.count_type())
            } else {
                p.create_loop_counter(&id, suffix)
            }
        };
        let (iter_var, pre_var) = if super::collections::walks_text(&in_type) {
            let pos_var = counter(self, "next");
            self.vars.defined(pos_var);
            let index_var = counter(self, "index");
            self.vars.defined(index_var);
            (pos_var, Some(index_var))
        } else {
            let iv = counter(self, "index");
            self.vars.defined(iv);
            (iv, None)
        };
        // `@FR-B-Scope`, as a `for` statement's variable: no shadow of a local still in scope,
        // and an ended binding its spelling named is given back after the body (loft#2321).
        self.refuse_loop_shadow(&id, &src_id);
        let prior = self.vars.var(crate::variables::VarName::written(&src_id));
        // `_` takes a fresh slot per loop, as a `for` statement's does (`loop_binding`): two
        // comprehensions over different element types in one function shared one `_`, which
        // the second retyped under the first — the interpreter read a record through an
        // integer slot and the C backend refused the function.
        let for_var = if id == "_" {
            self.create_unique("_", &var_tp)
        } else {
            self.create_loop_var(&id, &var_tp)
        };
        let spelling = self.ended_spelling(&src_id, prior, for_var);
        // The body reads the name the program wrote (loft#915); `_` names THIS loop's binding
        // while its body is parsed, and the outer one again afterwards (loft#762).
        if id != src_id {
            self.vars
                .set_name(crate::variables::VarName::written(&src_id), for_var);
        }
        let outer_discard: Option<u16> = if id == "_" && for_var != u16::MAX {
            self.vars
                .set_name(crate::variables::VarName::written("_"), for_var)
        } else {
            None
        };
        self.vars.defined(for_var);
        self.bind_loop_variable(&iterable_fact, for_var);
        self.mark_constant_view(for_var, slice_subj.as_ref().unwrap_or(&orig_coll_expr));
        // The binders exist before the filter is parsed: it reads them.
        let mut destructure_setup = match &destructure_names {
            Some(names) => self.destructure_binders(names, for_var, &var_tp),
            None => Vec::new(),
        };
        let walk_active = self.begin_walk_replace(walk_src.as_ref().map(|(s, ..)| s));
        let mut if_step = self.loop_filter(for_var);
        // Captured BEFORE `iterator` rewrites `create_iter`: the collection as written, so
        // the length-based break re-reads the SOURCE rather than the iterator state.
        // Mirrors the `for` statement's `orig_coll_expr`.
        let src_coll = expr.clone();
        let mut create_iter = expr;
        let it = Type::Iterator(
            Box::new(var_tp.clone()),
            Box::new(Type::Null),
            crate::data::CursorKeeps::NONE,
        );
        let errors_before_iterable = self.lexer.diagnostics().error_count();
        super::collections::slice_counter_is_index(&mut create_iter, iter_var, pre_var);
        let (iter_next, walk_keep) =
            self.iterator_by_key(&mut create_iter, &in_type, &it, iter_var, pre_var);
        if !self.first_pass && iter_next == Value::Null {
            // The `for` statement's two recovery rules (loft#1453): the fallback line only
            // when `iterator` reported nothing of its own — a nullable source is refused
            // there, naming the `?` and both discharges — and the body consumed, so the
            // literal's `]` is where the parse resumes.  Without them a refused source
            // cascaded into six errors about the parser's own state.
            if self.lexer.diagnostics().error_count() == errors_before_iterable
                && !self.source_refused
            {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Need an iterable expression in a for statement"
                );
            }
            // The loop's scope closed with it, as the `for` statement closes its own here: left
            // open, the enclosing loop's `finish_loop` stopped the compiler.
            self.vars.finish_loop(loop_nr);
            self.finish_walk_replace(walk_active, None);
            self.skip_braced();
            // The poison of an error already reported, not `null`: a `null` element made the
            // literal a `vector<…>?` and every later use of it warned about an absence nobody
            // wrote.
            return Type::Never;
        }
        let mut for_next = v_set(for_var, iter_next);
        self.vars.loop_var(for_var);
        Self::destructure_into_filter(&mut if_step, &mut destructure_setup);
        let in_loop = self.in_loop;
        self.in_loop = true;
        // Parse body as an expression-returning block: [for n in range { expr }]
        // `@FR-T-Chk-Vec` — a tagged element (`@FR-L-Null-Tag`) is declared as `S?`, and that is
        // the type the body is read at: `__nullable<S>` is how the element STORES it, which
        // `build_comprehension_code` writes.  Handed the stored type, the block answered it for
        // a body whose value was a plain `S`, and the record was copied in without its tag.
        let value_tp = self.element_value_type(in_t);
        let nullable_hint = value_tp != *in_t;
        // The block answers its own type: it says what the value views, which the slot holding it
        // has to know.
        let body_expected = Type::Unknown(0);
        // `@FR-T-Chk-Vec`: each element is checked against the declared `τ`, so a literal in
        // the body that needs a type (`[]`, a nested comprehension) reads it from `τ`.
        // Handed as the literal HINT, not as the block's expected type: typed by
        // its expected type the block answers the bare `τ`, and a body that views its
        // destination (`w.ns[i] ?? []` built into the field `w.ns`) lost the dep that says so
        // — the element was then freed as though the body owned it, and `w`'s store with it.
        let saved_expected = self.expected.clone();
        if declared {
            self.seed_leaving_value_hint(&value_tp);
        }
        let body_pos = *self.lexer.peek_pos();
        let mut body = Value::Null;
        let captures = self.take_is_captures();
        let taken_body = self.capture_took_body.is_some();
        // `@FR-N-Guard` — the body runs again after its end, as a `for` statement's does.
        let body_at = self.lexer.peek().position;
        let range_facts = self.fact_mark();
        self.assume_counter(&range_ends, for_var);
        let loop_writes = self.loop_writes_begin(&body_at);
        let filter_facts = self.assume_filter(&if_step);
        let body_type = self.parse_block("for", &mut body, &body_expected);
        self.loop_writes_end(loop_writes);
        self.place_is_captures(captures, &mut body);
        self.forget_facts(filter_facts);
        if let Some(prev) = outer_discard {
            self.vars
                .set_name(crate::variables::VarName::written("_"), prev);
        }
        self.expected = saved_expected;
        self.restore_loop_spelling(spelling);
        let is_coro = matches!(in_type.base(), Type::Iterator(..))
            && matches!(for_next.unspan(), Value::Set(_, rhs)
                if matches!(rhs.unspan(), Value::Call(d, _) if self.data.def(*d).name() == "OpCoroutineNext"));
        let existing_step = self.vars.loop_step_var(loop_nr);
        let step_var = self.split_loop_item_view(
            for_var,
            &var_tp,
            &in_type,
            is_coro,
            existing_step,
            &[&orig_coll_expr],
            &mut for_next,
            &[&body, &if_step],
        );
        let held_var = if comp_scratch_var == u16::MAX
            && let Value::Set(hv, _) = fill.unspan()
        {
            Some(*hv)
        } else {
            None
        };
        if let Some(bind) = named_source {
            fill = Value::Insert(vec![bind, fill]);
        }
        let loop_state_var = self.vars.loop_state_var(for_var);
        let walk_rw = Self::build_walk_rewrite(
            walk_src,
            held_var,
            comp_scratch_var,
            iter_var,
            loop_state_var,
            for_var,
            step_var,
        );
        self.finish_walk_replace(walk_active, walk_rw);
        self.settle_walk_keep(
            walk_keep,
            step_var,
            &mut for_next,
            &mut if_step,
            &mut body,
            &body_type,
        );
        Self::prepend_destructure(&mut body, destructure_setup, &body_type);
        // The comprehension is a vector of what its body yields.
        if self.abstract_on() {
            let body_fact = std::mem::take(&mut self.operand_fact);
            self.comprehension_fact = Some(crate::data::AliasFact::vector(body_fact));
        }
        // #319 — a struct-literal body returns `Rewritten(Reference(...))`.
        // The wrapper is a parse-internal marker, not an element type:
        // leaking it into the vector's element type broke every later
        // `qs[i] ?? …` on the comprehension result (the ncc temp lost its
        // dep chain and stack slot — "Incorrect var __ncc_N[65535]").
        let mut elem_type = if let Type::Rewritten(t) = body_type {
            *t
        } else {
            body_type
        };
        // `@FR-C-Never` — a body no value ever leaves (`{ return }`, or the braces the filter's
        // `is V { … }` read as its fields) gives the list no element type.
        if matches!(elem_type.base(), Type::Never) {
            if !self.first_pass && !taken_body {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "comprehension body must produce a value — every way through the `{{ … }}` \
                     after `for … in …` leaves it"
                );
            }
            self.in_loop = in_loop;
            self.vars.finish_loop(loop_nr);
            return Type::Never;
        }
        // A comprehension body must produce an element value.  An empty body
        // `[for i in r {}]` (or a void-producing one) yields `Void`, which
        // downstream lifetime/codegen reads as an Unknown definition
        // (`control.rs` block_result, `data.rs::def`) and panics.  Report it
        // cleanly and recover with a dense element type so later passes don't crash.
        if matches!(elem_type, Type::Void) {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "comprehension body must produce a value — the `{{ … }}` after \
                     `for … in …` cannot be empty"
                );
            }
            elem_type = crate::data::I64.clone();
        }
        // @FR-N-Decl, @FR-N-Store — a DECLARED element type is the slot's commitment, and the
        // body's value is stored INTO it: it converts (a range-typed `i % 7` widens to the
        // `integer` the slot holds, an integer body becomes the `float` of a `vector<float>`)
        // and the vector keeps the type its destination declared.  A literal's elements have
        // always taken this road (`parse_item`); the comprehension is the same slot with one
        // element per pass, and it used to REPLACE the declared type with the body's own —
        // which a typed local, a parameter and a return then refused ("cannot change type
        // from vector<integer> to vector<integer(-6, 6)>"), while a struct FIELD built the
        // vector one byte an element and read it back eight wide, silently.
        //
        // Storage is the test, not kind: `is_equal` reads two integers as one type whatever
        // their ranges, and in a vector the range IS the stride (`@FR-H-Stride`), so a body of
        // `integer(-6, 6)` into `integer` is a conversion here even though the register
        // value is the same.  A body that already IS the declared type takes the road it
        // always took — the element type is the body's, whose DEPS name what the element
        // views (the buffer route reads them; typed by the destination's deps, a struct
        // element became a view of the field it was replacing).  Pass 1 keeps the declared
        // type and converts nothing — a body's type there can still be a placeholder (a
        // call to a function declared below), and both passes must agree on the vector's
        // type; pass 2 converts.  A nullable record element is outside all of this: its body was
        // read at `S?`, which is what the element holds.
        // `@FR-T-Record` — each tuple element is copied member by member into the vector's own
        // `__tuple<…>` record, so frame borrows on the body's tuple members do not enter the
        // vector's element type.
        elem_type = crate::data::Data::normalize_stored_tuple_type(&elem_type);
        // `@FR-C-Var` — and one that yields a variant fills a list of the enum, as an item of a
        // literal does: a list of one variant is stored smaller than the list it is joined to.
        if !declared {
            elem_type = Self::whole_element(&self.data, elem_type);
            if let Some(wide) = self.widen_variant_members(&elem_type) {
                self.convert(&mut body, &elem_type, &wide);
                elem_type = wide;
            }
        }
        let body_known =
            !elem_type.is_unknown() && !crate::data::Data::type_has_unresolved(&elem_type);
        // `@FR-L-Null-Tag`, `@FR-I-Comp` — a comprehension no type was declared for is a vector of
        // what its body yields: a body that yields `S?` fills the element a written `vector<S?>`
        // has, as `integer?` fills its own.  Kept dense, a null became an `S` of zeroes.
        let stored = if open.is_some() && body_known {
            let stored = self.open_literal_item(open.as_ref(), &elem_type);
            elem_type = Type::optional(elem_type);
            (self.element_value_type(&stored) != stored).then_some(stored)
        } else {
            self.nullable_record_element(&elem_type)
        };
        let written = if declared {
            None
        } else {
            self.written_tuple(&elem_type)
        };
        let boxed = written.is_some();
        let (nullable_hint, value_tp) = match stored.or(written) {
            Some(written) if boxed => {
                *in_t = crate::data::Data::normalize_stored_tuple_type(&written);
                (false, in_t.clone())
            }
            Some(stored) if !declared => {
                *in_t = stored;
                (true, elem_type.without_deps())
            }
            _ => (nullable_hint, value_tp),
        };
        let body_resolved = !crate::data::Data::type_has_unresolved(&elem_type);
        let same_kind = body_resolved && elem_type.is_equal(in_t);
        let same = same_kind && elem_type.same_element_storage(in_t);
        if declared && same_kind && !self.first_pass {
            let want = value_tp.clone();
            if let Some(spec) = self.fit_comprehension_item(&mut body, &elem_type, &want) {
                self.range_advice.push((spec, body_pos));
                if self.context == u32::MAX {
                    self.tell_range_advice(0);
                }
            }
        }
        self.forget_facts(range_facts);
        if !nullable_hint
            && !boxed
            && (!declared || same || crate::data::Data::type_has_unresolved(in_t))
        {
            *in_t = elem_type;
        } else if same_kind || (nullable_hint && elem_type.is_equal(&value_tp)) {
            // The same kind at another width — `integer(-6, 6)` for `integer`, a tuple with
            // such a member: the value in the register is the same, so nothing converts and
            // the declared type decides the width the element is written at.
        } else if !self.first_pass && body_resolved {
            let want = value_tp.clone();
            if !self.convert_store_lenient(
                &mut body,
                &elem_type,
                &want,
                "the comprehension element",
                Some(&body_pos),
            ) {
                if numeric_narrowing(&elem_type, &want) {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "cannot store {} elements in a vector<{}> (would lose precision); \
                         cast the body explicitly with 'as {}'",
                        elem_type.source_name(&self.data),
                        want.source_name(&self.data),
                        want.source_name(&self.data)
                    );
                } else {
                    let cure = self.enum_number_cure(&elem_type, &want);
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "cannot store {} elements in a vector<{}>{cure}",
                        elem_type.source_name(&self.data),
                        want.source_name(&self.data)
                    );
                }
            }
        }
        self.in_loop = in_loop;
        self.vars.finish_loop(loop_nr);
        // The source and its index variable an own buffer ends its walk by, when the source is
        // a vector; any other source ends by its iterator.  Both own-buffer builds below read it.
        let vector_end = if matches!(in_type, Type::Vector(_, _)) {
            Some((src_coll.clone(), iter_var))
        } else {
            None
        };
        // `(I-Comp)` into a KEYED destination: a literal takes its destination's type
        // (loft#703), and a comprehension is a literal — but it cannot know an element's key
        // before its body has run, so it never builds THROUGH a keyed collection (filed by the
        // vector record protocol, a hash read back corrupt).  It builds a `vector<E>` of its own
        // and files it by key: into a keyed local or value-position accumulator here, with
        // `OpFillKeyed`; into a keyed field through the field's vector-value route, below
        // (@PLN236 P4-D18).
        if !is_field && self.keyed_local_kind(vec) {
            let keyed_tp = self.vars.tp(vec).base().clone();
            self.data.vector_def(&mut self.lexer, in_t);
            if self.first_pass {
                return keyed_tp;
            }
            let Some(kt) = self.keyed_known_type(&keyed_tp) else {
                return keyed_tp;
            };
            let out_tp = Type::Vector(Box::new(in_t.clone()), Deps::none());
            let out = self.create_unique("vec", &out_tp);
            self.vars.defined(out);
            let out_elm = self.unique_elm_var(&out_tp, in_t, out);
            let mut built = Value::Null;
            let vec_tp = Type::Vector(Box::new(in_t.clone()), Deps::frame(parent_tp.depend()));
            self.build_comprehension_code(
                out,
                &Value::Var(out),
                out_elm,
                in_t,
                &in_type,
                &var_tp,
                for_var,
                for_next,
                pre_var,
                vector_end,
                fill,
                create_iter,
                if_step,
                body,
                &mut built,
                false,
                false,
                true,
                vec_tp,
            );
            let mut ops = Vec::new();
            // A value-position accumulator (`__kvb_N`) mints its store as a keyed literal's
            // does (`build_vector_list`); a named local's store is its declaration's.
            if !is_var && self.keyed_local(vec) {
                ops.push(v_set(vec, Value::Null));
                ops.push(self.cl("OpDatabase", &[Value::Var(vec), Value::Int(i32::from(kt))]));
            }
            ops.push(built);
            // The build reads its sources, the replaced local among them, before the local's
            // clear (`(E-Asgn)` reduces the right-hand side first): it is the snapshot the
            // assignment puts its clear after.
            if is_var && vec == self.assign_target {
                self.build_snapshot_len = ops.len();
            }
            ops.push(self.cl(
                "OpFillKeyed",
                &[
                    Value::Var(vec),
                    Value::Var(out),
                    Value::Int(i32::from(kt)),
                    Value::Int(i32::from(kt)),
                    Value::Int(i32::from(u16::MAX)),
                ],
            ));
            if block {
                ops.push(Value::Var(vec));
                *val = v_block(ops, keyed_tp.clone(), "Vector");
            } else {
                *val = Value::Insert(ops);
            }
            return keyed_tp;
        }
        // Finalise vector element type (same as parse_vector post-loop)
        let already_checked = is_field || self.has_declared_collection_type(vec);
        let struct_tp = Type::Vector(Box::new(in_t.clone()), Deps::frame(parent_tp.depend()));
        if !is_field {
            self.vars
                .change_var_type(vec, &struct_tp, &self.data, &mut self.lexer);
            self.data.vector_def(&mut self.lexer, in_t);
        }
        if !already_checked {
            self.refuse_closure_carrying_collection(in_t);
        }
        let tp = Type::Vector(Box::new(in_t.clone()), Deps::frame(parent_tp.depend()));
        if self.first_pass {
            return tp;
        }
        // (I-Comp) A struct FIELD destination and a compound `+=` both read their target and
        // have no repoint to defer, so they take the other delivery: build into a buffer of
        // this comprehension's own and let the destination's assignment hand it over.  That
        // is exactly the route `map` takes below in `collections.rs`, which is why
        // `s.v = s.v.map(…)` and `a += a.map(…)` already answer correctly.  Pass-2 only —
        // the early return above means the two passes cannot disagree about the mint.
        if (is_field && (self.keyed_destination(vec, val) || self.chain_gives_to_a_call()))
            || self.comprehension_needs_own_buffer(
                vec,
                val,
                is_var,
                is_field,
                in_t,
                &[&fill, &create_iter, &for_next, &if_step, &body],
            )
        {
            let out_tp = Type::Vector(Box::new(in_t.clone()), Deps::none());
            let out = self.create_unique("vec", &out_tp);
            self.vars.defined(out);
            let out_elm = self.unique_elm_var(&out_tp, in_t, out);
            self.data.vector_def(&mut self.lexer, in_t);
            // Reset `val` so the build creates a fresh result vector instead of seeding it
            // with the destination — the same reset `parse_map` makes for the same reason.
            *val = Value::Null;
            return self.build_comprehension_code(
                out,
                &Value::Var(out),
                out_elm,
                in_t,
                &in_type,
                &var_tp,
                for_var,
                for_next,
                pre_var,
                vector_end,
                fill,
                create_iter,
                if_step,
                body,
                val,
                false,
                false,
                true,
                tp,
            );
        }
        let is_plain_local_target = !is_field && !matches!(val.unspan(), Value::Call(_, _));
        // (I-Comp) Both shortcuts below build THROUGH the destination, so neither can serve
        // a comprehension that reads it — `[for i in 0..a.len() { 5 }]` assigned to `a`
        // took the fill with a count read after the destination was already emptied.  The
        // general loop path below defers the repoint and answers these correctly; a
        // self-reading comprehension simply forgoes the optimisation.  Pass-2 only, so
        // skipping them cannot move the two passes apart.
        let self_read = self.comprehension_reads_target(
            vec,
            is_var,
            &[&fill, &create_iter, &for_next, &if_step, &body],
        );
        // O8.5 (loft#884): a comprehension whose body does not vary with the loop
        // variable IS a fill, so emit the repeat literal's one-template-plus-copy
        // instead of the per-element record protocol.  Tried before the unroll
        // below because a loop-invariant body would unroll to N copies of one
        // value — the same vector, built with N times the IR.
        //
        // Only where the vector being built is a PLAIN LOCAL — not a struct field,
        // not a captured collection, not an indexed element.  The container defect
        // that first forced this narrowing is fixed (`OpAppendCopy` was
        // handed the enclosing record rather than the field's own handle, so
        // `Pair { a: [0; 3], b: [0; 3] }` built `a` with seven elements and `b` with
        // one), and `new_record` now derives one container for all three append ops.
        //
        // A struct FIELD whose collection is a plain inline-element vector takes the fill
        // too — `Lay { best: [for _ in 0..n { 2.0 }], … }`, seven planes of a raster layer,
        // built one push at a time before this: the field's own handle is the container,
        // and `is_plain_vector` is the answer to the question that kept
        // the restriction — a KEYED collection, where "append n copies of one element" is
        // not n inserts because a hash or a sorted set dedups them, is not a `Parts::Vector`
        // and stays on the loop.  A captured or indexed target still does too, unmeasured.
        let plain_vector_field = is_field
            && crate::env_once!(std::env::var_os("LOFT_NO_FIELD_FILL").is_none())
            && matches!(val.unspan(), Value::Call(d, ps)
                if (*d as usize) < self.data.definitions.len()
                    && self.data.def(*d).name() == "OpGetField"
                    && ps.len() >= 3
                    && matches!(ps[2].unspan(), Value::Int(k)
                        if u16::try_from(*k).is_ok_and(|k| self.database.is_plain_vector(k))));
        if (is_plain_local_target || plain_vector_field)
            && !self_read
            && let Some(fill) =
                self.try_const_fill_comprehension(range_bounds.as_ref(), &body, &if_step)
        {
            // A FIELD keeps its struct as the parent: `new_record` reads a `Vector` parent as
            // "the destination is an element of a nested vector" and appends into the record
            // the field read projects from — `Pair { a: [0; 3] }` built through `Pair`, not
            // through `a`.
            let fill_parent = if is_field {
                parent_tp.clone()
            } else {
                Type::Vector(Box::new(in_t.clone()), Deps::frame(parent_tp.depend()))
            };
            let (tp, ls) = self.build_vector_list(
                val,
                &fill_parent,
                elm,
                vec,
                &fill,
                in_t,
                tp,
                is_var,
                is_field,
            );
            *val = if !is_var && !is_field {
                v_block(ls, tp.clone(), "Const fill comprehension")
            } else {
                Value::Insert(ls)
            };
            return tp;
        }
        // O8.5: try const-unrolling for [for i in A..B [if cond] { expr(i) }].
        // If the range bounds are const and the body folds for every i,
        // emit a pre-computed literal vector instead of a runtime loop.
        if matches!(in_t, Type::Integer(_))
            && !self_read
            && let Some(unrolled) = self.try_const_unroll_comprehension(
                for_var,
                range_bounds.as_ref(),
                &body,
                &if_step,
                in_t,
            )
        {
            // The same parent question as the fill above: a field's parent is its struct.
            let unroll_parent = if is_field {
                parent_tp.clone()
            } else {
                Type::Vector(Box::new(in_t.clone()), Deps::frame(parent_tp.depend()))
            };
            let (tp, ls) = self.build_vector_list(
                val,
                &unroll_parent,
                elm,
                vec,
                &unrolled,
                in_t,
                tp,
                is_var,
                is_field,
            );
            *val = if !is_var && !is_field {
                v_block(ls, tp.clone(), "Const comprehension")
            } else {
                Value::Insert(ls)
            };
            return tp;
        }
        // Second pass: build the append-in-loop bytecode.
        // For field assignments (vec == u16::MAX), pass the original field expression
        // so comprehension code can reference it instead of Value::Var(u16::MAX).
        let vec_expr = if vec == u16::MAX {
            val.clone()
        } else {
            Value::Var(vec)
        };
        let vector_end = if matches!(in_type, Type::Vector(_, _)) {
            Some((src_coll.clone(), iter_var))
        } else {
            let gvn = self.data.def_nr("OpGetVectorNullable");
            let vrn = self.data.def_nr("OpVectorRefNullable");
            super::collections::find_vec_coll(&for_next, gvn, vrn).map(|c| (c, iter_var))
        };
        self.build_comprehension_code(
            vec,
            &vec_expr,
            elm,
            in_t,
            &in_type,
            &var_tp,
            for_var,
            for_next,
            pre_var,
            vector_end,
            fill,
            create_iter,
            if_step,
            body,
            val,
            is_var,
            is_field,
            block,
            tp,
        )
    }

    /// `@C127`, `@FR-E-Uncomp-NN` — a comprehension's number that does not fit the element takes the
    /// element's default, or null where the element has one; it is never refused.  A `?? d` written
    /// in the body answers for the misfit instead, as in a list written out (`@FR-I-Narrow`).
    ///
    /// Answers the range of a number that may take the default, for the one advice its caller gives.
    fn fit_comprehension_item(
        &mut self,
        body: &mut Value,
        have: &Type,
        want: &Type,
    ) -> Option<crate::narrow::IntegerSpec> {
        if let (Type::Tuple(haves), Type::Tuple(wants)) = (have.base(), want.base()) {
            let mut told = None;
            for ((item, h), w) in Self::tuple_items(body)?.iter_mut().zip(haves).zip(wants) {
                told = self.fit_comprehension_item(item, h, w).or(told);
            }
            return told;
        }
        let spec = match want {
            Type::Integer(spec) => *spec,
            // An element with a `?` stores the null of a misfit by itself.
            Type::Optional(_) => return None,
            _ => return None,
        };
        // `@FR-I-Narrow-U32`: a `u32` takes any number, and nothing is said about it.
        if !Self::is_narrowing_int_store(have.base(), want)
            || self.int_value_fits(body, want)
            || self.range_guard_inside_discharge(body, want)
        {
            return None;
        }
        match body.unspan_mut() {
            // The number is the last expression of the body's block, or of the arm taken.
            Value::Block(bl) if bl.name != "ncc" => {
                return self.fit_comprehension_item(bl.operators.last_mut()?, have, want);
            }
            Value::If(_, then, els) => {
                let told = self.fit_comprehension_item(then, have, want);
                return self.fit_comprehension_item(els, have, want).or(told);
            }
            Value::Null | Value::Return(_) | Value::Break(_) | Value::Continue(_) => return None,
            _ => {}
        }
        if self.narrow_into_u32_with_default(body, want) {
            return None;
        }
        let (_, _, dflt) = self.guard_compound_range(body, want, false)?;
        (dflt != i64::MIN).then_some(spec)
    }

    /// The items of a tuple written as the last expression of `v`.
    fn tuple_items(v: &mut Value) -> Option<&mut Vec<Value>> {
        match v.unspan_mut() {
            Value::Tuple(items) => Some(items),
            Value::Block(bl) => bl.operators.last_mut().and_then(Self::tuple_items),
            _ => None,
        }
    }

    /// The tuple or list local a comprehension's body is (`[for t in g() { t }]`), where its items
    /// own a resource: the element takes them out of the local itself.  Evaluated into a slot
    /// first, the members were copied out of a view while the local kept them: the collection of a
    /// tuple was refused, and a list's items were released twice (`@FR-H-Move`, loft#3705).  `LOFT_NO_TUPLE_COLLECT_MOVE=1` answers none.
    /// Statements ahead of the item (`{ log(t); t }`) are handed back beside it, for a tail that
    /// is the loop's own item `for_var`: a local of the body ends with the body.
    fn collected_local(
        &self,
        body: &Value,
        in_t: &Type,
        for_var: u16,
    ) -> Option<(Option<Value>, u16)> {
        let Value::Block(b) = body.unspan() else {
            return None;
        };
        let (Value::Var(t), ahead) = b.operators.split_last().map(|(l, r)| (l.unspan(), r))? else {
            return None;
        };
        let bare = ahead.iter().all(|op| matches!(op.unspan(), Value::Line(_)));
        if self.first_pass
            || !(bare || *t == for_var)
            || *t >= self.vars.count()
            || self.vars.tp(*t).is_optional()
            || !matches!(self.vars.tp(*t).base(), Type::Tuple(_) | Type::Vector(..))
            || !self.data.type_owns_droppable_anywhere(in_t)
            || super::members::tuple_collect_move_off()
        {
            return None;
        }
        let ahead = (!bare).then(|| v_block(ahead.to_vec(), Type::Void, b.name));
        Some((ahead, *t))
    }

    /// The type of `_comp_N`, the slot a comprehension's body is evaluated into.
    ///
    /// `@FR-T-Record` — it holds a tuple for the step before its
    /// members are copied into `_elm_N`.  `text` members stay dep-free like `in_t`
    /// (`tuple_owns_text` is false on compiler temporaries), while store-backed members keep any
    /// frame borrow from `body_tp` so `tuple_owned_elem_frees` does not release a body work-ref or
    /// outer local at iteration end.
    fn comprehension_slot_type(in_t: &Type, body_tp: &Type) -> Type {
        match in_t {
            Type::Optional(inner) => Type::optional(Self::comprehension_slot_type(inner, body_tp)),
            Type::Tuple(in_elems) => match body_tp.base() {
                Type::Tuple(body_elems) if in_elems.len() == body_elems.len() => Type::Tuple(
                    in_elems
                        .iter()
                        .zip(body_elems.iter())
                        .map(|(ie, be)| match ie.base() {
                            Type::Tuple(_) => Self::comprehension_slot_type(ie, be),
                            Type::Text(_) => ie.clone(),
                            Type::Reference(_, d) if d.is_pointer_marker() => ie.clone(),
                            _ if !be.depend().is_empty() => ie.with_deps_of(be),
                            _ => ie.clone(),
                        })
                        .collect(),
                ),
                _ => in_t.clone(),
            },
            // `@FR-B-Copy` — a declared element type states no borrow, so the slot takes the one
            // its value has: read as an owner, it released the source's own element.
            // @FR-O-Proxy asks copy: a declared type with no deps takes the value's borrow.
            Type::Vector(..) | Type::Reference(..) | Type::Enum(_, true, _)
                if in_t.depend().is_empty() =>
            {
                in_t.with_deps_of(body_tp)
            }
            _ => in_t.clone(),
        }
    }

    /// `@FR-H-Drop` — does `init`, the steps before a comprehension's loop, bind the walked value
    /// to a local of the compiler's own ([`Self::name_loop_source`], [`Self::name_slice_source`])?
    /// Nothing reads that value once the walk is done, so the walk is a block of its own and the
    /// hooks run at its end, as a `for` statement's do.  `LOFT_NO_COMP_SOURCE_SCOPE=1` leaves the
    /// steps in the block around them.
    fn binds_walk_source(&self, init: &Value) -> bool {
        !crate::keys::comp_source_scope_off()
            && init.any_node(
                &mut |n| matches!(n, Value::Set(v, _) if self.vars.name(*v).contains("#source")),
            )
    }

    /// Build the second-pass bytecode for a `[for ... { body }]` vector comprehension.
    // parser helper threading IR-construction params alongside &mut self; no sensible grouping reduces the count
    #[allow(clippy::too_many_arguments)]
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn build_comprehension_code(
        &mut self,
        vec: u16,
        vec_expr: &Value,
        elm: u16,
        in_t: &Type,
        in_type: &Type,
        var_tp: &Type,
        for_var: u16,
        mut for_next: Value,
        pre_var: Option<u16>,
        // The SOURCE collection and its index variable, for length-based termination;
        // `None` when the source is not a vector.  The source EXPLICITLY, because
        // `vec_expr` is the DESTINATION being appended to: `map` builds a result vector
        // and hands that in, and taking ITS length would measure the thing that grows
        // each iteration.  Distinct from `pre_var` too, which is text's character index —
        // a text loop's `iter_var` is a byte POSITION and cannot answer "how many
        // elements so far".
        // Where the build reads its own destination it goes to the snapshot with the other parts:
        // left on the destination, the end was the length of the store just emptied (loft#3665).
        mut vector_end: Option<(Value, u16)>,
        mut fill: Value,
        mut create_iter: Value,
        mut if_step: Value,
        mut body: Value,
        val: &mut Value,
        is_var: bool,
        is_field: bool,
        block: bool,
        mut tp: Type,
    ) -> Type {
        // Per-iteration: OpNewRecord / set_field / OpFinishRecord pattern.
        let ed_nr = self.data.type_def_nr(in_t);
        // Use the SAME element-type `known` as the proven
        // `vv += [inner]` path (`new_record`), not `vector(def(ed_nr).known_type)`
        // which over-wraps one level for a nested element — making `record_new`
        // stride the outer slot by the 4-byte handle while the read strides by 8
        // (off-by-one).  `vector_of(in_t)` gives the element type; for a sub-4
        // inner (boolean) pass the outer vector type so the handle strides by 4.
        let elem_known = self.vector_of(in_t);
        let known = Value::Int(i32::from(if elem_known == u16::MAX {
            0
        } else if matches!(in_t.base(), Type::Vector(_, _))
            && self.database.size(self.database.content(elem_known)) < 4
        {
            self.database.vector(elem_known)
        } else {
            elem_known
        }));
        let fld = Value::Int(i32::from(u16::MAX));
        // The per-iteration yield slot.  When the body is a bare variable that is itself a
        // BORROW, this slot holds that borrow and must say so: a variable bound to a borrow
        // is a borrow, and one created with a bare element type carries no deps, so scope
        // handling reads it as an OWNER and emits `OpFreeRef` at the end of every iteration.
        //
        // `filter` is where that bites, because its body IS the loop element
        // (`body = Value::Var(for_var)` — the identity yield that makes it a filter rather
        // than a map): each kept element freed the SOURCE's record.  Silent on a scalar
        // element, whose copy is the value itself, and visible on a `vector<vector<T>>`,
        // where a later loop over the same source then yielded nothing at all — on both
        // backends.  `map` was never affected: its body is a call, whose result this slot
        // really does own.
        //
        // Narrowed to a bare `Var` on purpose: that is the only shape where the slot is an
        // ALIAS rather than a fresh value, so it is exactly the case where the free is wrong.
        //
        // The slot holds the body's VALUE: `S?` where the element stores the tagged form of it
        // (`@FR-L-Null-Tag`), unless the body hands on such an element as it is stored
        // (`filter`'s item, `[for e in q { e }]`).
        let stored = match body.unspan() {
            Value::Var(v) if *v != u16::MAX => self.data.is_nullable_wrapper(self.vars.tp(*v)),
            Value::Block(bl) => self
                .data
                .is_nullable_wrapper(&bl.result.clone().unrewritten()),
            _ => false,
        };
        let slot_tp = if stored {
            in_t.clone()
        } else {
            self.element_value_type(in_t)
        };
        let comp_tp = match body.unspan() {
            Value::Var(v) if *v != u16::MAX && !self.vars.tp(*v).depend().is_empty() => {
                slot_tp.depending(*v)
            }
            Value::Block(bl) => {
                let raw = bl.result.clone().unrewritten();
                if slot_tp == *in_t {
                    Self::comprehension_slot_type(&slot_tp, &raw)
                } else {
                    slot_tp.with_deps_of(&raw)
                }
            }
            _ => slot_tp,
        };
        let comp_var = self.create_unique("comp", &comp_tp);
        // `@FR-H-Move` — as for a literal no context typed: a comprehension read as a value
        // (`len([for …])`, a `for` source, a branch's arm) minted its element before the body.
        self.type_placeholder_element(elm, in_t);
        // Coroutine comprehensions `[for v in gen() { … }]` had NO
        // termination check in the loop body (the `!matches!(Iterator)`
        // guard below skipped it entirely), so they ran forever appending
        // to the result vector until the underlying store overflowed its
        // 2 GiB word limit (`src/store.rs:643`).  Mirror the fix in
        // `collections.rs::iter_for`: when iterating a coroutine, emit
        // `OpCoroutineExhausted(__gen_N)` as the loop's break condition.
        // The generator var is the first arg of `OpCoroutineNext` inside
        // `for_next` (`Set(for_var, OpCoroutineNext(__gen_N, value_size))`).
        //
        // Peeled at all three levels, per `Value::unspan`'s rule for a site that
        // discriminates on specific variants: a `Span` around any of them hides the shape,
        // the generator var is not found, and the loop silently loses the break — which is
        // the unbounded append above.
        let coroutine_gen_var = if matches!(in_type.base(), Type::Iterator(..))
            && let Value::Set(_, rhs) = for_next.unspan()
            && let Value::Call(_, next_args) = rhs.unspan()
            && let Some(Value::Var(v)) = next_args.first().map(Value::unspan)
        {
            *v
        } else {
            u16::MAX
        };
        // (I-Comp) A comprehension that READS its own destination cannot be built through
        // that destination.  The fresh store `create_vector` splices in for a `=` repoints
        // the variable BEFORE the loop, so the range bound, the source and the body all
        // read the empty result being built instead of the value they named — silently, and
        // on both backends.  Take that store's ops here instead and hold back the ONE op
        // that repoints the destination, so the loop appends through the store's own handle
        // while every read still resolves through the destination's previous store.
        //
        // Split out of `vector_db` rather than rebuilt, so the argument, keyed and rebind
        // guards — and the rebind pre-free — stay in their one home.  An empty answer means
        // there is no fresh store at this site, and nothing to defer.
        let deferred = if self.comprehension_reads_target(
            vec,
            is_var,
            &[&fill, &create_iter, &for_next, &if_step, &body],
        ) {
            let mut ops = self.vector_db(in_t, vec);
            ops.iter()
                .position(|o| matches!(o.unspan(), Value::Set(s, _) if *s == vec))
                .map(|at| {
                    let Value::Set(_, handle) = ops.remove(at).unspan().clone() else {
                        unreachable!("position matched a Set")
                    };
                    // Snapshot what the destination holds NOW, into a store of its own,
                    // and point every READ at the snapshot.  `OpDatabase` reuses the slot's
                    // current store (`clear` + `claim`), so on a second execution of this
                    // site the buffer store IS the one the destination was left pointing
                    // at — clearing it would empty the value the loop is about to read.
                    // The snapshot is taken before that clear, which is what makes the
                    // idiom survive a surrounding loop.  Same cure, same reason, as the
                    // trailing self-reference `v = a + v` in `create_vector`; one home with
                    // the literal's snapshot (`snapshot_read_destination`).
                    let mut snap = Vec::new();
                    let mut parts = vec![
                        &mut fill,
                        &mut create_iter,
                        &mut for_next,
                        &mut if_step,
                        &mut body,
                    ];
                    parts.extend(vector_end.as_mut().map(|(src, _)| src));
                    if let Some(snapshot) = self.snapshot_read_destination(
                        vec,
                        &Value::Var(vec),
                        is_var,
                        false,
                        in_t,
                        &mut parts,
                        false,
                    ) {
                        snap.extend(snapshot);
                    }
                    snap.extend(ops);
                    (snap, *handle)
                })
        } else {
            None
        };
        // (I-Comp) for a destination that KEEPS its store: a non-rebind argument — the NRVO
        // return buffer a local tail-returned is renamed onto — has no fresh store to defer,
        // and `create_vector` empties it in place before the build.  The loop's reads then go
        // to a snapshot taken before that clear: its ops lead the build and their count is
        // `build_snapshot_len`, after which `create_vector` puts the clear, as it does for a
        // literal's snapshot.
        let mut in_place_snapshot: Vec<Value> = Vec::new();
        if deferred.is_none()
            && !self.first_pass
            && vec != u16::MAX
            && self.vars.is_argument(vec)
            && self.comprehension_reads_target(
                vec,
                is_var,
                &[&fill, &create_iter, &for_next, &if_step, &body],
            )
        {
            let mut parts = vec![
                &mut fill,
                &mut create_iter,
                &mut for_next,
                &mut if_step,
                &mut body,
            ];
            parts.extend(vector_end.as_mut().map(|(src, _)| src));
            if let Some(snapshot) = self.snapshot_read_destination(
                vec,
                &Value::Var(vec),
                is_var,
                false,
                in_t,
                &mut parts,
                false,
            ) {
                in_place_snapshot = snapshot;
            }
        }
        // `@FR-I-Map`, `@FR-I-Filter`, `@FR-I-Comp`, `@FR-O-Detach` — a block-valued build
        // (`vals = s.map(|e| e.v + vals[0])`, `vals = vals.map(…)`) allocates ONE per-site
        // `__vdb` at the head of its block (`if block` below).  On the second pass of an
        // enclosing loop, `vals` still points at that `__vdb` store, so `OpDatabase(__vdb)`
        // clears it before `fill` / `body` reads `vals`.  Snapshot `vals` ahead of `vector_db`
        // and redirect every read of `vals` in the parts onto the snapshot.
        let mut block_self_snapshot: Vec<Value> = Vec::new();
        if block
            && !self.first_pass
            && self.assign_target != u16::MAX
            && self.assign_replaces
            && self.assign_target < self.vars.count()
            && let Type::Vector(target_elem, _) = self.vars.tp(self.assign_target).base().clone()
        {
            let target = self.assign_target;
            let mut parts = vec![
                &mut fill,
                &mut create_iter,
                &mut for_next,
                &mut if_step,
                &mut body,
            ];
            parts.extend(vector_end.as_mut().map(|(src, _)| src));
            if let Some(snapshot) = self.snapshot_read_destination(
                target,
                &Value::Var(target),
                true,
                false,
                &target_elem,
                &mut parts,
                false,
            ) {
                block_self_snapshot = snapshot;
            }
        }
        // The container the loop appends through: the deferred store's own handle, or the
        // destination itself when nothing reads it back.
        let vec_expr = &match &deferred {
            Some((_, handle)) => handle.clone(),
            None => vec_expr.clone(),
        };
        let step_var = match for_next.unspan() {
            Value::Set(sv, _) => *sv,
            _ => for_var,
        };
        let is_slice_walk = matches!(for_next.unspan(), Value::Set(_, rhs)
            if matches!(rhs.unspan(), Value::Block(bl) if bl.name == "Vector Index"));
        // Only a walk whose step goes backwards (`rev(v)`, its `rev step`) can pass the start.
        let reversible =
            for_next.any_node(&mut |n| matches!(n, Value::Block(bl) if bl.name == "rev step"));
        let mut lp = vec![for_next];
        if matches!(in_type.base(), Type::Text(_))
            && let Some(idx) = pre_var
        {
            // loft#755 — a comprehension / par materialisation over text
            // terminates on the POSITION, never on the character read: a NUL
            // the text really holds is `character`'s null.  Same fact, same
            // home as the plain `for c in s` loop.
            let tcn = self.data.def_nr("OpTextCharacterNullable");
            let coll = super::collections::find_text_coll(lp.first().unwrap_or(&Value::Null), tcn)
                .unwrap_or_else(|| create_iter.clone());
            for step in self.text_loop_break(&coll, idx) {
                lp.push(step);
            }
        } else if let Some((src, index_var)) = vector_end
            && (matches!(in_type.base(), Type::Vector(_, _)) || is_slice_walk)
        {
            // `@FR-I-Done` — a VECTOR ends on its LENGTH, never on the element's value.
            // The same rule the `for` STATEMENT already uses, and for the same reason:
            // a null the vector really holds shares the out-of-bounds sentinel, and a
            // `value struct` element is deep-copied into a fresh record on bind (@PLN101),
            // so the bound local is never null and a null test can never fire at all.
            // `map`, `filter` and the comprehension all route their break through here; only a
            // walk whose step goes backwards (`rev(v)`, its `rev step`) can pass the start.
            for step in self.vector_loop_break(&src, index_var, reversible) {
                lp.push(step);
            }
        } else if !matches!(in_type.base(), Type::Iterator(..)) {
            // `item_absent`, the loop's end test the statement `for` asks too: a truthiness
            // test ended a custom iterator's `boolean` walk at its first `false` and a vector
            // walk before its first item (loft#2415, the loft#1310 shape).
            let test_for = self.item_absent(step_var, var_tp);
            lp.push(v_if(
                test_for,
                v_block(vec![Value::Break(0)], Type::Void, "break"),
                Value::Null,
            ));
        } else if coroutine_gen_var != u16::MAX {
            let test_exhausted = self.cl("OpCoroutineExhausted", &[Value::Var(coroutine_gen_var)]);
            lp.push(v_if(
                test_exhausted,
                v_block(vec![Value::Break(0)], Type::Void, "break"),
                Value::Null,
            ));
        }
        if step_var != for_var {
            lp.push(v_set(for_var, Value::Var(step_var)));
        }
        Self::push_filter_step(&mut lp, if_step);
        // A body that is one call (`[for a in xs { f(a) }]`) is bound as that call, so the slot
        // takes the single bind's lowering — the dep strip and the copy-or-adopt that make it
        // own the answer and release it after the element copy, as `v += [f(a)]`'s temp does.
        // Wrapped in its braces' block, the slot inherited the call's declared borrow and freed
        // nothing, so an answer the callee MINTED on one of its paths leaked per element
        // (`@FR-F-Ret`, `@FR-O-Complete`).  A heap RECORD element only: a
        // scalar or a collection slot has no copy-or-adopt to reach.
        // A line marker (`Value::Line`, written where the body starts a new source line) is no
        // operator: `{ [7] f(a) }` is the same one call.  Counted as one, a body written inside a
        // function spanning several lines kept its block and leaked as above (the self-hosted
        // elaborator's `with_deps` on a tuple type).  `LOFT_NO_COMP_LINE_PEEL=1` counts it.
        let peel_lines = !crate::env_once!(std::env::var_os("LOFT_NO_COMP_LINE_PEEL").is_some());
        let body = match body.unspan() {
            Value::Block(bl)
                if matches!(in_t.base(), Type::Reference(_, _) | Type::Enum(_, true, _)) =>
            {
                let mut ops = bl
                    .operators
                    .iter()
                    .filter(|op| !(peel_lines && matches!(op.unspan(), Value::Line(_))));
                match (ops.next(), ops.next()) {
                    (Some(op), None) if matches!(op.unspan(), Value::Call(_, _)) => op.clone(),
                    _ => body,
                }
            }
            _ => body,
        };
        let body_captures = !self.first_pass
            && matches!(in_t.base(), Type::Function(..))
            && self.fn_ref_source_captures(&body);
        let handed = self
            .collected_local(&body, in_t, for_var)
            .map(|(ahead, v)| {
                lp.extend(ahead);
                v
            });
        let comp_var = handed.unwrap_or(comp_var);
        if handed.is_none() {
            lp.push(v_set(comp_var, body));
        }
        if let Some(kt) = self.link_word_elem_kt(in_t) {
            // `@C182` — a link word is filled as the append fills one: an absent slot, then the
            // value through its field place.
            let (push, field) = self.link_word_push(vec_expr, kt);
            lp.push(push);
            lp.push(self.out_of_line_set(field, kt, &Value::Var(comp_var)));
        } else {
            lp.push(v_set(
                elm,
                self.cl(
                    "OpNewRecord",
                    &[vec_expr.clone(), known.clone(), fld.clone()],
                ),
            ));
            // A NESTED comprehension's body is a vector (a 12-byte
            // DbRef handle).  The scalar `set_field(usize::MAX)` path emits `OpSetInt4`
            // (4 of 12 bytes) → eval-stack skew → garbage rec-id into the locked
            // CONST_STORE.  Deep-copy the inner record instead.  Scalar elements keep
            // `set_field`.  @FR-N-Shape: the shape is asked of the peeled element, so a
            // `vector<vector<T>?>` body takes this arm too — asked of `Optional(Vector)` it fell
            // to `set_field`, which stored the DbRef as a 4-byte int.
            if let (Type::Vector(_, _), nullable) = in_t.peel_optional() {
                lp.push(self.cl(
                    "OpSetInt4",
                    &[Value::Var(elm), Value::Int(0), Value::Int(0)],
                ));
                // The ELEMENT type of the outer vector — one derivation, shared with
                // the `+=` append and the slice.  Deriving it as
                // `vector(db_type(inner))` re-entered `db_type`'s scalar arm, which
                // sizes a narrow int as if it were nullable (`u8` -> 2, `u16` -> 4 ->
                // plain `integer`) and so named a DIFFERENT row than the one the
                // element was written into (loft#624 nested).
                let type_nr = Value::Int(i32::from(
                    self.data
                        .vector_element_type(in_t, &mut self.database)
                        .unwrap_or(u16::MAX),
                ));
                let copy = self.cl(
                    "OpCopyRecord",
                    &[Value::Var(comp_var), Value::Var(elm), type_nr],
                );
                if nullable {
                    // A null body leaves the element ABSENT (`DbRef::ABSENT_REC`, what the
                    // literal and `v[i] = null` write), not the empty vector the zeroed handle is.
                    #[allow(clippy::cast_possible_wrap)]
                    let absent = Value::Int(crate::keys::DbRef::ABSENT_REC as i32);
                    let is_null = self.cl("OpVectorIsNull", &[Value::Var(comp_var)]);
                    let mark = self.cl("OpSetInt4", &[Value::Var(elm), Value::Int(0), absent]);
                    lp.push(v_if(is_null, mark, copy));
                } else {
                    lp.push(copy);
                }
            } else if self.is_type_var_element(in_t) {
                // @FR-G-Mono — a TYPE VARIABLE's element is written in the shape the append
                // `v += [x]` writes it, which each monomorph re-lowers at its concrete element
                // (`rewrite_vector_write_triplets`); `set_field` below wraps the destination in a
                // field read the rewrite does not match.  So `filter(v, f)` and `map(v, f)` inside a
                // generic kept a RECORD copy per element at every scalar instance: the interpreter
                // panicked ("DbRef store_nr … out of range", `text`: SIGSEGV) and `--native` did
                // not compile.  The slice materialisation had the same fault.
                let row = i32::from(self.data.def(ed_nr).known_type())
                    | i32::from(crate::keys::COPY_FRESH_DEST);
                lp.push(self.cl(
                    "OpCopyRecord",
                    &[Value::Var(comp_var), Value::Var(elm), Value::Int(row)],
                ));
            } else if !stored
                && let Type::Enum(syn, true, _) = in_t.base()
                && self.data.is_nullable_wrapper(in_t)
            {
                lp.push(self.nullable_slot_write_from(*syn, &Value::Var(elm), comp_var, true));
            } else if let Some(op) = self.narrow_elm_set(in_t, elm, &Value::Var(comp_var)) {
                // A NARROW element gets the store op for its own width (`@FR-H-Stride`) — the third site
                // `narrow_elm_set` exists for, beside the `+=` append and the slice.
                // `set_field` below dispatches on the element DEF, and a narrow integer is
                // an ALIAS of `integer`, so it picked the wide 8-byte `OpSetInt` for a
                // 4-byte slot: every element overwrote the next, and past the initial
                // allocation the write reached the vector's own bookkeeping and
                // `vector_add` stopped terminating. `[for i in 0..13 { i as i32 }]` hung
                // while 12 returned instantly, and the `+=` loop — already routed here —
                // was fine at any size.
                lp.push(op);
            } else if matches!(in_t.base(), Type::Function(..)) {
                if body_captures {
                    self.refuse_capturing_closure_in_collection();
                } else {
                    let (at, pos) = (Value::Var(elm), Value::Int(0));
                    lp.push(self.fn_element_put(at, pos, &Value::Var(comp_var), in_t));
                }
            } else {
                // The element was minted just above: a record copy into it has no previous value
                // to release (`COPY_FRESH_DEST`) — its bytes are not zero by any promise.
                let mut write = vec![self.set_field(
                    ed_nr,
                    usize::MAX,
                    0,
                    Value::Var(elm),
                    Value::Var(comp_var),
                )];
                self.mark_copies_fresh(&mut write);
                lp.extend(write);
            }
            lp.push(self.cl(
                "OpFinishRecord",
                &[vec_expr.clone(), Value::Var(elm), known, fld],
            ));
            // @PLN157 § V-m — the comprehension's per-element triple fuses exactly as
            // `new_record`'s does; `fld` is `u16::MAX` here, so `vec_expr` IS the vector.
            if !self.first_pass
                && crate::keys::fused_append_enabled()
                && !self.keyed_local_kind(vec)
            {
                self.fuse_scalar_append(&mut lp, elm, vec_expr);
            }
        }
        // A keyed source's snapshot (`keyed_snapshot`) is released as soon as the walk ends,
        // as a `for` statement's epilogue releases it: a comprehension evaluated once per
        // round of an enclosing loop builds one per round.
        // A combinator's fill holds its callback beside the snapshot (`map`/`filter`, loft#2658).
        let snapshot = match fill.unspan() {
            Value::Set(s, _) if self.vars.label(*s).contains("hash_scratch") => Some(*s),
            Value::Insert(ops) => ops.iter().find_map(|op| match op.unspan() {
                Value::Set(s, _) if self.vars.label(*s).contains("hash_scratch") => Some(*s),
                _ => None,
            }),
            _ => None,
        };
        let own_source = self.binds_walk_source(&fill) || self.binds_walk_source(&create_iter);
        let mut for_steps: Vec<Value> = Vec::new();
        if fill != Value::Null {
            for_steps.push(fill);
        }
        if let Some(idx_var) = pre_var {
            for_steps.push(v_set(idx_var, Value::Int(0)));
        }
        for_steps.extend(super::collections::iter_init_steps(create_iter));
        for_steps.push(v_loop(lp, "For comprehension"));
        if let Some(s) = snapshot {
            for_steps.extend(self.release_scratch(s));
        }
        if own_source {
            for_steps = vec![v_block(for_steps, Type::Void, "block")];
        }
        let mut ls: Vec<Value> = Vec::new();
        if block {
            ls.extend(block_self_snapshot);
            ls.extend(self.vector_db(in_t, vec));
            // After vector_db, vec's type carries the db dependency.  Propagate that
            // into tp so that (a) the block's result type keeps the db alive until the
            // block exits, and (b) the caller receives the correct Vector<T,[db]> type,
            // preventing scopes from emitting a redundant OpFreeRef for the result variable.
            if let Type::Vector(elem, _) = tp.base() {
                tp = Type::Vector(elem.clone(), Deps::frame(self.vars.tp(vec).depend()));
            }
        }
        ls.extend(for_steps);
        if let Some((alloc, handle)) = deferred {
            // Allocate and zero the store first, run the loop, and only THEN point the
            // destination at what the loop built.  The ordering is the whole fix.
            for (i, op) in alloc.into_iter().enumerate() {
                ls.insert(i, op);
            }
            ls.push(v_set(vec, handle));
        } else if self.vector_needs_db(vec, in_t, is_var) {
            let db = self.insert_new(vec, elm, in_t, &mut ls);
            self.vars.depend(vec, db);
        } else if !is_field && !is_var && *val != Value::Null && !self.built_beside(val, vec, &ls) {
            ls.insert(0, v_set(vec, val.clone()));
        }
        if !is_var && !is_field {
            ls.push(Value::Var(vec));
        }
        if !in_place_snapshot.is_empty() {
            self.build_snapshot_len = in_place_snapshot.len();
            for (i, op) in in_place_snapshot.into_iter().enumerate() {
                ls.insert(i, op);
            }
        }
        *val = if block || (!is_var && !is_field) {
            v_block(ls, tp.clone(), "Vector comprehension")
        } else {
            Value::Insert(ls)
        };
        tp
    }

    /**
    Fill a structure (vector) with values. This can be done in different situations:
    - On a new variable, this creates a variable pointing to a structure with the vector.
    - As a stand-alone expression, this creates a new structure of type vector.
    - On an existing variable, this fills (or replaces) the vector with more elements.
    - On a field inside a structure, this fills any data structure with more elements.
    */
    // <vector> ::= '[' <expr> [ ';' <size-expr>]{ ',' <expr> [ ';' <size-expr> } ']'
    pub(crate) fn parse_vector(
        &mut self,
        var_tp: &Type,
        val: &mut Value,
        parent_tp: &Type,
    ) -> Type {
        self.state_route("parse_vector");
        // A vector literal is one level of depth (`crate::limits`): its elements are parsed
        // without passing through `expression`, so a literal nested in a literal counts here
        // (loft#1962 — 1000 nested levels overflowed the parser's stack).
        if !self.enter_depth() {
            // The caller read the `[`; the refusal read up to the `]`, which this literal owns.
            self.lexer.has_token("]");
            return Type::Unknown(0);
        }
        let around = self.stands_in(IN_ITEMS);
        let t = self.parse_vector_inner(var_tp, val, parent_tp);
        self.stands_again(around);
        self.leave_depth();
        t
    }

    /// `@FR-N-List` — whether the items `res` are all `null` and nothing gives the element a type
    /// (`in_t`), so the join over them has none; the second pass says so.  A local whose element
    /// type a later append gave it is one of them: the list would hold that type's own value for
    /// each `null`, where the rule asks for `T?`.  An item is also a `null` here where its own
    /// error left it no type, and that error is then the one report.
    fn untyped_nulls(&mut self, vec: u16, is_var: bool, in_t: &Type, res: &[Value]) -> bool {
        let inferred = is_var && !self.has_declared_collection_type(vec);
        let key = (self.context, self.lexer.at());
        let typed_later = !self.first_pass
            && self.null_lists.contains(&key)
            && res.iter().all(|r| Self::written_null(&self.data, r));
        if *in_t != Type::Null && !typed_later {
            return false;
        }
        if self.first_pass {
            if inferred {
                self.null_lists.insert(key);
            }
        } else if self.lexer.diagnostics().level() < Level::Error {
            diagnostic!(
                self.lexer,
                Level::Error,
                "a list of only `null` has no element type — write the type where it goes, \
                 as in `x: vector<integer?> = [null]`"
            );
        }
        true
    }

    /// An empty `[]` where a value of `want` is asked.  It has no element to be typed by, so only a
    /// place that holds a collection says what it is; any other place is the program's error.  Taken
    /// silently it wrote 0 into a number and handed a function a reference for one.  A type the first
    /// pass does not know, a type variable and a bare standard-library collection are left open.
    pub(crate) fn refuses_empty_vector(&mut self, want: &Type) -> bool {
        let mut base = want.base();
        while let Type::RefVar(inner) | Type::Rewritten(inner) = base {
            base = inner.base();
        }
        let settled = match base {
            Type::Text(_) | Type::Tuple(_) | Type::Function(..) => true,
            Type::Enum(nr, _, _) => {
                let name = &self.data.def(*nr).name;
                name != "enumerate" && (!name.starts_with("__") || name.starts_with("__nullable<"))
            }
            Type::Reference(nr, _) => {
                let def = self.data.def(*nr);
                def.def_type == DefType::EnumValue
                    || (def.def_type == DefType::Struct
                        && def.source != crate::data::STD_SOURCE
                        && (!def.name.starts_with("__") || def.name.starts_with("__tuple<")))
            }
            Type::Integer(..) | Type::Float | Type::Single | Type::Boolean | Type::Character => {
                true
            }
            _ => false,
        };
        if !settled || self.first_pass || self.data.mentions_type_var(want) {
            return false;
        }
        let shown = want.source_name(&self.data);
        diagnostic!(
            self.lexer,
            Level::Error,
            "an empty vector `[]` is not a value of type {shown}"
        );
        true
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the literal's every shape (empty, keyed, comprehension, repeat, the walk offer) meets here"
    )]
    fn parse_vector_inner(&mut self, var_tp: &Type, val: &mut Value, parent_tp: &Type) -> Type {
        let open = self.open_literal.take();
        if self.lexer.peek_token("]") {
            self.settle_vector_literal(&[]); // `[]` fits a `vector<Handle>`
            if self.refuses_empty_vector(var_tp) {
                self.lexer.has_token("]");
                *val = Value::Null;
                return Type::Unknown(0);
            }
        }
        // `(E-Asgn)` — a KEYED field of an OPEN instance (`Parser::TV_FIELD`, deferred to each
        // monomorph) is no place to build into: the literal builds apart, as a standalone one
        // does, and each instance writes it into the field (`lower_open_field_set`).  Read as
        // a destination, the literal seeded its work buffer from the field, and the buffer's
        // re-initialisation then cleared the record's own store (@PLN236 P4-D16).  A vector
        // field keeps the seed: its `+=` builds into the field through it.
        if is_keyed(var_tp) && Self::open_field_place(val).is_some() {
            *val = Value::Null;
        }
        // Nor is a whole tuple the place of a list in the tuple written to it (`v[0] = ([9], 2)`).
        if matches!(val.unspan(), Value::Tuple(_))
            || matches!(val.unspan(), Value::Block(bl)
                if bl.name == "tuple_unbox" || bl.name == Self::TV_TUPLE_READ)
        {
            *val = Value::Null;
        }
        let mut assign_tp = var_tp.content();
        // @PLN25 E2 — a KEYED collection's `content()` yields `Reference(__nullable<S>)`
        // (Hash/Sorted/Index wrap the content def in a Reference), but literal-element
        // construction needs the inline `Enum(.., true)` form so each `S{…}` builds the
        // `Some` variant (a vector's `content()` already yields `Enum(.., true)` directly,
        // which is why `vector<S>` fields work but keyed fields hit "cannot store S in
        // vector<__nullable<S>>").  Normalize so `hash<S[k]> += [S{…}]` and keyed-field
        // initialisers take the same Some-construction path as a vector.  Inert gate-off
        // (no content def is ever a `__nullable<` enum).
        if let Type::Reference(d, dep) = &assign_tp
            && self.data.def(*d).name.starts_with("__nullable<")
        {
            assign_tp = Type::Enum(*d, true, dep.clone());
        }
        // `@FR-N-List` — an element nothing declares takes its type from the items, all of them:
        // `[S { … }]` is a `vector<S>`, and one item that may be absent makes it a `vector<S?>`
        // (`parse_item`).
        // `declared` is true when the element type comes from a typed
        // target (typed local / struct field), false when it is inferred from
        // an untyped literal.  A declared element type must NOT be silently
        // promoted to a wider type by `parse_item` (that changes the element
        // storage width and loses data); require an explicit `as` cast.
        // loft#944 — and NOT declared when it carries an unresolved member.  `declared`
        // means "the author wrote this element type, so do not silently widen it", and a
        // pass-1 type holding a forward-referenced member is not something the author
        // wrote — it is the parser's placeholder for it.  Treating it as declared made
        // pass 2 refuse its own resolved literal: "cannot store (integer, Q) elements in a
        // vector<(integer, unknown)>".  `is_unknown()` alone sees only the bare and
        // vector-wrapped forms.
        let declared = declared_element(&assign_tp);
        let is_field = self.is_field(val);
        let is_var = matches!(val, Value::Var(_));
        // Empty `[]`.  A new variable / struct field keeps the lightweight
        // placeholder (its store is zero-initialised elsewhere), as does an
        // UNTYPED standalone `[]` (no element-type hint to size a store).  But a
        // TYPED standalone `[]` — e.g. `return []` with the function's return
        // type threaded in — falls through to the normal construction
        // path so it materialises a REAL empty vector store; the placeholder
        // (`Insert([Null])`) otherwise lowers to `()`, a garbage handle.
        if self.lexer.peek_token("]") {
            if is_var {
                self.lexer.has_token("]");
                *val = Value::Insert(vec![]);
                return Type::Rewritten(Box::new(var_tp.clone()));
            }
            if is_field {
                // The field is already zero-initialized by OpDatabase; nothing to
                // emit.  Wrapping the OpGetField result in Value::Insert would
                // leave a dangling 12-byte DbRef on the expression stack.
                self.lexer.has_token("]");
                *val = Value::Insert(vec![]);
                return var_tp.clone();
            }
            if assign_tp.is_unknown() {
                self.lexer.has_token("]");
                *val = Value::Insert(vec![val.clone()]);
                return var_tp.clone();
            }
            // Typed standalone empty — fall through; `]` is consumed by the
            // `self.lexer.token("]")` at the end of the construction path.
        }
        let block = !is_field && !matches!(val, Value::Var(_));
        let vec = if is_field {
            u16::MAX
        } else if let Value::Var(nr) = val {
            *nr
        } else if is_keyed(var_tp) {
            // loft#703 — a keyed literal in VALUE position (`fn mk() -> hash<K[k]> { […] }`,
            // `f([K { … }])`) has no destination variable to build through, so give it one
            // of its own AT THE KEYED TYPE.  A `vector<K>` temp here is what made every
            // such position report "expected hash<K[k]>, got vector<K>".
            //
            // Minted as a FUNCTION-scoped work-ref in its own `__kvb_N` namespace: the
            // store is this accumulator's own (a keyed collection has no wrapper record
            // to hold it), so whoever owns the variable owns the store, and the
            // function-exit sweep is what frees it — a block-local temp left an argument
            // literal (`f([K { … }])`) leaking.  See `Function::work_kvb` for why
            // neither of the existing namespaces will do.
            //
            // WITHOUT the destination's deps, because they are the destination's and not
            // this accumulator's: the store is minted here.  A `??` default whose SUBJECT
            // is a borrowed field (`b.c ?? []`) reaches here with `var_tp` naming `b`, and
            // that dep is what the exit sweep reads as *"someone else owns this"* — so it
            // freed nothing and the literal leaked one store per evaluation, unbounded in
            // a loop.  The `vector` twin three lines below has always minted dep-free.
            let kvb_tp = var_tp.without_deps();
            self.vars.work_keyed(&kvb_tp, &mut self.lexer)
        } else {
            self.create_unique(
                "vec",
                &Type::Vector(Box::new(assign_tp.clone()), Deps::frame(parent_tp.depend())),
            )
        };
        let mut in_t = assign_tp.clone();
        let mut res = Vec::new();
        let elm = self.unique_elm_var(parent_tp, &assign_tp, vec);
        if is_field {
            // elm is a reference INTO an existing field's store — the owning struct's
            // variable already emits FreeRef at scope exit.  Suppress FreeRef for elm
            // to prevent a double-free.
            self.vars.set_skip_free(elm);
        }
        // A typed standalone empty `[]` (the fall-through above) has no
        // items and no `for` comprehension — skip straight to the empty build.
        if !self.lexer.peek_token("]") {
            // Handle [for n in range [if cond] { body }] vector comprehension
            if self.lexer.peek_token("for") {
                self.lexer.has_token("for");
                self.open_literal = open;
                let tp = self
                    .parse_vector_for(vec, elm, &mut in_t, val, is_var, is_field, block, parent_tp);
                if self.lexer.peek_token(",") {
                    self.refuse_mixed_comprehension();
                }
                self.lexer.token("]");
                if let Some(f) = self.comprehension_fact.take() {
                    self.produced = Some(f);
                }
                return tp;
            }
            if let Some(early) =
                self.collect_vector_items(elm, &mut in_t, declared, open.as_ref(), &mut res)
            {
                return early;
            }
        }
        self.type_placeholder_element(elm, &in_t);
        // convert parts to the common type
        if self.untyped_nulls(vec, is_var, &in_t, &res) {
            self.lexer.token("]");
            if self.first_pass {
                return Type::Null;
            }
            *val = Value::Insert(Vec::new());
            return Type::Unknown(0);
        }
        // loft#703 — a KEYED destination keeps its own type.  The elements are added
        // THROUGH it: `new_record` reads the local's type to pick `hash::add` /
        // `sorted_new` / `btree::add`, which is how `h += [K { … }]` already builds one.
        // Retyping it to `vector<K>` here is what made `h: hash<K[k]> = [K { … }]`
        // report a type change, so loft had no way to write a non-empty keyed
        // collection as a VALUE at all — only through a keyed destination that already
        // existed (a struct-literal field, or a `+=` onto a built collection).
        let keyed_dest = self.keyed_local(vec);
        // The INFERRED half of loft#923's refusal: this literal's element type was never
        // written, so the declaration chokepoint in `definitions.rs` never saw it.  A keyed
        // destination is a different construct — `h = [K { … }]` builds THROUGH `h`
        // (loft#703) and its elements are `K`, not collections — so it is excluded here the
        // same way it is below.
        if !keyed_dest && self.refuse_keyed_vector_element(&in_t) {
            self.lexer.token("]");
            *val = Value::Insert(Vec::new());
            return Type::Unknown(0);
        }
        let already_checked = is_field || keyed_dest || self.has_declared_collection_type(vec);
        let struct_tp = Type::Vector(Box::new(in_t.clone()), Deps::frame(parent_tp.depend()));
        if !is_field && !keyed_dest && !self.append_leaves_untyped(vec) {
            self.vars
                .change_var_type(vec, &struct_tp, &self.data, &mut self.lexer);
            self.data.vector_def(&mut self.lexer, &in_t);
        }
        if !already_checked {
            self.refuse_closure_carrying_collection(&in_t);
        }
        let tp = if keyed_dest {
            // `.base()` — a CONSTRUCTED literal is never absent, so it does not wear the
            // destination's nullability.  A keyed literal is built THROUGH its destination
            // (loft#703), so it reports the destination variable's type; taken whole, a
            // `hash<E[k]>?` destination made the literal's own type `Optional(Hash(…))`, and
            // the `(N-Store)` append gate then read the construction as an
            // un-discharged nullable SOURCE and warned about code that is correct — a
            // `warning`, which is the tier that GATES a library's CI.  The vector
            // branch below has always constructed its type fresh, which is why only the keyed
            // spelling carried this.
            self.vars.tp(vec).base().clone()
        } else {
            Type::Vector(Box::new(in_t.clone()), Deps::frame(parent_tp.depend()))
        };
        // A RECORD-element literal into a field that reads the field under ANOTHER name — a
        // local viewing it, or an index that may be the same element (loft#2397) — has no
        // read a snapshot rename can redirect and no part a temp can carry: it is built into
        // a buffer of its own, and the field's assignment hands that over AFTER every part
        // has been read, the delivery the comprehension takes for the same question.  A
        // scalar or text element is staged into temps instead (`snapshot_read_destination`).
        // A `&` vector parameter or `&`-linked vector local (including a hoisted `-> &vector`
        // place-return `__vplace_N`) takes the same fresh-buffer build whenever any item may
        // read that shared vector place (`@FR-B-Ref-Write`, `@FR-E-Asgn-Compound`, `@FR-I-Comp`).
        // So does a literal at the head of a `+` chain into a field when a later operand gives
        // something to a call (`b.ints = [7] + rd(b)`): that operand is read after this build,
        // and the callee reads the field through what it is given (`@FR-E-Asgn`, loft#2996).
        // An element whose own field values make the calls that may change the list is staged:
        // the values are taken, in source order, before the first element is made.
        let named_elsewhere = !self.first_pass
            && crate::keys::append_staging_enabled()
            && self.written_by_another_name(vec, val, is_var, is_field, &in_t, &res);
        self.stage_before_elements = named_elsewhere && !self.assign_replaces && {
            let root = if is_field {
                self.literal_dest_root(val)
            } else {
                Some(vec)
            };
            self.staging_takes_every_call(elm, root, &res)
        };
        // Where every part is a value of its own that a temp can hold, a part that may change the
        // destination needs no list built apart: all are evaluated first, in source order, and
        // the elements are made from the temps.
        let staged_parts = !self.first_pass
            && !self.stage_before_elements
            && !keyed_dest
            && self.parts_are_own_values(&in_t, &res);
        if !self.first_pass
            && !keyed_dest
            && ((is_field && self.chain_gives_to_a_call())
                // `@FR-L-CapWrite`: at the head of a `+` chain the literal is not the value the
                // captured list receives, and the chain is a value of its own (loft#3327).
                || (!is_field
                    && !is_var
                    && self.is_captured_dbref(val)
                    && self.lexer.peek_chain_of_lists())
                || (is_field
                    && !crate::data::is_scalar(&in_t)
                    && !matches!(in_t.base(), Type::Text(_))
                    && self.reads_destination_by_another_name(
                        val,
                        &in_t,
                        &res.iter().collect::<Vec<_>>(),
                    ))
                // An append to a captured local: the closure an item calls reads or writes it.
                || (is_var
                    && !self.assign_replaces
                    && res.iter().any(|p| self.captured_and_called(vec, p)))
                || (is_var
                    && (self.is_amp_vector_local(vec)
                        || matches!(self.vars.tp(vec).base(), Type::RefVar(_)))
                    && res.iter().any(|p| self.value_may_read_vector_place(vec, p)))
                // (Staged, every such call runs before the first element is made.)
                || (!self.stage_before_elements
                    && !staged_parts
                    && (self.literal_part_may_write_destination(
                        vec,
                        val,
                        is_field,
                        &res.iter().collect::<Vec<_>>(),
                    ) || self.unstaged_part_gives_holder(
                        val,
                        is_field,
                        &in_t,
                        &res.iter().collect::<Vec<_>>(),
                    )))
                || (named_elsewhere && !self.stage_before_elements && !staged_parts))
        {
            self.stage_before_elements = false;
            let out_tp = Type::Vector(Box::new(in_t.clone()), Deps::none());
            let out = self.create_unique("vec", &out_tp);
            self.vars.defined(out);
            self.vars.depend(elm, out);
            self.data.vector_def(&mut self.lexer, &in_t);
            *val = Value::Null;
            let staged = {
                let mut parts: Vec<&mut Value> = res.iter_mut().collect();
                self.snapshot_replaced_local(&in_t, &mut parts, true)
            };
            let (tp, mut ls) = self.build_vector_list(
                val,
                &out_tp,
                elm,
                out,
                &res,
                &in_t,
                out_tp.clone(),
                false,
                false,
            );
            ls.splice(0..0, staged);
            self.lexer.token("]");
            *val = v_block(ls, tp.clone(), "Vector");
            return tp;
        }
        // A literal that READS its destination reads what the destination held when the
        // statement began (`I-Comp`, @FR-O-Detach) — take the snapshot before the build.
        // (Values taken before the first element read it as it stands: no copy of it is kept.)
        let snapshot = if self.stage_before_elements {
            None
        } else if staged_parts
            && (named_elsewhere
                || self.literal_part_may_write_destination(
                    vec,
                    val,
                    is_field,
                    &res.iter().collect::<Vec<_>>(),
                ))
        {
            let scalar_elem = crate::data::is_scalar(&in_t) || matches!(in_t.base(), Type::Text(_));
            let mut parts: Vec<&mut Value> = res.iter_mut().collect();
            Some(self.stage_literal_parts(&in_t, &mut parts, scalar_elem))
        } else {
            let mut parts: Vec<&mut Value> = res.iter_mut().collect();
            self.snapshot_read_destination(vec, val, is_var, is_field, &in_t, &mut parts, true)
        };
        // A literal that is a branch's or a block's value is built in a buffer of its own.
        let staged = if snapshot.is_none() && !is_var && !is_field {
            let mut parts: Vec<&mut Value> = res.iter_mut().collect();
            self.snapshot_replaced_local(&in_t, &mut parts, true)
        } else {
            Vec::new()
        };
        self.keyed_stage_end = None;
        let (tp, mut ls) =
            self.build_vector_list(val, parent_tp, elm, vec, &res, &in_t, tp, is_var, is_field);
        ls.splice(0..0, staged);
        if let Some(snapshot) = snapshot {
            self.build_snapshot_len = snapshot.len();
            for (i, op) in snapshot.into_iter().enumerate() {
                ls.insert(i, op);
            }
        } else if let Some((first, last)) = self.keyed_stage_end.take()
            && !crate::env_once!(std::env::var_os("LOFT_NO_KEYED_STAGE_CLEAR").is_some())
            && let Some(start) = ls
                .iter()
                .position(|op| matches!(op.unspan(), Value::Set(t, _) if *t == first))
            && let Some(end) = ls
                .iter()
                .position(|op| matches!(op.unspan(), Value::Set(t, _) if *t == last))
                .map(|i| i + 1)
            && start < end
        {
            // `(E-Asgn)` — a keyed literal that reads the destination it replaces stages those
            // reads ahead of its first element (`new_record`).  They move to the head of the
            // literal, ahead of the accumulator's own set-up (which re-initialises a captured
            // destination's store), and the `=` clear goes after them, as it goes after a
            // vector literal's snapshot (P17-D10).
            let staged: Vec<Value> = ls.drain(start..end).collect();
            self.build_snapshot_len = staged.len();
            for (i, op) in staged.into_iter().enumerate() {
                ls.insert(i, op);
            }
        }
        self.lexer.token("]");
        if block {
            *val = v_block(ls, tp.clone(), "Vector");
        } else {
            *val = Value::Insert(ls);
        }
        // Offered only in a `for` head (`iterable_context`): the clone it costs is then paid
        // by the literal a walk may take, not by every small literal a program builds.
        if block && !is_var && !is_field && !keyed_dest && self.iterable_context {
            self.offer_literal_walk(val, &res, &in_t);
        }
        tp
    }

    /// `@FR-R-LiteralWalk` — a fresh literal of 1..=16 scalar items, every one at the
    /// element type (a widening converted the earlier ones), no `[x; n]` repeat, is offered
    /// to the `for` that may be walking it.
    fn offer_literal_walk(&mut self, block: &Value, res: &[Value], in_t: &Type) {
        if (1..=16).contains(&res.len())
            && res.iter().all(|r| !matches!(r.unspan(), Value::Return(_)))
            && crate::parser::collections::is_walkable_scalar(in_t)
        {
            self.literal_walk = Some((block.clone(), res.to_vec(), in_t.clone()));
        }
    }

    /// Parse comma-separated vector items inside `[...]`, returning an early error type on failure.
    pub(crate) fn collect_vector_items(
        &mut self,
        elm: u16,
        in_t: &mut Type,
        declared: bool,
        open: Option<&Type>,
        res: &mut Vec<Value>,
    ) -> Option<Type> {
        // Each element's abstract alias: one alias throughout is a `vector<Handle>`.
        let mut aliases = Vec::new();
        loop {
            self.operand_fact = crate::data::AliasFact::Plain;
            if let Some(value) = self.parse_item(elm, in_t, declared, open, res) {
                return Some(value);
            }
            let fact = std::mem::take(&mut self.operand_fact);
            if self.abstract_on() {
                aliases.push(fact);
            }
            if self.lexer.has_token(";")
                && let Some(value) = self.parse_multiply(res)
            {
                self.state_route("parse_multiply");
                return Some(value);
            }
            if !self.lexer.has_token(",") {
                break;
            }
            if self.lexer.peek_token("]") {
                break;
            }
        }
        self.settle_vector_literal(&aliases);
        // `@FR-F-Default-Field` — a default read again once every field is known: until then an
        // element naming a later field is not a null.
        if in_t.is_unknown() && self.default_reads_later && !self.reading_late_defaults {
            self.lexer.token("]");
            return Some(Type::Unknown(0));
        }
        if in_t.is_unknown()
            && !res.is_empty()
            && (open.is_some() || res.iter().all(|r| *r == Value::Null))
            && res.contains(&Value::Null)
        {
            *in_t = Type::Null;
        }
        None
    }

    /// Build the instruction list for a parsed vector literal; returns `(tp, ls)`.
    #[allow(clippy::too_many_arguments)]
    // parser helper threading IR-construction params alongside &mut self; no sensible grouping reduces the count
    #[expect(
        clippy::too_many_lines,
        reason = "the (Slice-Value) and absent-append arms, each landed on its own branch, meet here"
    )]
    pub(crate) fn build_vector_list(
        &mut self,
        val: &mut Value,
        parent_tp: &Type,
        elm: u16,
        vec: u16,
        res: &[Value],
        in_t: &Type,
        mut tp: Type,
        is_var: bool,
        is_field: bool,
    ) -> (Type, Vec<Value>) {
        let mut ls = Vec::new();
        // loft#1160 — a write spelled through a variant's payload BINDING means
        // what the same write spelled through the FIELD means, so resolve the binding back to
        // the field access it was projected from and build the ordinary field append.
        //
        // It has to happen HERE rather than at `new_record` below, because the two halves that
        // go wrong are decided on either side of that call.  Treated as a bare local, the
        // binding gets a store of its own minted for it (`vector_db`, and `vector_needs_db`
        // after) and is REBOUND to it, so the append landed in a fresh store the block threw
        // away — the write never reached the subject at all.  And `new_record` was
        // handed no field, so `Stores::record_finish` had no `other_indexes` to walk and the
        // record reached the member the binding named and no sibling (loft#1160).  One
        // substitution, above both, and everything downstream is on the path it already has
        // for a field.
        //
        // A capture spanning ALTERNATIVES (`is A | B { f }`) is deliberately absent from
        // `mv_field_origin`: it picks its origin from the runtime tag, so it has no one field
        // to be resolved to.
        //
        // ⚠ The resolution is NARROWED to the two conditions that earn it, because it commits
        // the write to a place the binding may no longer name.  A payload binding
        // is a reference TO its container, exactly as a `&` link is, and `(B-View)` gives it a
        // COPY when the container is DISTURBED — after which "writes through it stop reaching
        // the container".  The write spelled against the FIELD cannot follow that copy: it
        // does not name the binding at all, so nothing downstream can redirect it, and the
        // binding's reads and its writes end up in two different places.  Spelled against the
        // BINDING it follows whatever the binding names, on both sides of the materialise —
        // which is why the `&` link, which is never resolved back, answers both correctly.
        //
        // So the field spelling is kept exactly where it buys something the binding cannot:
        //
        //   * the destination is a member of a LINKED GROUP, where `record_finish` needs the
        //     owning record and the field to reach the siblings ((Col-Group), loft#1160); and
        //   * the write is a write THROUGH the binding, not a REBIND of it — `v = [7, 7]` is
        //     `assign_replaces`, and the same statement was preparing the binding's own fresh
        //     backing while sending the elements to the field: the binding read back EMPTY and
        //     the field was APPENDED to rather than replaced.  A `=` is a rebind here as it is
        //     for every other right-hand side (`v = <other>`, `v = []`) and for the struct-view
        //     sibling `c = o.i; c = In { … }`.  A `&` link is no such binding: a `=` writes
        //     through it.
        let binding_origin = if is_field
            || (self.assign_replaces
                && self.assign_target == vec
                && vec != u16::MAX
                && !self.vars.is_amp_container_link(vec))
        {
            None
        } else {
            self.resolved_group_write(vec)
        };
        //
        // `vec` is deliberately KEPT — the binding is a real variable and everything below
        // that reads it (the pre-allocation, and the `vars` lookups under it) needs one; only
        // the two store-MINTING branches are suppressed, which is the half that was wrong.
        // Blanking it to `u16::MAX` instead reads as "no variable" to some of those lookups
        // and panics on `variables[65535]`.
        let substituted = binding_origin.is_some();
        let mut owned_origin;
        let mut owned_parent;
        let (val, parent_tp, is_var, is_field) = match binding_origin {
            Some((origin, origin_parent)) => {
                owned_origin = origin;
                owned_parent = origin_parent;
                (&mut owned_origin, &mut owned_parent, false, true)
            }
            None => (val, &mut parent_tp.clone(), is_var, is_field),
        };
        let parent_tp: &Type = parent_tp;
        // loft#944 — in pass 1 an element type naming a type declared LOWER in the file is
        // still a stub, so there is no record shape and every step below asks for one:
        // `new_record` reports Fatal, and the append path reaches `data.def(u32::MAX)`.
        // Nothing built here survives anyway — pass 1's IR is regenerated in pass 2, which
        // sees the resolved element and builds it properly.  Emit nothing rather than
        // half of it.
        if self.first_pass && crate::data::Data::type_has_unresolved(in_t) {
            return (tp, ls);
        }
        // loft#703 — a keyed literal in VALUE position allocates its accumulator's store
        // outright rather than as a side effect of the first `OpNewRecord`.  Two things
        // need it said: an EMPTY one has no element to allocate it at all (the temp
        // reached codegen with no definition — "Incorrect var _vec_1[65535] versus 8"),
        // and a store that appears only as a side effect is a store the scope pass never
        // sees the accumulator OWN, so an argument literal (`f([K { … }])`) leaked it.
        // A keyed LOCAL is excluded: its store comes from its own declaration, and a
        // second allocation here would orphan the first.
        let tuple_place = match val.unspan() {
            Value::TupleGet(t, i) => Some((*t, *i)),
            _ => None,
        };
        if tuple_place.is_some() && !self.first_pass {
            // The accumulator is SEEDED from the place, so its own null-init must not allocate
            // a store: `OpInitRef` claims one eagerly, the seed overwrites the handle one
            // statement later, and the claimed store is orphaned.  `--interpret` never noticed
            // (its init is lazy); `--native` leaked one per append.  Same precedent as
            // `vector_db`'s rebind backing, whose `OpDatabase` is likewise conditional.
            self.vars.mark_inline_ref(vec);
        }
        if !self.first_pass
            && !is_var
            && !substituted
            && tuple_place.is_none()
            && self.keyed_local(vec)
        {
            let keyed_tp = self.vars.tp(vec).clone();
            if let Some(kt) = self.keyed_known_type(&keyed_tp) {
                ls.push(v_set(vec, Value::Null));
                ls.push(self.cl("OpDatabase", &[Value::Var(vec), Value::Int(i32::from(kt))]));
            }
        }
        // Only create a fresh database record here when the variable has no existing
        // one (dep is empty).  For `v += [...]` the variable already has a dep from
        // the initial `=` assignment; calling vector_db again would reset v to an
        // empty record and discard the existing elements.  create_vector handles
        // the `=` re-assignment case by calling vector_db unconditionally.
        //
        // loft#1219 — an empty dep is a PARSE-TIME stand-in for the runtime question
        // *does this variable already hold a store?*, and a local declared `= null` breaks
        // the correspondence: it never got the dep the comment above assumes, so the mint
        // lands at the APPEND site.  Outside a loop that is right and the site runs once;
        // inside one it re-executes per iteration, orphaning the previous store, and
        // `v: vector<integer>? = null; for i in 0..3 { v += [i] }` ended holding the LAST
        // element alone.  No parse-time predicate can answer it — the honest answer is "no"
        // on the first iteration and "yes" on every later one — so an APPEND asks at
        // runtime instead, and mints only into a slot that is still absent.
        //
        // A REPLACE keeps the unguarded mint: `v = [...]` in a loop must REBUILD each time,
        // and guarding it would turn a rebuild into an append.  `assign_replaces` is that
        // distinction and it is already threaded; `assign_target` pins the pair to THIS
        // variable, so a literal in some other position cannot read a stale flag.
        // @FR-O-Proxy asks alloc — an empty dep list stands in for *does this variable
        // already hold a store?*, and the answer decides whether to MINT one (and whether the
        // mint is guarded).  Nothing here releases; the loft#1219 note above is about a mint
        // that runs too often, not a free.
        if !substituted && self.vars.tp(vec).depend().is_empty() {
            let db_ops = self.vector_db(in_t, vec);
            let guarded_mint = !self.first_pass
                && !db_ops.is_empty()
                && !self.assign_replaces
                && vec != u16::MAX
                && self.assign_target == vec;
            if guarded_mint {
                // The `OpDatabase` is now conditional, so the backing's entry null-init has
                // to be the non-allocating sentinel — otherwise the path that skips the mint
                // leaks an eagerly-allocated store.  Same reason `vector_db`'s rebind branch
                // marks it, for the same conditional shape.
                if let Some(&db) = self.vars.tp(vec).depend().last() {
                    self.vars.mark_inline_ref(db);
                    // loft#1486, `@FR-O-Proxy` — and the local OWNS its store on both paths,
                    // which the dep list cannot say because it must keep naming the backing for
                    // the element writes to resolve it.  The mint is exactly the thing that may
                    // not run: where it did, the local names the backing's store; where it did
                    // not, it still holds what it was bound from — a callee's returned
                    // collection, which was then released by nobody, one store per call and
                    // unbounded, every value correct.
                    //
                    // Freeing what the LOCAL names is already per-run, so no witness is needed:
                    // the local keeps its free and the backing is `skip_free`'d so scopes does
                    // not free the same store twice.  That is `vector_db_init`'s own REBIND arm
                    // five lines up, which reaches for the same pair for the same reason.
                    self.vars.set_skip_free(db);
                }
                let absent = self.cl("OpVectorIsNull", &[Value::Var(vec)]);
                ls.push(v_if(absent, Value::Insert(db_ops), Value::Null));
            } else {
                ls.extend(db_ops);
            }
        } else if let Some(mint) = self.absent_append_mint(in_t, vec, substituted) {
            ls.push(mint);
        }
        // O8.1a: pre-allocate vector capacity when the element count is known
        // at compile time.  This eliminates resize calls in vector_append.  A keyed
        // local (loft#703) has no vector to size — its adds go through `hash::add` and
        // friends, which grow the keyed store themselves.
        if !self.first_pass && !res.is_empty() && vec != u16::MAX && !self.keyed_local_kind(vec) {
            let ed_nr = self.data.type_def_nr(in_t);
            if ed_nr != u32::MAX {
                let known = self.data.def(ed_nr).known_type();
                if known != u16::MAX {
                    // `@FR-H-Stride` — the width is the ELEMENT's, which
                    // `Parser::element_store_size` is the one home for: a narrow element
                    // (`u8`/`i16`/`u32`) is one, two or four bytes wide and a nested vector
                    // element is its handle's row, while `database.size(known)` answers 8 for
                    // the integer base whatever the declaration said.  Asked here, that 8
                    // reserved a `vector<u8>` literal eight times the bytes its own reads then
                    // walked at stride 1.
                    let elem_size = self.element_store_size(in_t);
                    if elem_size > 0 {
                        ls.push(self.cl(
                            "OpPreAllocVector",
                            &[
                                Value::Var(vec),
                                Value::Int(res.len() as i32),
                                Value::Int(elem_size),
                            ],
                        ));
                    }
                }
            }
        }
        ls.extend(self.new_record(val, parent_tp, elm, vec, res, in_t));
        if let Some((tuple_var, idx)) = tuple_place {
            // Write back ONLY when the place is still null.  The accumulator was SEEDED from
            // the place, so for a non-null element the two already name one store and the
            // append has landed in it — writing it back would put a second owner on a store
            // that has one.  A null element is the only case where the accumulator holds a
            // store the place has never seen.
            let slot = Value::TupleGet(tuple_var, idx);
            let test = self.cl("OpVectorIsNull", std::slice::from_ref(&slot));
            let put = Value::TuplePut(tuple_var, idx, Box::new(Value::Var(vec)));
            ls.push(crate::data::v_if(test, put, Value::Null));
        }
        if !substituted
            && !self.first_pass
            && vec != u16::MAX
            && !self.vars.is_argument(vec)
            && self.vector_needs_db(vec, in_t, is_var)
        {
            let db = self.insert_new(vec, elm, in_t, &mut ls);
            self.vars.depend(vec, db);
            tp = tp.depending(db);
        } else if !is_field && !is_var && *val != Value::Null && !self.built_beside(val, vec, &ls) {
            ls.insert(0, v_set(vec, val.clone()));
        }
        if !is_var && !is_field {
            ls.push(Value::Var(vec));
            for d in self.vars.tp(vec).depend() {
                tp = tp.depending(d);
            }
        }
        (tp, ls)
    }

    /// `@FR-E-Asgn-Compound` — is `vec` a list with a store of its own already, and `val`, the
    /// place the literal is appended to, one whose code must run once?  `made(c) += [f()]` builds
    /// `[f()]` beside the answer of `made(c)`, and the append runs that call itself.
    fn built_beside(&self, val: &Value, vec: u16, ls: &[Value]) -> bool {
        self.addressing_has_effects(val)
            && ls
                .iter()
                .any(|op| matches!(op.unspan(), Value::Set(v, _) if *v == vec))
    }

    /// loft#884 — recognise a comprehension that is really a FILL, and describe it
    /// the way the repeat literal `[x; n]` is described: one template element
    /// followed by `Value::Return(count)`, which `new_record` lowers to a single
    /// `OpAppendCopy`.
    ///
    /// The test for "this is a fill" is that the body folds to a constant WITHOUT
    /// binding the loop variable. That one check carries both halves of the
    /// requirement: a body reading `i` cannot fold, and neither can a body that
    /// calls anything, so `[for _ in 0..n { f() }]` still calls `f()` n times.
    /// Loop-invariant is not enough on its own — only PURE is.
    ///
    /// `bounds` must be this comprehension's own range (see the snapshot in
    /// `parse_vector_for`); `None` means the iterable was not a range, and its
    /// length is then not `till - from`.
    ///
    /// Returns `None` for anything unrecognised, which just leaves the runtime
    /// loop in place.
    fn try_const_fill_comprehension(
        &mut self,
        bounds: Option<&(Value, Value)>,
        body: &Value,
        if_step: &Value,
    ) -> Option<Vec<Value>> {
        // A filter is not a fill: it decides per element how many there are.
        if *if_step != Value::Null {
            return None;
        }
        let (from, till) = bounds?;
        // A comprehension body arrives wrapped in the block `parse_block` built for
        // it, and `const_eval` has no arm for one — unwrap it here rather than
        // there, because teaching the shared folder about blocks also wakes O8.5's
        // const-UNROLL, which has never run for exactly this reason and is wrong in
        // positions this lowering declines.  Exactly one operator: a
        // second one is a statement, and a statement is what a constant may not
        // stand in for.  Position markers are not operators.
        let expr = match body.unspan() {
            Value::Block(bl) => {
                let mut ops = bl
                    .operators
                    .iter()
                    .filter(|o| !matches!(o.unspan(), Value::Line(_)));
                let only = ops.next()?;
                if ops.next().is_some() {
                    return None;
                }
                only.unspan()
            }
            other => other,
        };
        let value = crate::const_eval::const_eval(expr, &self.data)?;
        // `till - from`, with the common `0..n` needing no subtraction at all so
        // the emitted count is the caller's own expression.
        let count = if matches!(
            crate::const_eval::const_eval(from, &self.data),
            Some(Value::Int(0))
        ) {
            till.clone()
        } else {
            self.conv_op(
                "-",
                till.clone(),
                from.clone(),
                self.count_type(),
                self.count_type(),
            )
        };
        Some(vec![value, Value::Return(Box::new(count))])
    }

    /// O8.5: try to const-unroll a comprehension into a literal vector.
    /// Returns Some(vec of folded values) if successful, None to fall back to runtime loop.
    ///
    /// `bounds` is this comprehension's own range, snapshotted in
    /// `parse_vector_for` rather than read from `last_range_*` at this point: the
    /// body has been parsed by now, and any range inside it has already overwritten
    /// that parser-wide state.
    fn try_const_unroll_comprehension(
        &self,
        for_var: u16,
        bounds: Option<&(Value, Value)>,
        body: &Value,
        if_step: &Value,
        _in_t: &Type,
    ) -> Option<Vec<Value>> {
        use crate::const_eval::{const_eval, const_eval_with_var};
        let (from_e, till_e) = bounds?;
        let from = const_eval(from_e, &self.data)?;
        let till = const_eval(till_e, &self.data)?;
        let (from_i, till_i) = match (&from, &till) {
            (Value::Int(a), Value::Int(b)) => (*a, *b),
            _ => return None,
        };
        if from_i >= till_i {
            return Some(Vec::new()); // empty range
        }
        let count = (till_i - from_i) as u32;
        if count > 10_000 {
            return None; // S7: size limit
        }
        let has_filter = *if_step != Value::Null;
        let mut values = Vec::with_capacity(count as usize);
        for i in from_i..till_i {
            let iv = Value::Int(i);
            // Check filter condition if present.
            if has_filter {
                match const_eval_with_var(if_step, for_var, &iv, &self.data) {
                    Some(Value::Boolean(true)) => {}         // include
                    Some(Value::Boolean(false)) => continue, // skip
                    _ => return None,                        // filter not const-foldable
                }
            }
            let folded = const_eval_with_var(body, for_var, &iv, &self.data)?;
            values.push(folded);
        }
        Some(values)
    }

    /// loft#703 — is this literal being built straight into a KEYED accumulator?
    ///
    /// Such a variable owns a keyed store of its own (`hash::add` / `sorted_new` /
    /// `btree::add` add through it), so none of the vector backing applies: no `__vdb_N`
    /// store, no capacity pre-allocation, no `vector<T>` retype.  Asked in one place so
    /// the build and the type agree — a literal built as a vector under a variable still
    /// typed keyed reads its elements back through the wrong container.
    /// @C168 — is `vec` a local this list literal is APPENDED to (`h += [R { … }]`) whose
    /// kind pass 1 cannot know yet (the bind after the parse asks the same of every compound
    /// assignment, `Parser::parse_assign_op`)?  It was bound before this line, and its type is still
    /// unknown: its bind called a function declared further down the file.  The literal's
    /// items say what the collection holds, never whether it is a vector, a hash, a sorted or
    /// an index — that is the bind's to say, on pass 2.  Typed `vector<R>` here, a keyed local
    /// was refused on pass 2 as a type change ("from vector<R> to hash<R[k]>") although the
    /// same body compiles with the function declared above it.
    ///
    /// Not so for a local with no bind before the append (the literal is all that types it),
    /// for a bind's own literal (`h = [R { … }]`), nor on pass 2, where an unknown type is
    /// final: each keeps the vector it had.
    pub(crate) fn append_leaves_untyped(&self, vec: u16) -> bool {
        self.append_dest == vec && self.untyped_on_pass1(vec)
    }

    /// @C168 — a local pass 1 bound to a value it could not type, and has not typed since.
    pub(crate) fn untyped_on_pass1(&self, v: u16) -> bool {
        self.first_pass
            && v != u16::MAX
            && self.vars.is_untyped_bind(v)
            && self.vars.tp(v).is_unknown()
    }

    pub(crate) fn keyed_local(&self, vec: u16) -> bool {
        vec != u16::MAX && is_keyed(self.vars.tp(vec))
    }

    /// Is this destination a keyed collection — the KIND question, with the `&` link peeled.
    ///
    /// [`Self::keyed_local`] answers the OWNERSHIP question beside it: does this local have a
    /// keyed store of its OWN.  The two agree everywhere except a `&hash<E[k]>` parameter,
    /// where the kind is a hash and the store belongs to the caller — so a site that needs
    /// one and asks the other is wrong in exactly that spelling.  `OpPreAllocVector` is such
    /// a site: it must not be emitted for ANY keyed destination (loft#703 — a keyed local has
    /// no vector to size), while `keyed_local_materialise` next door must not fire for a `&`,
    /// which has nothing of its own to mint.
    ///
    /// Two questions in one predicate is the defect this file keeps meeting; asked as one,
    /// widening it for the kind silently changed every ownership answer with it.
    pub(crate) fn keyed_local_kind(&self, vec: u16) -> bool {
        vec != u16::MAX && keyed_kind(self.vars.tp(vec))
    }

    /// Is a build's destination a keyed collection, in either spelling — a local whose type
    /// is keyed (`&` peeled), or a field whose `OpGetField` names a keyed collection type?
    /// Its literal is built THROUGH it (loft#703), so a plain-vector copy of it is not its
    /// kind: its lookups do not read one (loft#2008).
    pub(crate) fn keyed_destination(&self, vec: u16, dest: &Value) -> bool {
        self.keyed_local_kind(vec)
            || matches!(dest.unspan(), Value::Call(d, a)
                if *d == self.data.def_nr("OpGetField")
                    && matches!(a.get(2).map(Value::unspan), Some(Value::Int(t))
                        if u16::try_from(*t).is_ok_and(|t| self.database.is_keyed_collection(t))))
    }

    /// The empty keyed collection a NULLABLE keyed LOCAL must be given before a write can
    /// land in it — `if h == null { OpDatabase(h, …) }` — or `None` when `vec` is not one.
    ///
    /// `(N-Default)` states it on the COLLECTION and not on the kind: appending to a null
    /// collection builds the empty one first.  Two of the three shapes already keep it and
    /// the third could not.  A vector LOCAL is given a `__vdb_N` backing at the write
    /// ([`Parser::vector_db`]); a keyed FIELD holds the absent marker in a slot the runtime
    /// materialises in place (`collection_rec`, loft#1213).  A keyed LOCAL has neither: its
    /// store comes from its DECLARATION, and one declared `= null` is given no store at all,
    /// so the slot holds the null sentinel and every keyed accessor follows it as a record
    /// number — `h += [e]` and `h[k] = e` both reached "a NULL DbRef reached a store
    /// accessor" while the dense local one declaration over was correct.
    ///
    /// GUARDED, not unconditional, and that is the half a write site cannot supply for
    /// itself: the site can run many times, so an unguarded mint would build a fresh
    /// collection on every pass and throw away what the previous ones put in it.  Guarded,
    /// the mint is idempotent and a keyed local filled inside a loop keeps its records.
    ///
    /// An ARGUMENT is excluded: its store is the caller's, and the caller gives a null one
    /// its slot before the call (`null_local_slot`, @C118).  So is a `&` link, which owns no store
    /// (`@FR-B-Ref-Repoint`): the write goes to the place it names.
    pub(crate) fn keyed_local_materialise(&mut self, vec: u16) -> Option<Value> {
        if self.first_pass
            || !self.keyed_local(vec)
            || !self.vars.tp(vec).peel_optional().1
            || self.vars.is_argument(vec)
            // `LOFT_NO_LINK_WITHOUT_STORE=1` (STORE_RECORDS.md § The checks) mints one for a link.
            || (self.vars.is_amp_container_link(vec)
                && !crate::env_once!(crate::keys::env_set("LOFT_NO_LINK_WITHOUT_STORE")))
        {
            return None;
        }
        let keyed_tp = self.vars.tp(vec).clone();
        let kt = self.keyed_known_type(&keyed_tp)?;
        self.keyed_place_materialise(&Value::Var(vec), kt, &keyed_tp)
    }

    /// `@FR-Col-Insert-Absent` — the guarded build of the keyed local or tuple member `to` ahead
    /// of a vector's records filed into it; `None` where its type holds no null.
    pub(crate) fn absent_keyed_mint(&mut self, to: &Value, kt: u16, tp: &Type) -> Option<Value> {
        match to.unspan() {
            Value::Var(v) => self.keyed_local_materialise(*v),
            _ if tp.peel_optional().1 && extract_nested_tuple_lhs(to).is_some() => {
                self.keyed_place_materialise(to, kt, tp)
            }
            _ => None,
        }
    }

    /// Is the `[` next in the source the start of a comprehension?
    pub(crate) fn comprehension_follows(&mut self) -> bool {
        let before = self.lexer.link();
        let found = self.lexer.has_token("[") && self.lexer.peek_token("for");
        self.lexer.revert(before);
        found
    }

    /// The same guarded build for a keyed PLACE rather than a keyed local — the emission
    /// itself, so the two place-kinds cannot drift about what "build the empty one first"
    /// produces.
    ///
    /// A VARIABLE is repointed by `OpDatabase` directly, which takes the variable it fills.
    /// A TUPLE ELEMENT cannot be: it is a slot inside the tuple, and `OpDatabase` names a
    /// variable, so the store is built in a `__kvb_N` accumulator and put into the slot with
    /// the same `TuplePut` an ordinary `t.0 = h` uses.
    ///
    /// `None` for any other place. A struct FIELD is deliberately not here: its slot is
    /// addressable, so the runtime materialises it in place through `collection_rec`
    /// (loft#1213), and a second build from the parser would orphan the first.
    pub(crate) fn keyed_place_materialise(
        &mut self,
        place: &Value,
        kt: u16,
        keyed_tp: &Type,
    ) -> Option<Value> {
        let test = self.cl("OpVectorIsNull", std::slice::from_ref(place));
        let mint = if let Value::Var(v) = place.unspan() {
            self.cl("OpDatabase", &[Value::Var(*v), Value::Int(i32::from(kt))])
        } else {
            let lhs = extract_nested_tuple_lhs(place)?;
            let base = keyed_tp.base().clone();
            let kvb = self.vars.work_keyed(&base, &mut self.lexer);
            // `@FR-H-FreeTwice` — the TUPLE owns the store it is handed and releases it with
            // its members, so this accumulator is only the vehicle of the mint: its null
            // init names no store (`bind_lowering::keyed_null_mints`), `OpDatabase` mints
            // one, and it frees nothing.  As an owner it minted a store at function entry,
            // the build reclaimed it in place, and its exit free released the tuple's
            // member a second time.  `LOFT_NO_TUPLE_PLACE_VEHICLE=1` keeps it an owner.
            if !crate::env_once!(std::env::var_os("LOFT_NO_TUPLE_PLACE_VEHICLE").is_some()) {
                self.vars.mark_inline_ref(kvb);
                // A tuple in a tuple releases no member's store: there the vehicle stays the
                // owner, and the member names it.
                if lhs.chain.is_empty() {
                    self.vars.set_skip_free(kvb);
                } else {
                    self.set_member_deps(&lhs, &[kvb]);
                }
            }
            let db = self.cl("OpDatabase", &[Value::Var(kvb), Value::Int(i32::from(kt))]);
            Value::Insert(vec![
                v_set(kvb, Value::Null),
                db,
                build_nested_tuple_assign(place, &lhs, Value::Var(kvb)),
            ])
        };
        Some(crate::data::v_if(test, mint, Value::Null))
    }

    /// The registered database type for a KEYED collection type — the id that makes
    /// `record_new` / `record_finish` dispatch to `hash::add` / `sorted_new` /
    /// `btree::add` / the spatial index rather than to `vector_append`.
    ///
    /// Registration is idempotent (the same call the typedef walker makes), so asking
    /// is also how the type comes to exist.  `None` for a non-keyed type, or one whose
    /// content has no layout yet.
    ///
    /// **The one home for the question** — `Parser::keyed_type_id` delegates here.  One
    /// list of the keyed kinds, because a site that names four of the five reads as a
    /// complete rule and is not one: the field-replace site named three, so `spatial` and
    /// `trie` fields silently kept the whole-collection-assign defect it exists to fix
    /// (loft#922).
    ///
    /// Nullability-agnostic, and the peel lives HERE rather than in a note telling callers
    /// to do it — which is what `keyed_type_id`'s doc used to say, one contract per
    /// spelling.  `Optional(τ)` lays out exactly like `τ` (@FR-L-Null), so a `hash<S[k]>?`
    /// needs the same registered store type as its bare twin.  Answering `None` for the
    /// wrapper sends `new_record` to its `vector_of(in_t)` fallback, which registers a
    /// SECOND db type: the literal then builds into `vector<S>` while every read goes to
    /// `hash<S[k]>`, and the collection reads back empty.  Measured on a nullable keyed
    /// LOCAL — a shape [`is_keyed`] still refuses, so nothing reaches it that way today.
    pub(crate) fn keyed_known_type(&mut self, tp: &Type) -> Option<u16> {
        // @FR-B-Ref-Uniform — through `peel_link`, not `base`.  This asks WHICH KEYED KIND
        // a type is, which is a question about the shape and never about how the value is
        // reached, so a `&hash<τ[k]>` parameter has to answer the same as its `hash<τ[k]>`
        // twin.  Asked through `base`, the link was not peeled, a `&` parameter answered
        // `None`, and `new_record`'s fallback handed `OpNewRecord` the wrap-`vector<τ>` id
        // — the exact miss P188 documents one function down, reached by a spelling it did
        // not cover.  `record_finish` then dispatched through `Parts::Vector`, the keyed
        // insert never ran, and `len` read 0 with no diagnostic.
        let tp = tp.peel_link();
        let content = match tp {
            Type::Sorted(td, _, _)
            | Type::Hash(td, _, _)
            | Type::Index(td, _, _)
            | Type::Radix(td, _, _)
            | Type::Trie(td, _, _) => self.data.def(*td).known_type(),
            _ => return None,
        };
        if content == u16::MAX {
            return None;
        }
        Some(match tp {
            Type::Sorted(_, key, _) => self.database.sorted(content, key),
            Type::Hash(_, key, _) => self.database.hash(content, key),
            Type::Index(_, key, _) => self.database.index(content, key),
            Type::Radix(_, key, _) => self.database.spatial(content, key),
            Type::Trie(_, key, _) => self.database.trie(content, key),
            _ => return None,
        })
    }

    /// @FR-O-Proxy asks alloc — whether this vector needs a local `__vdb_N` backing store.
    /// The proxy narrows it to locals that own their storage; the answer allocates or does
    /// not, and the argument carve-out below exists to avoid an allocation, not a free.
    pub(crate) fn vector_needs_db(&self, vec: u16, in_t: &Type, is_var: bool) -> bool {
        self.vector_may_own_db(vec, in_t, is_var)
            // A dependency on ITSELF names no backing: the first pass's `v = []` leaves one
            // (the literal is built in `v`), and read as a backing it made a slice bound before
            // that rebind mint nothing — the interpreter read the local as null, native named a
            // variable it never declared.
            && self.vars.tp(vec).depend().iter().all(|d| *d == vec)
    }

    /// Is `vec` a `&`-linked vector local (`amp_vector_locals`, including a hoisted `-> &vector`
    /// place-return `__vplace_N`) that shares its source's store rather than owning a `__vdb_N`?
    /// `@FR-B-Ref-Write`, `@FR-B-RefType-Return`
    pub(crate) fn is_amp_vector_local(&self, vec: u16) -> bool {
        vec != u16::MAX
            && self
                .amp_vector_locals
                .contains(&(self.context, self.vars.name(vec).to_string()))
    }

    /// The statements that copy out, ahead of a whole-value replace of the `&vector`
    /// `var_nr`, each operand of `code`'s appends into `var_nr` that reads `var_nr` itself;
    /// the operands are rewritten to read their copies.  The replace clears the destination
    /// first, so an operand read after it sees the cleared store (`walls = [9] + walls`).
    /// `create_vector` does the same for a local's trailing self-reference.  `@FR-B-Ref-Write`
    pub(crate) fn copy_out_destination_reads(
        &mut self,
        code: &mut Value,
        f_type: &Type,
        var_nr: u16,
    ) -> Vec<Value> {
        let mut copies = Vec::new();
        let Value::Insert(ls) = code else {
            return copies;
        };
        let Type::RefVar(inner) = f_type.base() else {
            return copies;
        };
        let vec_tp = inner.base().without_deps();
        if !matches!(vec_tp, Type::Vector(_, _)) {
            return copies;
        }
        let append_nr = self.data.def_nr("OpAppendVector");
        for stmt in ls.iter_mut() {
            if let Value::Call(d, args) = stmt
                && *d == append_nr
                && args.len() == 3
                && matches!(args[0].unspan(), Value::Var(t) if *t == var_nr)
                && self.value_may_read_vector_place(var_nr, &args[1])
            {
                let tmp = self.vector_copy_of(&vec_tp, &args[1], &args[2], &mut copies);
                args[1] = Value::Var(tmp);
            }
        }
        copies
    }

    /// A fresh vector of type `vec_tp` holding a copy of `val` (appended with element type
    /// `rec`); the statements that make it are pushed onto `out`.
    fn vector_copy_of(
        &mut self,
        vec_tp: &Type,
        val: &Value,
        rec: &Value,
        out: &mut Vec<Value>,
    ) -> u16 {
        let tmp = self.create_unique("__trail_tmp", &vec_tp.without_deps());
        self.vars.defined(tmp);
        out.extend(self.vector_db(&vec_tp.content(), tmp));
        out.push(self.cl(
            "OpAppendVector",
            &[Value::Var(tmp), val.clone(), rec.clone()],
        ));
        tmp
    }

    /// May `val` read the shared vector place named by `vec` — directly, through a `&` link
    /// partner, or (when `vec` is a hoisted `-> &vector` place-return `__vplace_N`) through its
    /// receiver's roots or another user call?  `@FR-E-Asgn-Compound`, `@FR-I-Comp`
    pub(crate) fn value_may_read_vector_place(&self, vec: u16, val: &Value) -> bool {
        if vec == u16::MAX {
            return false;
        }
        if val.reads_var(vec)
            || self
                .vector_link_partner_vars(vec)
                .into_iter()
                .any(|pv| val.reads_var(pv))
        {
            return true;
        }
        if self.vars.label(vec).starts_with("__vplace") {
            let deps = self.vars.tp(vec).depend();
            return if deps.is_empty() {
                self.ir_has_user_call(val)
            } else {
                deps.into_iter().any(|r| val.reads_var(r))
            };
        }
        false
    }

    /// Is `vec` a local that would hold a `__vdb_N` backing of its own — a vector variable,
    /// not keyed, not a `&` link, not an argument — whatever it holds at this statement?
    fn vector_may_own_db(&self, vec: u16, in_t: &Type, is_var: bool) -> bool {
        is_var
            && *in_t != Type::Void
            && !self.keyed_local(vec)
            && !matches!(self.vars.tp(vec).base(), Type::RefVar(_))
            && !self.is_amp_vector_local(vec)
            // Argument vectors already have a caller-provided backing store; do not
            // allocate a local __vdb_N store that would be freed before the return.
            && !self.vars.is_argument(vec)
    }

    /// [`Self::vector_needs_db`] asked at a bind that the lowering decides on the SECOND pass
    /// alone (a slice materialised into the local): a statement that STARTS the local's
    /// binding (`binding_starts`) finds it holding nothing, whatever its dependency list
    /// says.  That list is the first pass's, accumulated over the whole body, so a later
    /// `s = other` already names `other` at the earlier first bind and read as a backing it
    /// skipped the mint — the slice was written into a store that did not exist (loft#2038).
    pub(crate) fn vector_needs_db_at_bind(&self, vec: u16, in_t: &Type) -> bool {
        self.vector_needs_db(vec, in_t, true)
            || (self.vector_may_own_db(vec, in_t, true)
                && self
                    .binding_starts
                    .iter()
                    .any(|(c, v, _)| (*c, *v) == (self.context, vec)))
    }

    /// The PLACE an accessor expression names: the variable it is rooted at, and the field
    /// offsets walked from there.  `None` for anything that is not a variable or a chain of
    /// `OpGetField`s.
    ///
    /// Two things are deliberately ignored, because the same place written at two source
    /// positions differs in both: the `Span` wrappers (peeled at every level, not just the
    /// top) and the accessor's trailing type-id argument, which is a resolution artefact
    /// rather than part of the place.  Plain `PartialEq` on the expression sees both and so
    /// answers "different place" for `s.inner.v` on the left and `s.inner.v` on the right —
    /// the nesting is what makes it bite, since a one-level `s.v` has only a bare `Var`
    /// under it.
    pub(crate) fn field_place(&self, v: &Value) -> Option<(u16, Vec<PlaceStep>)> {
        let (root, steps) = self.loose_place(v)?;
        Some((root, steps.into_iter().collect::<Option<Vec<_>>>()?))
    }

    /// [`Self::field_place`] with an element step this statement cannot name kept as `None`
    /// rather than declining the whole place — `f.vars[i * 1].tp` is `(f, [vars, ?, tp])`.
    /// Only an ELEMENT step is ever `None`; `field_place` declines any place holding one.
    fn loose_place(&self, v: &Value) -> Option<(u16, Vec<Option<PlaceStep>>)> {
        match v.unspan() {
            Value::Var(x) => Some((*x, Vec::new())),
            Value::Call(d, args) if *d == self.data.def_nr("OpGetField") => {
                let Value::Int(off) = args.get(1)?.unspan() else {
                    return None;
                };
                let (root, mut path) = self.loose_place(args.first()?)?;
                path.push(Some(PlaceStep::Field(*off)));
                Some((root, path))
            }
            // An ELEMENT step, so `xs[0].items` is a place of its own rather than nothing.
            // Both spellings of the read are the SAME place — a nullable read of an element
            // is that element — so they normalise to one step; the index decides which
            // element, and only an index this statement cannot change is named: a constant,
            // or a variable, which no expression inside one statement rewrites.  Anything
            // else (a computed index) is the unnamed step `None`.
            Value::Call(d, args) if let Some(at) = element_index_arg(self.data.def(*d).name()) => {
                let step = match args.get(at)?.unspan() {
                    Value::Int(i) => Some(PlaceStep::ElemConst(*i)),
                    Value::Var(i) => Some(PlaceStep::ElemVar(*i)),
                    _ => None,
                };
                let (root, mut path) = self.loose_place(args.first()?)?;
                path.push(step);
                Some((root, path))
            }
            // A CAPTURED collection.  A closure reaches its capture through
            // `OpGetDbRef(__closure, <offset>)` — @PLN93's build-into-target writes straight
            // through it — so the destination is neither a variable nor a field chain, and a
            // build inside the closure could not be told from a read of something else.  It
            // IS a place: the closure record and the slot the capture sits in.
            Value::Call(d, args) if self.data.def(*d).name() == "OpGetDbRef" => {
                let Value::Int(off) = args.get(1)?.unspan() else {
                    return None;
                };
                let (root, mut path) = self.loose_place(args.first()?)?;
                path.push(Some(PlaceStep::Capture(*off)));
                Some((root, path))
            }
            // The holder read behind a test names the holder: a variant's record behind its tag
            // (`s.es`, `s` an enum), a present optional record.
            Value::If(_, t, f) if !crate::keys::guarded_holder_unnamed() => {
                let absent = |v: &Value| {
                    matches!(v.unspan(), Value::Call(d, args)
                        if args.is_empty() && self.data.def(*d).name() == "OpNullRefSentinel")
                };
                match (absent(t), absent(f)) {
                    (false, true) => self.loose_place(t),
                    (true, false) => self.loose_place(f),
                    _ => None,
                }
            }
            // A tuple member at any depth: `t.0`, or `t.0.1` read through a work variable.
            place
                if !crate::keys::guarded_holder_unnamed()
                    && let Some(member) =
                        crate::parser::expressions::extract_nested_tuple_lhs(place) =>
            {
                let mut path: Vec<Option<PlaceStep>> = member
                    .chain
                    .iter()
                    .map(|(_, i)| Some(PlaceStep::Member(*i)))
                    .collect();
                path.push(Some(PlaceStep::Member(member.leaf_idx)));
                Some((member.root, path))
            }
            _ => None,
        }
    }

    /// `(I-Comp)` and `(E-Asgn-Compound)` are stated over the PLACE, not the spelling: does a
    /// part read the destination `dest` under a name other than the destination's own place?
    ///
    /// Two such names exist, and a rename onto a snapshot can serve neither, because neither
    /// says at compile time WHICH record it reads:
    ///
    /// * a local that may VIEW the destination — one whose deps reach the destination's root
    ///   or anything the root itself views, and whose type can hold the destination vector or
    ///   (for a record element) one of its elements: a `for` element over the container
    ///   (`for v in f.vars { f.vars[v#index].tp = [v.tp[0] + 1] }`), a projection
    ///   (`w = f.vars[0]`, `t = f.vars[0].tp`), a `&` link, a view of a record that holds
    ///   the destination (loft#2397);
    /// * the destination's own root reached through an element step that may be the same
    ///   element — another index variable, or an index the statement cannot name
    ///   (`f.vars[j].tp`, `f.vars[i * 1].tp` for the destination `f.vars[i].tp`);
    /// * under `=`, a PREFIX of the destination's place handed to a loft function — `tp(f, 0)`,
    ///   `g(f.vars)`, `h(f.vars[j])` for the destination `f.vars[i].tp` — through which the
    ///   callee reads the destination under its parameter's name (loft#2678).  The prefix is
    ///   compared as the element steps are, so an index the statement cannot name
    ///   (`f.vars[p.i].tp`) is a prefix of every element.  Only `=` detaches the field before
    ///   the build (`@FR-O-Detach`); a `+=` keeps it, and its record literal's field values
    ///   are staged ahead of the mint (`stage_append_fields`).  A primitive is the
    ///   construction's own machinery (`keyed_entry_ints` writes the entry), not a read.
    ///
    /// A construction slot (an inline-ref element) is the build's own record, not a read.
    /// Over-wide costs a temp or a buffer, never a wrong answer: a sibling element read
    /// through a view (`w = f.vars[1]`) is staged although it is not the destination.
    /// `false` for a bare variable destination, whose build reads go through
    /// `comprehension_reads_target` and the `&` link partners.
    pub(crate) fn reads_destination_by_another_name(
        &self,
        dest: &Value,
        in_t: &Type,
        parts: &[&Value],
    ) -> bool {
        if matches!(dest.unspan(), Value::Var(_)) {
            return false;
        }
        let Some((root, steps)) = self.loose_place(dest) else {
            return false;
        };
        let mut base = vec![root];
        base.extend(self.vars.viewed_by(root));
        // Through the deps of EVERY bind a local had on this pass, not only its type's: a call
        // rebind clears the type's list (`@FR-O-Witness`), and a path that skips the rebind —
        // a loop run no times, an arm not taken — still reaches this write with the earlier
        // view.  `c = h.v[0] ?? d; while k > 0 { c = f(c) }; h.v = [x, c]` built the literal
        // into the field after its clear and read `c` there (`@FR-B-Copy`).
        let mut aliases = self.vars.views_of_any_bind(&base);
        aliases.extend(base.into_iter().filter(|v| *v != root));
        // What a view of the destination holds: the vector itself, and — for a record
        // element — one of its elements.  A local whose type can hold neither names some
        // other place of the same root (`for a in d.src { d.out += [T { name: a }] }`).
        let mut goals = vec![Type::Vector(Box::new(in_t.clone()), Deps::none())];
        if !crate::data::is_scalar(in_t) && !matches!(in_t.base(), Type::Text(_)) {
            goals.push(in_t.clone());
        }
        aliases.retain(|v| {
            !self.vars.is_inline_ref(*v)
                && crate::data::type_may_hold(&self.data, self.vars.tp(*v), &goals)
        });
        let compatible = |a: &Option<PlaceStep>, b: &Option<PlaceStep>| match (a, b) {
            (Some(PlaceStep::Field(x)), Some(PlaceStep::Field(y)))
            | (Some(PlaceStep::Capture(x)), Some(PlaceStep::Capture(y)))
            | (Some(PlaceStep::ElemConst(x)), Some(PlaceStep::ElemConst(y))) => x == y,
            (Some(PlaceStep::Member(x)), Some(PlaceStep::Member(y))) => x == y,
            (Some(PlaceStep::Field(_) | PlaceStep::Capture(_) | PlaceStep::Member(_)), _)
            | (_, Some(PlaceStep::Field(_) | PlaceStep::Capture(_) | PlaceStep::Member(_))) => {
                false
            }
            // Two element steps, at least one by a variable or an unnamed index.
            _ => true,
        };
        let exact =
            |s: &[Option<PlaceStep>]| s == steps.as_slice() && s.iter().all(Option::is_some);
        let loft_fn = |d: u32| {
            let def = self.data.def(d);
            let def_body = self.data.body(d);
            !def.name().starts_with("Op")
                && (!matches!(def_body.code(), Value::Null) || def.rust().is_empty())
        };
        // A function argument naming a place that may hold the destination: a prefix of it.
        // An EXACT prefix of a destination named in full, inside a part that is itself a
        // loft call answering a scalar or a record, is the read `snapshot_read_destination`
        // stages that part for (`reads_through`), so it is left to that.
        let replaces = self.assign_replaces;
        let named = steps.iter().all(Option::is_some);
        let staged_elem = !matches!(in_t.base(), Type::Vector(_, _));
        let prefix = |a: &Value, staged: bool| {
            replaces
                && self.loose_place(a).is_some_and(|(r, s)| {
                    r == root
                        && s.len() < steps.len()
                        && s.iter().zip(&steps).all(|(a, b)| compatible(a, b))
                        && !(staged && named && s.iter().zip(&steps).all(|(a, b)| a == b))
                })
        };
        parts.iter().any(|p| {
            let staged = staged_elem && matches!(p.unspan(), Value::Call(d, _) if loft_fn(*d));
            p.any_node(&mut |n| match n {
                Value::Var(x) | Value::TupleGet(x, _) => aliases.contains(x),
                Value::Call(d, args) if loft_fn(*d) && args.iter().any(|a| prefix(a, staged)) => {
                    true
                }
                Value::CallRef(_, args) if args.iter().any(|a| prefix(a, staged)) => true,
                _ => self.loose_place(n).is_some_and(|(r, s)| {
                    r == root
                        && s.len() == steps.len()
                        && s.iter().zip(&steps).all(|(a, b)| compatible(a, b))
                        && !exact(&s)
                }),
            })
        })
    }

    /// § V-w — may this literal part be hoisted into a pre-build temp?  Primitives (a
    /// `#rust`-bodied op with no loft body) and `#pure` functions cannot reach the
    /// destination to mutate it; anything else — a user call, a fn-ref, a `par` — keeps
    /// the snapshot, whose copy pins the pre-statement state whatever the call does.
    fn literal_part_hoistable(&self, part: &Value) -> bool {
        !part.any_node(&mut |n| match n {
            Value::CallRef(_, _) | Value::FnRef(_, _, _) | Value::Parallel(_) | Value::Yield(_) => {
                true
            }
            Value::Call(d, _) => {
                let Some(def) =
                    ((*d as usize) < self.data.definitions.len()).then(|| self.data.def(*d))
                else {
                    return true;
                };
                let primitive =
                    matches!(self.data.body(*d).code, Value::Null) && !def.rust().is_empty();
                !(primitive || def.purity == crate::data::Purity::Pure)
            }
            _ => false,
        })
    }

    /// The hidden return buffer a vector-returning call answers a VIEW of: the argument in
    /// the callee's hidden vector attribute, when the declared return depends on nothing
    /// else.  `None` when the return also borrows a visible parameter — such an answer is
    /// not the buffer's, and a temp typed as the buffer's view would misname what it holds.
    fn call_retbuf(&self, part: &Value) -> Option<u16> {
        let Value::Call(d, args) = part.unspan() else {
            return None;
        };
        let def = self.data.def(*d);
        let Type::Vector(_, deps) = def.returned().base() else {
            return None;
        };
        let attrs = def.attributes();
        if deps
            .as_attr_indices()
            .iter()
            .any(|&i| attrs.get(i as usize).is_none_or(|a| !a.hidden))
        {
            return None;
        }
        attrs.iter().enumerate().find_map(|(i, a)| {
            if !a.hidden || !matches!(a.typedef.base(), Type::Vector(_, _)) {
                return None;
            }
            match args.get(i).map(Value::unspan) {
                Some(Value::Var(b)) => Some(*b),
                _ => None,
            }
        })
    }

    /// § V-w — does `part` mention variable `v`, through a `Var` node or any of the
    /// variants that carry a var number outside one (`Set`, `TupleGet`, `TuplePut`,
    /// `Iter`, `CallRef`)?
    fn mentions_var(part: &Value, v: u16) -> bool {
        part.any_node(&mut |n| match n {
            Value::Var(w) | Value::Set(w, _) | Value::TuplePut(w, _, _) => *w == v,
            Value::TupleGet(w, _) => *w == v,
            Value::CallRef(w, _) => *w == v,
            _ => false,
        })
    }

    /// Is `n` a call of a loft function given the holder of `place` — a prefix of it, `b` or
    /// `&b` for `b.ints` (`&b` lowers to `OpCreateStack(b)`)?  The callee reaches the place
    /// through it, and no read of the place stands in the caller to say so.  A call through a
    /// function value may too ([`Self::closure_may_reach`]), and so may one that is handed a
    /// closure, which it can call.
    fn gives_holder_to_a_call(&self, n: &Value, place: &(u16, Vec<PlaceStep>)) -> bool {
        match n.unspan() {
            Value::Call(d, args) => {
                !self.data.def(*d).name().starts_with("Op")
                    && args.iter().any(|a| {
                        self.is_holder_of(a, place)
                            || self.is_closure_value(a) && self.closure_may_reach(place.0, true)
                    })
            }
            Value::CallRef(_, args) => {
                self.closure_may_reach(place.0, true)
                    || args.iter().any(|a| self.is_holder_of(a, place))
            }
            _ => false,
        }
    }

    /// Is `a` a function value that may carry captures: a local or parameter of a function type,
    /// or a lambda written here with the record of what it captured?
    fn is_closure_value(&self, a: &Value) -> bool {
        match a.unspan() {
            Value::Var(v) => matches!(self.vars.tp(*v).base(), Type::Function(..)),
            Value::FnRef(_, clos, _) => *clos != u16::MAX,
            Value::Block(b) => b.operators.last().is_some_and(|t| self.is_closure_value(t)),
            Value::Insert(ops) => ops.last().is_some_and(|t| self.is_closure_value(t)),
            _ => false,
        }
    }

    /// May a function value called here reach what the local `root` holds?  A closure of this
    /// function that captured it does, or one that captured what `root` views; the caller of a
    /// parameter may have captured its argument (`param`).  Nothing else can: a local that owns
    /// its value and was never captured is reached by its name alone.
    ///
    /// Asked for a WRITE, `param` is false: a value kept against a closure the caller made that
    /// writes this function's argument is a copy of the whole vector, which `items += [f(x)]` in
    /// a loop would pay on every pass.
    fn closure_may_reach(&self, root: u16, param: bool) -> bool {
        self.vars.is_captured(root)
            || param && self.vars.is_argument(root)
            || self
                .vars
                .tp(root)
                .depend()
                .into_iter()
                .any(|d| !self.vars.label(d).starts_with("__"))
    }

    /// [`crate::lexer::Lexer::peek_chain_gives_to_a_call`], a local's name being a function
    /// value's.
    fn chain_gives_to_a_call(&mut self) -> bool {
        let vars = &self.vars;
        self.lexer.peek_chain_gives_to_a_call(|name| {
            vars.name_exists(crate::variables::VarName::written(name))
        })
    }

    /// Is `a`, or what `&a` refers to, a proper prefix of `place`?
    fn is_holder_of(&self, a: &Value, place: &(u16, Vec<PlaceStep>)) -> bool {
        let handed = match a.unspan() {
            Value::Call(op, inner)
                if inner.len() == 1 && *op == self.data.def_nr("OpCreateStack") =>
            {
                &inner[0]
            }
            _ => a,
        };
        self.field_place(handed).is_some_and(|p| {
            p.0 == place.0 && p.1.len() < place.1.len() && place.1.starts_with(&p.1)
        })
    }

    /// Whether a part of a literal built for `dest` may WRITE `dest`: the destination — the
    /// variable or a vector-linked partner of it, or the field's place, or a prefix of that
    /// place — is an argument of a call that is not a primitive or `#pure`, at a parameter
    /// that is not `const` (`value_const`, C124), or of a call through a function value.  A
    /// read anywhere else is no write.  `false` for a field whose place cannot be named: the
    /// callers then keep the snapshot, which is what they did for it before.
    fn literal_part_may_write_destination(
        &self,
        vec: u16,
        dest: &Value,
        is_field: bool,
        parts: &[&Value],
    ) -> bool {
        let field_place = match dest.unspan() {
            Value::Var(_) => None,
            _ if is_field => match self.field_place(dest) {
                Some(p) => Some(p),
                None => return false,
            },
            _ => self.field_place(dest),
        };
        let mut names = vec![vec];
        names.extend(self.vector_link_partner_vars(vec));
        let names_dest = |n: &Value| match &field_place {
            Some(place) => {
                self.field_place(n).is_some_and(|p| p == *place)
                    || match n {
                        Value::Call(d, args) if !self.data.def(*d).name().starts_with("Op") => {
                            args.iter().any(|a| {
                                self.field_place(a).is_some_and(|p| {
                                    p.0 == place.0
                                        && p.1.len() < place.1.len()
                                        && place.1.starts_with(&p.1)
                                })
                            })
                        }
                        _ => false,
                    }
            }
            None => names.iter().any(|v| Self::mentions_var(n, *v)),
        };
        parts.iter().any(|part| {
            part.any_node(&mut |n| match n {
                Value::Call(d, args) => {
                    let def = self.data.def(*d);
                    let def_body = self.data.body(*d);
                    let params = def.attributes();
                    // (A keyed lookup has no `#rust` body, the generators write it; it only reads.)
                    let primitive = matches!(def_body.code(), Value::Null)
                        && (!def.rust().is_empty() || def.name() == "OpGetRecord");
                    !(primitive || def.purity == crate::data::Purity::Pure)
                        && args.iter().enumerate().any(|(i, a)| {
                            params.get(i).is_none_or(|p| !p.value_const)
                                && (a.any_node(&mut |m| names_dest(m))
                                    || field_place
                                        .as_ref()
                                        .is_some_and(|place| self.is_holder_of(a, place)))
                        })
                }
                Value::CallRef(_, args) => {
                    field_place
                        .as_ref()
                        .is_some_and(|place| self.closure_may_reach(place.0, false))
                        || args.iter().any(|a| {
                            a.any_node(&mut |m| names_dest(m))
                                || field_place
                                    .as_ref()
                                    .is_some_and(|place| self.is_holder_of(a, place))
                        })
                }
                _ => false,
            })
        })
    }

    /// `@FR-E-Asgn-Compound` — does a part of a literal built for the field `dest` give the
    /// field's holder to a call (`t.rs += [R { n: held(t) }]`) where the parts cannot all be
    /// evaluated ahead of the build?  The callee reads the field itself, `const` or not, so no
    /// copy of the field stands in for it: the literal is built in a buffer of its own.
    fn unstaged_part_gives_holder(
        &self,
        dest: &Value,
        is_field: bool,
        in_t: &Type,
        parts: &[&Value],
    ) -> bool {
        if !is_field || crate::data::is_scalar(in_t) || matches!(in_t.base(), Type::Text(_)) {
            return false;
        }
        let Some(place) = self.field_place(dest) else {
            return false;
        };
        let gives = |p: &Value| p.any_node(&mut |n| self.gives_holder_to_a_call(n, &place));
        let names =
            |p: &Value| p.any_node(&mut |n| self.field_place(n).is_some_and(|q| q == place));
        parts.iter().any(|p| gives(p))
            && parts
                .iter()
                .any(|p| !self.stages_as_a_call(p, in_t) && (gives(p) || names(p)))
    }

    /// Is `part`, an element of type `in_t`, a call whose answer a temp can hold ahead of the
    /// build ([`Self::stage_literal_parts`])?
    fn stages_as_a_call(&self, part: &Value, in_t: &Type) -> bool {
        matches!(part.unspan(), Value::Call(_, _))
            && match in_t.base() {
                Type::Vector(_, _) => self.call_retbuf(part).is_some(),
                Type::Reference(_, _) | Type::Enum(_, true, _) => true,
                _ => false,
            }
    }

    /// `@FR-E-Asgn-Compound` — is every part of a literal a value of its own, which a temp holds
    /// from its evaluation to the append: a scalar or a text, or the answer of a call that
    /// borrows nothing it was given?  A borrowed answer names a record a later part may change.
    /// Each temp has a place in the frame, so a long literal is built apart, and so is one whose
    /// elements run a hook at their end.
    fn parts_are_own_values(&self, in_t: &Type, parts: &[Value]) -> bool {
        parts.len() <= STAGED_PARTS
            && crate::keys::append_staging_enabled()
            && (crate::data::is_scalar(in_t)
                || matches!(in_t.base(), Type::Text(_))
                || !self.data.type_owns_droppable_anywhere(in_t)
                    && parts.iter().all(|p| {
                        self.stages_as_a_call(p, in_t)
                            && matches!(p.unspan(), Value::Call(d, _) if {
                                let def = self.data.def(*d);
                                let params = def.attributes();
                                !def.name().starts_with("Op")
                                    && !def.returned_ref
                                    && def.returned().depend().iter().all(|&a| {
                                        params.get(usize::from(a)).is_some_and(|p| p.hidden)
                                    })
                            })
                    }))
    }

    /// `@FR-E-Asgn-Compound` — may a call in `parts` change the collection `dest` through a name
    /// this function does not see: the caller's closure behind a function value, or another
    /// argument that holds the same collection?  An element made in its place before such a call
    /// is written into a block the collection has left.  Only a destination the caller can reach (an
    /// argument, a capture, a view) has another name.  An element that is a record of its own is
    /// made before the call; a number or a text is evaluated before it is pushed, so there only
    /// the parts behind the first one meet an element already pushed.
    fn written_by_another_name(
        &self,
        vec: u16,
        dest: &Value,
        is_var: bool,
        is_field: bool,
        in_t: &Type,
        parts: &[Value],
    ) -> bool {
        if parts.len() < 2 && (crate::data::is_scalar(in_t) || matches!(in_t.base(), Type::Text(_)))
        {
            return false;
        }
        let root = if is_field {
            self.literal_dest_root(dest)
        } else {
            (is_var && vec != u16::MAX).then_some(vec)
        };
        let Some(root) = root.filter(|r| self.closure_may_reach(*r, true)) else {
            return false;
        };
        let goals = [
            Type::Vector(Box::new(in_t.clone()), Deps::none()),
            in_t.clone(),
        ];
        // What reaches the same collection: a function value, whose captures no type shows, or a
        // value whose type can hold it.  A local that owns its value holds one of its own.
        let may_name_it = |a: &Value, tp: &Type| {
            matches!(tp.base(), Type::Function(..))
                || (a
                    .base_var()
                    .is_none_or(|v| v == root || self.closure_may_reach(v, true))
                    && crate::data::type_may_hold(&self.data, tp, &goals))
        };
        parts.iter().any(|part| {
            part.any_node(&mut |n| match n {
                Value::CallRef(..) => true,
                Value::Call(d, args) => {
                    let def = self.data.def(*d);
                    let params = def.attributes();
                    !def.name().starts_with("Op")
                        && def.purity != crate::data::Purity::Pure
                        && args
                            .iter()
                            .zip(params)
                            .any(|(a, p)| !p.value_const && !p.hidden && may_name_it(a, &p.typedef))
                }
                _ => false,
            })
        })
    }

    /// Does staging the scalar and text values of `parts` (`stage_append_fields`) take every
    /// program call they make, and every read of the destination's `root`, ahead of the first
    /// element?  Not where a record or a list value makes one, or a part is built outside the
    /// element: those lists are built apart.
    fn staging_takes_every_call(&self, elm: u16, root: Option<u16>, parts: &[Value]) -> bool {
        let waits = |v: &Value| {
            v.any_node(&mut |n| match n {
                Value::CallRef(..) => true,
                Value::Var(x) => root == Some(*x),
                Value::Call(d, _) => !self.data.def(*d).name().starts_with("Op"),
                _ => false,
            })
        };
        crate::keys::append_staging_enabled()
            && parts.iter().all(|part| {
                let Value::Insert(steps) = part else {
                    return false;
                };
                steps.iter().all(|step| {
                    let Value::Call(d, args) = step.unspan() else {
                        return !waits(step);
                    };
                    let params = self.data.def(*d).attributes();
                    self.data.def(*d).name().starts_with("Op")
                        && args.iter().enumerate().all(|(i, a)| {
                            !waits(a)
                                || !a.reads_var(elm)
                                    && params.get(i).is_some_and(|p| {
                                        !p.constant
                                            && (crate::data::is_scalar(&p.typedef)
                                                || matches!(p.typedef.base(), Type::Text(_)))
                                    })
                        })
                })
            })
    }

    /// The snapshot a collection build takes of a destination it READS, so its reads resolve
    /// through what the destination held when the statement began.
    ///
    /// `(I-Comp)` says a build reads what its destination held when the statement BEGAN, never
    /// the result being built, whichever part does the reading and however many times the
    /// statement runs.  A LITERAL is the same build without the loop and is held to the same
    /// sentence.  Building THROUGH the destination breaks it the moment the destination is
    /// detached — the `=` repoint (`vector_db`), a field's `OpClearVector` — or grown (`+=`):
    /// every read inside the parts then resolves through the empty or partially-built result,
    /// so `v = [v[1], v[0]]` answered `[0, 0]` and `v += [len(v), len(v)]` appended `2, 3`.
    /// Enforces @FR-O-Detach: the detach is sequenced AFTER every read of the destination by
    /// the value being built — here by hoisting those reads onto a copy taken before the
    /// first write, which is the same hoist the comprehension's deferred repoint already made
    /// for its own five parts.
    ///
    /// Returns the ops that take the snapshot — to run BEFORE anything detaches or grows the
    /// destination — having renamed every read of the destination in `parts` to the snapshot.
    /// Flat ops, not a block: the snapshot temp is read by the build's own parts, and a block
    /// would scope its `let` away from them on `--native`.  A literal puts them at the HEAD of
    /// its ops and records their count in [`Parser::build_snapshot_len`], which the sites that
    /// insert a detach at the head of a build's ops read as their insertion point.  `None`
    /// when nothing reads the destination, and always on pass 1: the snapshot is a pass-2
    /// temp like every other materialising temp here.
    ///
    /// Two destinations are left alone.  A KEYED one: its literal is built THROUGH it by
    /// construction (loft#703) and a vector copy is not its kind.  And a field reached through
    /// an ELEMENT (`xs[i].items`), which [`Self::field_place`] cannot name — the root-variable
    /// fallback `comprehension_needs_own_buffer` takes is over-wide (a sibling field matches),
    /// so renaming on it would redirect reads of the sibling too.
    // Eight parameters: the destination in every spelling the two call sites hold (number,
    // node, var/field flags), the element type, the parts, and which lowering is asking —
    // a struct would name the bundle once for two callers.
    #[allow(clippy::too_many_arguments)]
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn snapshot_read_destination(
        &mut self,
        vec: u16,
        dest: &Value,
        is_var: bool,
        is_field: bool,
        in_t: &Type,
        parts: &mut [&mut Value],
        literal: bool,
    ) -> Option<Vec<Value>> {
        // A keyed destination, in either spelling, takes no copy: a field did, and the reads
        // renamed onto it looked a key up in a plain vector as if it were the hash (loft#2008).
        // Its literal's reads are staged ahead of the first element instead
        // (`build_vector_list`, `(E-Asgn-Compound)`).
        if self.first_pass || self.keyed_destination(vec, dest) {
            return None;
        }
        let scalar_elem = crate::data::is_scalar(in_t) || matches!(in_t.base(), Type::Text(_));
        // A part that reads the destination under ANOTHER name — a local viewing it, or its
        // root through an index that may be the same element (loft#2397) — names no place the
        // snapshot's rename can redirect, and the field's clear runs before the build: the
        // read saw the emptied field.  `(E-Asgn-Compound)` reduces the right-hand side
        // before the write, so every part is evaluated into a temp ahead of the clear, as a
        // part that may write the destination already is.  A SCALAR or TEXT element only: a
        // record element is built, and its literal takes a buffer of its own instead
        // (`parse_vector`, `comprehension_needs_own_buffer`).  @FR-O-Detach
        if literal && scalar_elem && crate::keys::append_staging_enabled() {
            let ro: Vec<&Value> = parts.iter().map(|p| &**p).collect();
            if self.reads_destination_by_another_name(dest, in_t, &ro) {
                return Some(self.stage_literal_parts(in_t, parts, true));
            }
        }
        // Any destination that is not a bare VARIABLE is named by its PLACE, whether the
        // caller called it a field or not.  A CAPTURED collection is neither a variable nor a
        // field — a closure reaches it through `OpGetDbRef(__closure, <offset>)` — so gating
        // the place on `is_field` left it with no read test at all and the build read its own
        // emptied result (loft#1391).  A field whose place cannot be named still declines, as
        // it did.
        let field_place = match dest.unspan() {
            Value::Var(_) => None,
            _ if is_field => Some(self.field_place(dest)?),
            _ => self.field_place(dest),
        };
        // A place PREFIX handed to a function — `tp(v, 0)` for the destination `v.vars[0].td` —
        // lets the callee read the destination through it, which no rename can redirect: such
        // a part is a read, and only staging below carries it (loft#2335).  A prefix handed to a
        // `&` parameter — `grow(b)` for `b.v`, lowered to `OpCreateStack(b)` — is the same
        // hand-over, and its callee may write the destination too.  @FR-E-Asgn
        let reads_through = |this: &Self, n: &Value| {
            field_place
                .as_ref()
                .is_some_and(|place| this.gives_holder_to_a_call(n, place))
        };
        let reads = {
            let ro: Vec<&Value> = parts.iter().map(|p| &**p).collect();
            match &field_place {
                Some(place) => ro.iter().any(|v| {
                    v.any_node(&mut |n| {
                        self.field_place(n).is_some_and(|p| p == *place) || reads_through(self, n)
                    })
                }),
                None => {
                    self.comprehension_reads_target(vec, is_var, &ro)
                        || self
                            .comprehension_needs_own_buffer(vec, dest, is_var, is_field, in_t, &ro)
                }
            }
        };
        if !reads {
            return None;
        }
        // `(E-Asgn-Compound)` — a literal's right-hand side is reduced, left to right and
        // with its effects, BEFORE anything is appended.  A part that hands the destination to
        // a call the destination may be WRITTEN by is therefore not a read the snapshot can
        // carry: renamed onto the copy, the call grew the copy, and its element was lost
        // (`v += [f(v)]` with `f` appending to `v` kept one element of two).  Every part is
        // evaluated into a temp instead, in source order, against the destination itself —
        // the same staging `stage_append_fields` gives a record literal's fields.  A RECORD
        // part that is a call is evaluated into a result temp the same way, ahead of the
        // element's mint: built into the element (§ V-d) it met a container its own call had
        // grown.  A record part of any other shape that names the destination — a record
        // literal reading it — keeps the snapshot, whose reads it needs under `=`.
        // A struct-enum is a heap record exactly as a struct is (`Type::heap_def_nr`).
        let record_elem = matches!(
            in_t.base(),
            Type::Reference(_, _) | Type::Enum(_, true, _) | Type::Vector(_, _)
        );
        if literal && crate::keys::append_staging_enabled() && (scalar_elem || record_elem) {
            let mut names = vec![vec];
            names.extend(self.vector_link_partner_vars(vec));
            let names_dest = |this: &Self, n: &Value| match &field_place {
                Some(place) => {
                    this.field_place(n).is_some_and(|p| p == *place) || reads_through(this, n)
                }
                None => names.iter().any(|v| Self::mentions_var(n, *v)),
            };
            let writes = {
                let ro: Vec<&Value> = parts.iter().map(|p| &**p).collect();
                self.literal_part_may_write_destination(vec, dest, is_field, &ro)
            };
            // Every record or vector part that names the destination must be a call for the
            // staging to carry it; any other shape keeps the snapshot.
            let stageable = scalar_elem
                || parts.iter().all(|p| {
                    self.stages_as_a_call(p, in_t) || !p.any_node(&mut |n| names_dest(self, n))
                });
            // A RECORD part that is a call naming the destination is staged whether or not
            // the call may write it: the snapshot cannot carry a read made inside the callee
            // through a place prefix, and the temps a call's arguments are lifted into outlive
            // a snapshot the scope pass releases at the build (loft#2335).
            let record_call_reads = record_elem
                && parts.iter().any(|p| {
                    matches!(p.unspan(), Value::Call(_, _))
                        && p.any_node(&mut |n| names_dest(self, n))
                });
            // Any element type: a read through a place prefix is the callee's, so only an
            // evaluation before the build sees what the destination held.
            let prefix_reads = parts
                .iter()
                .any(|p| p.any_node(&mut |n| reads_through(self, n)));
            if (writes || record_call_reads || prefix_reads) && stageable {
                return Some(self.stage_literal_parts(in_t, parts, scalar_elem));
            }
        }
        // @PLN157 § V-w — a LITERAL's reads ride TEMPS instead of the whole-vector
        // snapshot where a temp provably carries them: (I-Comp)'s sentence — every read
        // sees what the destination held when the statement BEGAN — is met by evaluating
        // each reading part ONCE, before anything grows or detaches the destination.
        // The snapshot was O(len) per execution, which made the prefix-sum accumulator
        // `cum += [cum[len(cum) - 1]? + d]` quadratic in the element count (the
        // `lock_curved` row's copy class).  The temp route is an under-approximation on
        // purpose: a bare unlinked VARIABLE destination (a field's or a capture's place
        // rename stays on the snapshot), a SCALAR element type (a record part is built,
        // not evaluated), and parts whose calls are all primitives or `#pure` — a user
        // call could mutate the destination through a capture or a `&`, and the ORDER of
        // its effects against the appends is the snapshot's to keep.  The comprehension
        // lowering never reaches this branch: its reads repeat per iteration and only the
        // snapshot carries them.
        if literal
            && field_place.is_none()
            && is_var
            && vec != u16::MAX
            && self.vector_link_partner_vars(vec).is_empty()
            && matches!(
                in_t.base(),
                Type::Integer(_) | Type::Float | Type::Single | Type::Boolean | Type::Character
            )
            && parts.iter().all(|part| self.literal_part_hoistable(part))
        {
            let mut temps: Vec<Value> = Vec::new();
            for part in parts.iter_mut() {
                if !Self::mentions_var(part, vec) {
                    continue;
                }
                let (held, part) = Self::repeat_count(part);
                let tmp_tp = if held { &crate::data::I32 } else { in_t };
                let tmp = self.create_unique("build_val", tmp_tp);
                self.vars.defined(tmp);
                temps.push(crate::data::v_set(
                    tmp,
                    std::mem::replace(part, Value::Var(tmp)),
                ));
            }
            if !temps.is_empty() {
                return Some(temps);
            }
            return None;
        }
        let src_tp = Type::Vector(Box::new(in_t.clone()), Deps::none());
        let src = self.create_unique("build_src", &src_tp);
        self.vars.defined(src);
        let mut snap = self.vector_db(in_t, src);
        let elem_tp = self.append_elem_tp(in_t);
        snap.push(self.cl(
            "OpAppendVector",
            &[Value::Var(src), dest.clone(), Value::Int(elem_tp)],
        ));
        // Reads only: the build's WRITES are emitted from `vec` / `dest` after this, so the
        // rename cannot redirect an append.
        if let Some(place) = field_place {
            // A field is appended to by `+=` and replaced by `=` (`assign_replaces`).
            let appending = !self.assign_replaces;
            let is_dest = |n: &Value| self.field_place(n).is_some_and(|p| p == place);
            for part in parts.iter_mut() {
                let mut rename = |part: &mut Value| {
                    part.map_nodes(&mut |n| {
                        if is_dest(n) {
                            *n = Value::Var(src);
                        }
                    });
                };
                if appending {
                    self.rename_reads_keeping_ref_places(part, &is_dest, &mut rename);
                } else {
                    rename(part);
                }
            }
        } else {
            // A `&` link shares the destination's store, so a read spelled through the link
            // is a read of the same place and has to be redirected with the destination's
            // own — `b = [(r[2] ?? 0), (r[0] ?? 0)]` under `r = &b`.  Renaming only the
            // destination's name left those reads pointing at the store the build is about
            // to clear, and the literal answered zeros.
            let mut names = vec![vec];
            names.extend(self.vector_link_partner_vars(vec));
            // An APPEND keeps its destination's records where they are, so a `&` into the
            // destination names that record and not the snapshot's copy of it.
            let appending = !(vec == self.assign_target && self.assign_replaces);
            for name in names {
                for part in parts.iter_mut() {
                    let mut rename =
                        |part: &mut Value| crate::parser::collections::rename_var(part, name, src);
                    if appending {
                        let is_dest = |n: &Value| matches!(n, Value::Var(v) if *v == name);
                        self.rename_reads_keeping_ref_places(part, &is_dest, &mut rename);
                    } else {
                        rename(part);
                    }
                }
            }
        }
        Some(snap)
    }

    /// `@FR-O-Detach` for a build in a buffer of its OWN whose value a loop assigns to a local
    /// it reads (`v = [f(v)]`, `v = if c { w[0..len(v)] } else { w }`).  The buffer is one per
    /// site, so from the second pass on it is the store the local was left naming, and the
    /// build's mint empties it ahead of the read.  Answers the ops that take the reads before
    /// the mint ([`Self::snapshot_read_destination`]), with `parts` reading what they hold;
    /// none outside a loop, where the site runs once.  `LOFT_NO_LOOP_BUILD_SNAPSHOT=1` answers
    /// none.
    pub(crate) fn snapshot_replaced_local(
        &mut self,
        in_t: &Type,
        parts: &mut [&mut Value],
        literal: bool,
    ) -> Vec<Value> {
        let target = self.assign_target;
        if self.first_pass
            || self.vars.loop_depth() == 0
            || target >= self.vars.count()
            || !crate::keys::loop_build_snapshot()
        {
            return Vec::new();
        }
        let reads = {
            let ro: Vec<&Value> = parts.iter().map(|p| &**p).collect();
            self.comprehension_reads_target(target, true, &ro)
        };
        let Type::Vector(held, _) = self.vars.tp(target).base().clone() else {
            return Vec::new();
        };
        if !reads {
            return Vec::new();
        }
        let scalar = crate::data::is_scalar(in_t) || matches!(in_t.base(), Type::Text(_));
        if literal && scalar {
            return self.stage_literal_parts(in_t, parts, true);
        }
        self.snapshot_read_destination(
            target,
            &Value::Var(target),
            true,
            false,
            &held,
            parts,
            literal,
        )
        .unwrap_or_default()
    }

    /// A part of a literal as the value a temp may hold ahead of the build, and whether it is the
    /// COUNT of a repeat: `[x; n]` carries `n` as a `Return` node behind `x`, a mark for the
    /// build and no statement, so only what it holds is taken out of it.
    fn repeat_count(part: &mut Value) -> (bool, &mut Value) {
        if !matches!(part.unspan(), Value::Return(_)) || crate::keys::repeat_count_is_a_statement()
        {
            return (false, part);
        }
        match part.unspan_mut() {
            Value::Return(count) => (true, count),
            other => (false, other),
        }
    }

    /// `(E-Asgn-Compound)` for a literal: evaluate each non-constant part into a temp, in
    /// source order, and hand back the ops that do it — to run before the build writes the
    /// destination.  A SCALAR or TEXT part is held by value; a record part only when it is a
    /// call, whose answer the temp holds as a local bound from the call would: a record it
    /// OWNS (the scope pass frees it, and the call's buffer where distinct), a vector as a
    /// VIEW of the call's buffer.  Any other record part keeps its place.
    fn stage_literal_parts(
        &mut self,
        in_t: &Type,
        parts: &mut [&mut Value],
        scalar_elem: bool,
    ) -> Vec<Value> {
        let constant = |p: &Value| {
            matches!(
                p.unspan(),
                Value::Int(_)
                    | Value::Long(_)
                    | Value::Float(_)
                    | Value::Single(_)
                    | Value::Boolean(_)
                    | Value::Text(_)
                    | Value::Null
            )
        };
        let mut temps: Vec<Value> = Vec::new();
        for part in parts.iter_mut() {
            let (is_count, part) = Self::repeat_count(part);
            if constant(part) {
                continue;
            }
            if is_count {
                let tmp = self.vars.work_refs(&crate::data::I32, &mut self.lexer);
                self.change_var_type(tmp, &crate::data::I32);
                temps.push(crate::data::v_set(
                    tmp,
                    std::mem::replace(part, Value::Var(tmp)),
                ));
            } else if scalar_elem {
                let tmp = self.vars.work_refs(in_t, &mut self.lexer);
                self.change_var_type(tmp, in_t);
                temps.push(crate::data::v_set(
                    tmp,
                    std::mem::replace(part, Value::Var(tmp)),
                ));
            } else if matches!(part.unspan(), Value::Call(_, _)) {
                let tp = match (in_t.base(), self.call_retbuf(part)) {
                    (Type::Vector(elem, _), Some(buf)) => {
                        Type::Vector(elem.clone(), Deps::frame1(buf))
                    }
                    _ => in_t.clone(),
                };
                // (A record without text or lists is copied flat, or never leaves the C stack.)
                let gives_away = self.call_gives_away_its_store(part)
                    && in_t
                        .base()
                        .heap_def_nr()
                        .is_some_and(|d| self.database.owns_heap(self.data.def(d).known_type()));
                let tmp = self.vars.work_refs_p2(&tp, &mut self.lexer);
                if gives_away {
                    self.staged_answers.push(tmp);
                }
                temps.push(crate::data::v_set(
                    tmp,
                    std::mem::replace(part, Value::Var(tmp)),
                ));
            }
        }
        temps
    }

    /// loft#2163 — the snapshot rename of an APPEND, sparing the place a `reference<T>` field
    /// is set to.
    ///
    /// `(H-RefSet)` makes a pointer field name the record of the place it is assigned
    /// (`OpSetDbRef(holder, pos, <place>)`), and `(H-LongRef)` gives every element of a
    /// reference target's collection a record of its own, which growing the collection does
    /// not move.  So in `nodes += [N { c: &nodes[len(nodes) - 1] }]` the field names a record
    /// of `nodes`.  Renamed onto the snapshot with every other read, it named the SNAPSHOT's
    /// copy instead, and the snapshot is minted again on the next pass of a loop, which
    /// removes its records: the interpreter read null (H-Removed) and `--native` read the
    /// freed record, for every node but the last, silently.
    ///
    /// Only the place's ROOT is spared — the destination at the end of the chain of element and
    /// field steps, `is_dest` saying which node that is (a variable, or a field place such as
    /// `h.list`).  What the place READS to get there (the index, `len(nodes) - 1`) is a read like
    /// any other and still sees the snapshot, as `(I-Comp)` asks: `rename` runs over everything
    /// else.  A `=` replace detaches its destination, so it keeps the plain rename.
    fn rename_reads_keeping_ref_places(
        &self,
        part: &mut Value,
        is_dest: &dyn Fn(&Value) -> bool,
        rename: &mut dyn FnMut(&mut Value),
    ) {
        // A place step: its FIRST argument is the record or vector the step reads into.
        let steps: [u32; 5] = [
            "OpVectorRef",
            "OpVectorRefNullable",
            "OpGetVector",
            "OpGetVectorNullable",
            "OpGetField",
        ]
        .map(|n| self.data.def_nr(n));
        let set_ref = self.data.def_nr("OpSetDbRef");
        // Walks each pointer-field place down its steps to the destination and hands that
        // node to `at_root`.  The second walk meets the same places in the same order: the
        // rename changes what a place reads, never its steps.
        let walk = |part: &mut Value, at_root: &mut dyn FnMut(&mut Value) -> bool| {
            part.map_nodes(&mut |n| {
                let Value::Call(d, args) = n else { return };
                if *d != set_ref || args.len() < 3 {
                    return;
                }
                let mut at = &mut args[2];
                loop {
                    if at_root(at) {
                        break;
                    }
                    match at {
                        Value::Span(sp) => at = &mut sp.1,
                        Value::Call(op, step_args)
                            if steps.contains(op) && !step_args.is_empty() =>
                        {
                            at = &mut step_args[0];
                        }
                        _ => break,
                    }
                }
            });
        };
        // Out of the rename's way behind a placeholder no variable is, and back after it.
        let mut roots: std::collections::VecDeque<Value> = std::collections::VecDeque::new();
        walk(part, &mut |n| {
            if is_dest(n) {
                roots.push_back(std::mem::replace(n, Value::Var(u16::MAX)));
                true
            } else {
                false
            }
        });
        if roots.is_empty() {
            rename(part);
            return;
        }
        rename(part);
        walk(part, &mut |n| {
            if matches!(n, Value::Var(v) if *v == u16::MAX) {
                if let Some(root) = roots.pop_front() {
                    *n = root;
                }
                true
            } else {
                false
            }
        });
        debug_assert!(
            roots.is_empty(),
            "a pointer-field place lost its root in the rename"
        );
    }

    /// Does a comprehension being built into `vec` READ `vec` itself?
    ///
    /// `@FR-I-Comp` builds a comprehension into a FRESH
    /// result vector and hands that over, so the destination still holds the value it had
    /// while the source, the range bound, the `if` guard and the body are evaluated.
    /// Building straight into the destination — the `#501` watermark reuse — keeps that
    /// promise only while nothing in the loop reads the destination back.
    ///
    /// Answered for a whole-value `=` into a LOCAL only ([`Parser::assign_target`] with
    /// [`Parser::assign_replaces`]): that is the assignment which repoints the destination
    /// at a fresh store, and so the only one with a repoint to DEFER.  The other two
    /// destinations read their target the same way but are emptied — or grown — by a
    /// different site, so they take the fresh-buffer route instead
    /// ([`Parser::comprehension_needs_own_buffer`]).
    ///
    /// `parts` are the comprehension's evaluated pieces.  The read test is
    /// [`Value::reads_var`], whose over-approximation costs this caller a deferred
    /// repoint and never a wrong answer.
    pub(crate) fn comprehension_reads_target(
        &self,
        vec: u16,
        is_var: bool,
        parts: &[&Value],
    ) -> bool {
        is_var
            && vec != u16::MAX
            && vec == self.assign_target
            && self.assign_replaces
            && (parts.iter().any(|v| v.reads_var(vec)) || self.parts_read_a_vector_link(vec, parts))
    }

    /// Do these parts read the destination through a `&` LINK rather than by its own name?
    ///
    /// A vector link shares the source's `DbRef`, so `r = &a` makes `r` and `a` one place and
    /// `a = [for i in 0..r.len() { (r[i] ?? 0) * 2 }]` reads what it is assigning.
    /// `(I-Comp)` is stated over the PLACE, not the spelling — and the clear that empties the
    /// destination reaches the link too, so without this the loop reads an emptied vector and
    /// the build answers `[]`.
    fn parts_read_a_vector_link(&self, vec: u16, parts: &[&Value]) -> bool {
        self.vector_link_partner_vars(vec)
            .into_iter()
            .any(|pv| parts.iter().any(|v| v.reads_var(pv)))
    }

    /// The variables a `&` link makes one place with `vec` — the source of a link, or every
    /// link taken to a source.
    fn vector_link_partner_vars(&self, vec: u16) -> Vec<u16> {
        if vec == u16::MAX {
            return Vec::new();
        }
        let name = self.vars.name(vec).to_string();
        let Some(partners) = self.amp_vector_link_partners.get(&(self.context, name)) else {
            return Vec::new();
        };
        partners
            .iter()
            .map(|p| self.vars.var(crate::variables::VarName::written(p)))
            .filter(|v| *v != u16::MAX && *v != vec)
            .collect()
    }

    /// Does a comprehension need to be built into a BUFFER of its own, rather than through
    /// its destination?
    ///
    /// The other half of `I-Comp` beside [`Self::comprehension_reads_target`]. Two
    /// destinations read what they are being assigned and cannot be served by deferring a
    /// repoint, because neither HAS one to defer:
    ///
    /// * a struct FIELD (loft#1195) — the whole-vector field replace emits
    ///   `OpClearVector(s.v)` ahead of the comprehension's own ops, so the field is empty
    ///   before the loop reads it. `dest` is the field expression, and the comparison is by
    ///   EXPRESSION: reading a SIBLING field (`s.v = [for … s.w …]`) is correct today and
    ///   must keep its in-place build.
    /// * a compound `+=` into a local (loft#1196) — it appends into the destination's own
    ///   store, so a bound or source that reads the destination measures a length that the
    ///   loop itself is growing, and the loop never ends.
    ///
    /// Both are answered by building into a fresh local and letting the destination's own
    /// assignment deliver it — the route `map` and `filter` already take, which is why
    /// `s.v = s.v.map(…)` and `a += a.map(…)` are correct today while the comprehension
    /// spelling of each is not.
    pub(crate) fn comprehension_needs_own_buffer(
        &self,
        vec: u16,
        dest: &Value,
        is_var: bool,
        is_field: bool,
        in_t: &Type,
        parts: &[&Value],
    ) -> bool {
        if is_field {
            // Compared as a PLACE, so a nested destination (`s.inner.v`) matches its own
            // reads.  When the destination is an accessor shape `field_place` cannot read,
            // fall back to any read of its ROOT variable: that is over-wide — a sibling
            // field matches it — and over-wide costs a buffer, never a wrong answer.
            let Some(dest_place) = self.field_place(dest) else {
                return dest
                    .base_var()
                    .is_some_and(|root| parts.iter().any(|v| v.reads_var(root)))
                    || self.reads_destination_by_another_name(dest, in_t, parts);
            };
            // A read under another name — a view of the field, an index that may be the same
            // element — reads it too (loft#2397), and so may a call given the field's holder
            // (loft#2996).
            return parts.iter().any(|v| {
                v.any_node(&mut |n| {
                    self.field_place(n).is_some_and(|p| p == dest_place)
                        || self.gives_holder_to_a_call(n, &dest_place)
                })
            }) || self.reads_destination_by_another_name(dest, in_t, parts);
        }
        is_var
            && vec != u16::MAX
            && vec == self.assign_target
            && (!self.assign_replaces
                || self.is_amp_vector_local(vec)
                || matches!(self.vars.tp(vec).base(), Type::RefVar(_)))
            && parts.iter().any(|v| {
                self.value_may_read_vector_place(vec, v) || self.captured_and_called(vec, v)
            })
    }

    /// Does `val` call a function value while a closure holds the local `vec`?
    fn captured_and_called(&self, vec: u16, val: &Value) -> bool {
        vec != u16::MAX
            && self.vars.is_captured(vec)
            && val.any_node(&mut |n| matches!(n, Value::CallRef(..)))
    }

    /// The element type a vector takes from an item of type `tp` where nothing declares it.
    /// `@FR-L-Null-Tag` — a struct laid into the vector has no value to spend on absence, so an
    /// `S?` item gives the tagged slot a written `vector<S?>` has; every other type is its own
    /// slot.
    ///
    /// `@FR-T-Record` — the tuple a call answers is a `vector<(…)>` element like one written out,
    /// under the type a declaration names (loft#3379).
    pub(super) fn inferred_element(&mut self, tp: Type) -> Type {
        if let Some(written) = self.written_tuple(&tp) {
            return crate::data::Data::normalize_stored_tuple_type(&written);
        }
        self.nullable_record_element(&tp).unwrap_or(tp)
    }

    /// The element variable of a literal or comprehension no context typed, once its items are read.
    ///
    /// A literal in VALUE position with no hint — a `for` source, a format hole — mints its
    /// element variable before the first item is read, against a container whose content is
    /// still unknown, so [`Self::unique_elm_var`] types it with the placeholder def 0
    /// (`ref(boolean)`).  A bound local and a call argument are hinted and never see it.  The
    /// placeholder is not a type the slot holds, and `(H-Move)` reads the element's type:
    /// `scopes::appends_to_element` asks whether its record owns a droppable, and `boolean`
    /// owns none, so a unit variant built in a work-ref and copied into the element kept its
    /// own release beside the container's — `for x in [A { id: 1 }, B]` ran `B`'s `OpDrop`
    /// twice, on both backends.  Typed here as a hinted literal's element is typed (a record of
    /// its struct, a struct-enum's record as its enum, a vector element as that vector), with
    /// the borrows it was minted with.  Any other element — a scalar, a text, an element type
    /// still unknown — keeps the variable as it is: no rule reads a slot type there.
    fn type_placeholder_element(&mut self, elm: u16, in_t: &Type) {
        let Type::Reference(0, deps) = self.vars.tp(elm).base().clone() else {
            return;
        };
        let typed = match in_t.base() {
            Type::Reference(d, _)
                if *d != 0 && !self.data.def(*d).name.starts_with("__nullable<") =>
            {
                Type::Reference(*d, deps)
            }
            Type::Enum(e, true, _) => Type::Enum(*e, true, deps),
            Type::Vector(inner, _) => Type::Vector(inner.clone(), deps),
            // A tuple is stored as the record of its members.
            Type::Tuple(_)
                if !crate::env_once!(
                    std::env::var_os("LOFT_NO_TUPLE_ELEMENT_CASCADE").is_some()
                ) =>
            {
                let record = self.data.type_def_nr(in_t);
                if record == u32::MAX {
                    return;
                }
                Type::Reference(record, deps)
            }
            _ => return,
        };
        self.vars.set_type(elm, typed);
    }

    pub(crate) fn unique_elm_var(&mut self, parent_tp: &Type, assign_tp: &Type, vec: u16) -> u16 {
        let c_tp = parent_tp.content();
        let was = Type::Reference(
            if c_tp.is_unknown() {
                0
            } else {
                self.data.type_def_nr(&c_tp)
            },
            Deps::frame(parent_tp.depend()),
        );
        // @PLN25 E2 — an ANONYMOUS `{ … }` element against a nullable synth enum
        // `__nullable<S>` has no struct name to drive the transparent-construction
        // path (objects.rs:151, which keys on `S{` matching `__nullable<S>`), so it
        // falls to `parse_block`'s `Reference(r)` record-scan.  Type the element var
        // as the `Some` variant so that scan builds the present payload (the
        // discriminant defaults present via object_init), exactly as the NAMED
        // `S{ … }` path does.  Without this the var falls back to `was`
        // (`Reference(type_def_nr(parent_tp.content))`) and mis-resolves to an
        // arbitrary def → "Unknown field <wrong-def>.<field>".  Gate-inert: a
        // `__nullable<>` enum only exists when the E2 rewrite is active.
        // The vector a `vector<T>` element is typed from: the assignment's, else the container's.
        let vector_tp = if assign_tp.is_unknown() {
            c_tp.base()
        } else {
            assign_tp.base()
        };
        let elm_tp = if let Type::Reference(rd, _) = assign_tp {
            // @PLN25 E2 — a keyed-collection field's `content()` is
            // `Reference(__nullable<S>)` (not `Enum(..)`), so an anon `{ … }`
            // element assigned to a `hash`/`sorted`/`index` field must resolve
            // against the `Some` variant too — same as the `Enum(syn,true)`
            // (vector-element) case below.  Without this it points at the enum
            // and `.field` fails ("Unknown field __nullable<S>.field").
            if self.data.def(*rd).name.starts_with("__nullable<") {
                Type::Reference(
                    self.data.variant_of(*rd, "Some"),
                    Deps::frame(parent_tp.depend()),
                )
            } else {
                assign_tp.clone()
            }
        } else if let Type::Enum(syn, true, _) = assign_tp
            && self.data.def(*syn).name.starts_with("__nullable<")
        {
            Type::Reference(
                self.data.variant_of(*syn, "Some"),
                Deps::frame(parent_tp.depend()),
            )
        } else if let Type::Enum(e, true, _) = assign_tp.base() {
            // A struct-enum element is a record of its enum, typed as its enum — `was` collapsed it
            // to a placeholder def whenever the container's content did not resolve (a vector
            // FIELD of a literal among them), and the scope pass then could not see that
            // appending a unit variant's literal (`B`, built in a work-ref and copied in) hands
            // its release to the container: both released it.  A value of the enum (`dot` in
            // `[JCircle { r: 1 }, dot]`) is stored into it as it is; a variant LITERAL is built
            // into it (the object literal's `type_matches`).
            Type::Enum(*e, true, Deps::frame(parent_tp.depend()))
        } else if let Type::Vector(inner, _) = vector_tp {
            // #555 — a `vector<T>` element keeps its SPECIFIC type (`@FR-N-Shape`: a
            // `vector<T>?` element too — unpeeled it took `was`).  `was` routes through
            // `type_def_nr(vector<T>)`, which collapses EVERY vector to the one generic `vector`
            // source def (data.rs), so the element var's inner type is shared across all vector
            // slices in a function — two nested-vector slices then desync (the later one's first
            // element reads null).  Carrying `assign_tp`'s own inner type keeps them distinct.
            // A literal with no destination type (`v == [[1]]`, `@FR-E-Eq`: the right operand of
            // a comparison names its element type only through `parent_tp`, the left operand's
            // type) reads the same specific type from the parent's content: through `was` the
            // element var was minted at `vector` and the nested item then retyped it.
            Type::Vector(inner.clone(), Deps::frame(parent_tp.depend()))
        } else {
            was
        };
        let elm = self.create_unique("elm", &elm_tp);
        // loft#664 — an element NEVER owns a store: its record is the slot the
        // enclosing `OpNewRecord` carved out of the container, and `OpFinishRecord`
        // commits it there.  That was encoded only as a DEPENDENCY on the container
        // VARIABLE, so a container with no variable — a vector inside an enum payload
        // is addressed by a field DbRef — left the dep list empty, and empty reads as
        // "owns its store": the answer came back WRONG rather than unknown.  State the
        // fact at the mint site instead, through the marker that already means
        // "borrow, don't allocate", so every consumer reads it rather than inferring
        // it from deps (or, as #660 had to, from the `_elm` name).  The dep below is
        // still recorded where a container variable exists — it names the borrow
        // SOURCE, which the marker does not.
        self.vars.mark_inline_ref(elm);
        if vec != u16::MAX {
            self.vars.depend(elm, vec);
        }
        self.vars.depend_on_all(elm, &parent_tp.depend());
        elm
    }

    /// `@FR-E-Asgn-Compound` for an appended record literal — `c += [S { … }]` reduces the
    /// right-hand side, every field expression of the literal included, BEFORE the append
    /// runs.  The lowering mints the element first (`OpNewRecord`) and writes each field as
    /// its expression is evaluated, so an expression that reads or grows the container sees
    /// the half-built element: an append inside a field claims the same slot, and the
    /// element's writes land on the other one.
    ///
    /// When any field value reads the container's root variable, every value of the
    /// element's field writes is evaluated into a temp, in source order, and the temps are
    /// placed in front of the mint (returned as the first half; the second is `steps` with
    /// the values replaced).  A SCALAR or TEXT value is staged into a temp, and a nested
    /// record construction moves ahead whole.  Any other record or collection value keeps
    /// its place: it is a view (`@FR-B-View`), and a view taken before the mint could name
    /// an array the append then moves.  No field reads the root → nothing changes, which is
    /// every append that does not look at its own container — unless `force`: the caller
    /// stages every element of a keyed literal one of whose elements reads it, ahead of the
    /// first mint, so the values keep their source order (`(E-Left)`).
    /// The variable a literal's destination is rooted at: the variable itself, the root of a
    /// projection, or — inside a closure — the closure parameter, for a destination read out
    /// of the closure record (`OpGetDbRef(__closure, off)`, or a field of one).  A read of the
    /// closure parameter names every capture, so a part that reads another capture counts as
    /// reading the destination: it is staged, which `(E-Asgn)` allows for any part.
    fn literal_dest_root(&self, container: &Value) -> Option<u16> {
        match container.unspan() {
            Value::Var(v) => Some(*v),
            other => crate::use_analysis::projection_container_place(&self.data, other)
                .map(|p| p.0)
                .or_else(|| {
                    if self.closure_param == u16::MAX {
                        return None;
                    }
                    let mut at = other;
                    while let Value::Call(d, args) = at.unspan() {
                        let name = self.data.def(*d).name();
                        if name == "OpGetDbRef"
                            && matches!(args.first().map(Value::unspan),
                                Some(Value::Var(c)) if *c == self.closure_param)
                        {
                            return Some(self.closure_param);
                        }
                        if !(name == "OpGetField" || name == "OpGetDbRef") {
                            return None;
                        }
                        at = args.first()?;
                    }
                    None
                }),
        }
    }

    fn stage_append_fields(
        &mut self,
        steps: &[Value],
        elm: u16,
        container: &Value,
        force: bool,
    ) -> (Vec<Value>, Vec<Value>) {
        let root = self.literal_dest_root(container);
        let untouched = || (Vec::new(), steps.to_vec());
        if self.first_pass || !crate::keys::append_staging_enabled() {
            return untouched();
        }
        let Some(root) = root else {
            return untouched();
        };
        // The value arguments of a field write: every argument that is not the element's
        // own place, with its parameter type.
        let value_args = |data: &crate::data::Data, step: &Value| -> Vec<(usize, Type)> {
            let Value::Call(d, args) = step.unspan() else {
                return Vec::new();
            };
            let params = data.def(*d).attributes();
            args.iter()
                .enumerate()
                .filter(|(i, a)| {
                    !a.reads_var(elm)
                        && params.get(*i).is_some_and(|p| !p.constant)
                        && !matches!(
                            a.unspan(),
                            Value::Int(_)
                                | Value::Long(_)
                                | Value::Float(_)
                                | Value::Single(_)
                                | Value::Boolean(_)
                                | Value::Text(_)
                                | Value::Null
                                | Value::Enum(_, _)
                        )
                })
                .filter_map(|(i, _)| params.get(i).map(|p| (i, p.typedef.clone())))
                .collect()
        };
        let triggered = steps.iter().any(|s| {
            let Value::Call(_, args) = s.unspan() else {
                return false;
            };
            value_args(&self.data, s)
                .iter()
                .any(|(i, _)| args[*i].reads_var(root))
        });
        if !triggered && !force {
            return untouched();
        }
        // A nested record CONSTRUCTION (`OpCopyRecord(Object { … }, <field>, tp)`) builds into
        // a store of its own, so it is not a view: its statements move in front of the mint
        // whole, and the copy reads the store they built.
        let construction = |a: &Value| -> Option<(Vec<Value>, u16)> {
            let Value::Block(bl) = a.unspan() else {
                return None;
            };
            let (Some(Value::Var(w)), true) =
                (bl.operators.last().map(Value::unspan), bl.name == "Object")
            else {
                return None;
            };
            Some((bl.operators[..bl.operators.len() - 1].to_vec(), *w))
        };
        let mut staged = Vec::new();
        let mut out = Vec::with_capacity(steps.len());
        for s in steps {
            let args_to_stage: Vec<(usize, Type)> = value_args(&self.data, s);
            let Value::Call(d, args) = s.unspan() else {
                out.push(s.clone());
                continue;
            };
            let mut args = args.clone();
            for (i, tp) in args_to_stage {
                if let Some((ops, w)) = construction(&args[i]) {
                    staged.extend(ops);
                    args[i] = Value::Var(w);
                } else if crate::data::is_scalar(&tp) || matches!(tp.base(), Type::Text(_)) {
                    let tmp = self.vars.work_refs(&tp, &mut self.lexer);
                    self.change_var_type(tmp, &tp);
                    let value = std::mem::replace(&mut args[i], Value::Var(tmp));
                    staged.push(v_set(tmp, value));
                }
            }
            out.push(Value::Call(*d, args));
        }
        (staged, out)
    }

    pub(crate) fn parse_multiply(&mut self, res: &mut Vec<Value>) -> Option<Type> {
        let mut code = Value::Null;
        let tp = self.parse_operators(&Type::Unknown(0), &mut code, &mut Type::Null, 0);
        // In the first pass a call to a function declared further down has no type yet; the
        // second pass knows it and refuses a count that is not a number.
        let deferred = self.first_pass && matches!(tp.base(), Type::Unknown(_));
        if !deferred && !matches!(tp, Type::Integer(_)) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Expect a number as the object multiplier"
            );
            return Some(Type::Unknown(0));
        }
        res.push(Value::Return(Box::new(code)));
        None
    }

    // <item> ::== ['for' | <expr> ]
    pub(crate) fn parse_item(
        &mut self,
        elm: u16,
        in_t: &mut Type,
        declared: bool,
        open: Option<&Type>,
        res: &mut Vec<Value>,
    ) -> Option<Type> {
        let around = self.stands_in(IN_ITEMS);
        // `(E-Asgn)` — the count says where the clear of the assignment's own literal goes: a
        // literal inside an element stages for the list it is itself, which no clear follows.
        let lead = self.build_snapshot_len;
        let ended = self.parse_item_inner(elm, in_t, declared, open, res);
        self.build_snapshot_len = lead;
        self.stands_again(around);
        ended
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn parse_item_inner(
        &mut self,
        elm: u16,
        in_t: &mut Type,
        declared: bool,
        open: Option<&Type>,
        res: &mut Vec<Value>,
    ) -> Option<Type> {
        // `elm` is offered as an in-place construction target so a struct element
        // builds straight into the slot `OpNewRecord` carved out (`parse_object`
        // takes that path whenever it is handed a `Var` that owns a store).  A
        // TUPLE element is not built as one record — `emit_tuple_set_ops` writes
        // each member at its own offset — so offering the slot lets the tuple
        // literal's FIRST member consume it: `[(S { … }, k)]` wrote S's fields
        // directly into the element and then handed that valueless statement list
        // to `OpCopyRecord` as its SOURCE.  Only the first member could ever fail
        // this way, because `(a, b, …)` parses member 0 into the caller's value and
        // every later member into a fresh one (loft#942).
        // Peel `Rewritten` first: a literal in RETURN position gets its element type
        // from the function's return type and arrives wrapped (the unwrap below runs
        // only AFTER the element is parsed, which is too late to decide this).
        let elem_is_tuple = {
            let mut t: &Type = in_t;
            while let Type::Rewritten(inner) = t {
                t = inner;
            }
            matches!(t.base(), Type::Tuple(_))
        };
        // A `(`-leading element is a parenthesised expression or a tuple literal, and
        // `(a, b, …)` parses member 0 into the caller's value while every later member
        // gets a fresh one.  Offering the slot therefore lets the FIRST member consume
        // it, and the type cannot tell us to stop: in return position the element type
        // is inferred FROM this literal, so it is still `Unknown` when member 0 is
        // seeded and only resolves by member 1 — which is exactly why the first member
        // was the only one that ever failed.  Keying on the token instead is decidable
        // at the one moment the decision has to be made.  A parenthesised struct
        // literal `[(S { … })]` loses the in-place build and takes the allocate-then-
        // copy path every non-first member already takes; it stays correct.
        // An item that settles the element of an open literal is read before the slot's form is
        // known, so it is built apart.
        let settles = open.is_some() && in_t.is_unknown();
        let mut p = if elem_is_tuple || settles || self.lexer.peek_token("(") {
            Value::Null
        } else {
            Value::Var(elm)
        };
        // #247: isolate THIS element's capturing-lambda signal.  A capturing
        // lambda makes `emit_lambda_code` set `last_closure_work_var` (and emit
        // a Block, not a bare FnRef); a non-capturing lambda / non-lambda leaves
        // it MAX.  Reset first so a prior element's value can't leak in.
        self.last_closure_work_var = u16::MAX;
        // The element's first token: where a diagnostic about the element goes when it carries
        // no span of its own (a local read).
        let item_at = *self.lexer.peek_pos();
        let mut t = if self.lexer.peek_token("for") {
            // The early return ends the whole literal, so its `]` is consumed here.
            self.refuse_mixed_comprehension();
            self.lexer.has_token("]");
            return Some(Type::Unknown(0));
        } else {
            let mut parent_tp = Type::Null;
            // Propagate the declared element type `in_t` into the
            // element parse so a NESTED literal's inner elements adopt the
            // declared narrow width (`vector<vector<i32>>` → inner `[1,2]` types
            // its elements `i32`, not wide `integer`).  When `in_t` is Unknown
            // (untyped inferred literal) this is identical to the prior
            // `Type::Unknown(0)` behaviour.
            // loft#1067 — an element of a `vector<fn(…)>` is an inference context for the
            // same reason a call argument is: the declared element type names the
            // signature. Saved and restored rather than cleared, because an element is
            // parsed INSIDE whatever push the literal itself arrived under.
            let saved_expected = std::mem::replace(&mut self.expected, Type::Unknown(0));
            // `@FR-W-Lit` — and a wide integer element in a regime file: a literal past i32
            // checks at the element's width.
            if Self::seeds_lambda_hint(in_t)
                || (self.data.width32() && matches!(in_t.base(), Type::Integer(s) if s.is_wide()))
            {
                self.expected = if declared {
                    in_t.base().clone()
                } else {
                    self.sibling_function(in_t.base())
                };
            } else if let Some(instance) = self.literal_context(in_t) {
                // loft#2731 — a generic literal as an element builds the declared element's
                // instance (`xs: vector<Idx<Tag>> = [Idx { n: 1 }]`).
                self.expected = instance;
            } else if let Some(nested) = open
                && matches!(nested.base(), Type::Vector(..))
            {
                self.expected = nested.clone();
            }
            let item_pos = *self.lexer.peek_pos();
            let parsed = self.parse_operators(&in_t.clone(), &mut p, &mut parent_tp, 0);
            // A name READ must resolve — the struct field value's gap (`parse_object_field`):
            // `[undefined]` reported only that `main_vector<unknown>` never resolved.
            // The literal is poisoned whole: an element typed by nothing would type
            // the vector by nothing, and its layout is then refused a second time.
            if !matches!(parsed.base(), Type::Never) && self.known_var_or_type(&p, &item_pos) {
                self.expected = saved_expected;
                self.skip_to_close("[", "]");
                return Some(Type::Never);
            }
            self.expected = saved_expected;
            parsed
        };
        // `@FR-Slice-Value` — a slice as an ELEMENT is the vector the slot wants, and in a
        // literal no annotation types it is the vector it makes: left an iterator, it typed
        // `[src[3..], src[..1]]` as a vector of iterators — `vv[0][0]` was refused as indexing
        // a non-vector and `vv.len()` an internal compiler error.
        let want = match t.base() {
            Type::Iterator(elm, ..) if in_t.is_unknown() => Type::Vector(elm.clone(), Deps::none()),
            _ => in_t.clone(),
        };
        if let Some(vt) = self.iterator_as_vector(&mut p, &t, &want) {
            t = vt;
        }
        // @FR-C-Var — an inferred literal's tuple element stores its variant members as their
        // enum, as a bare variant element is stored (`widen_variant_members`).
        if !declared && let Some(wide) = self.widen_variant_members(&t) {
            let from = t.clone();
            self.convert(&mut p, &from, &wide);
            t = wide;
        }
        let elem_capturing_lambda = self.last_closure_work_var != u16::MAX;
        if let Type::Rewritten(tp) = in_t {
            *in_t = *tp.clone();
        }
        if let Type::Rewritten(tp) = t {
            t = *tp.clone();
        }
        // A `null` says nothing of the element but that it may be absent: it is stored once
        // another item has said the rest (`@FR-N-List`).
        if t == Type::Null && in_t.is_unknown() {
            res.push(Value::Null);
            return None;
        }
        if in_t.is_unknown() {
            // A record element is a slot of the vector's own store, whatever the first item
            // borrowed: its type names no frame variable (one would leak into the shared
            // `vector<T>` definition), and a nullable one (`S?`) is the same slot.  A pointer
            // element keeps its marker.
            //
            // The same holds for a TEXT element: it is copied into the vector's store, so the
            // first item's deps describe the item and not the slot.  Kept, a formatted first
            // item typed the literal as a view of its format buffer (`["a{n}", "b"]` was
            // `vector<text["__work_1"]>` while `["b", "a{n}"]` was `vector<text>`), so the
            // element type depended on which item came first.
            let item_tp = match &t {
                Type::RefVar(inner) => (**inner).clone(),
                _ => t.clone(),
            };
            *in_t = match item_tp.base() {
                Type::Reference(_, d) | Type::Enum(_, true, d) if !d.is_pointer_marker() => {
                    item_tp.without_deps()
                }
                Type::Text(_) => item_tp.without_deps(),
                Type::Tuple(_) => crate::data::Data::tuple_member_stored(&item_tp),
                _ => item_tp,
            };
            if settles && !crate::data::Data::type_has_unresolved(in_t) {
                *in_t = self.open_literal_item(open, in_t);
            }
            *in_t = self.inferred_element(in_t.clone());
            if res.contains(&Value::Null) && !crate::data::Data::type_has_unresolved(in_t) {
                if !crate::data::has_null(in_t) {
                    self.refuse_uncommon_item(&Type::Null, in_t);
                } else if !self.holds_null(in_t) {
                    let wide = self.element_or_null(in_t);
                    p = self.item_or_null(elm, in_t, &wide, p);
                    *in_t = wide;
                    t = in_t.clone();
                }
                for earlier in res.iter_mut() {
                    *earlier = self.item_or_null(elm, &Type::Null, in_t, Value::Null);
                }
            }
        } else if !declared
            && crate::data::has_null(in_t)
            && !self.holds_null(in_t)
            && (t == Type::Null || self.holds_null(&t))
            && !crate::data::Data::type_has_unresolved(in_t)
        {
            let wide = self.element_or_null(in_t);
            for earlier in res.iter_mut() {
                let item = std::mem::replace(earlier, Value::Null);
                *earlier = self.item_or_null(elm, in_t, &wide, item);
            }
            *in_t = wide;
        }
        if t.is_unknown() {
            t = in_t.clone();
        }
        // loft#944 — the same adoption for a type that is unresolved INSIDE rather than at
        // the top: a pass-1 element type carrying a forward-referenced member
        // (`(integer, unknown)`) is a placeholder, and the element the author actually
        // wrote is the resolved one.  Only when the other side is fully resolved, so this
        // cannot swap one placeholder for another.  Without it pass 2 refused its own
        // literal — "No common type (integer, Q) for vector (integer, unknown)".
        if crate::data::Data::type_has_unresolved(in_t)
            && !crate::data::Data::type_has_unresolved(&t)
        {
            *in_t = t.clone();
        } else if crate::data::Data::type_has_unresolved(&t)
            && !crate::data::Data::type_has_unresolved(in_t)
        {
            t = in_t.clone();
        }
        // `@FR-N-Store` is owed of a LITERAL's elements too.  `@FR-N-Dense` says a
        // `vector<t>`'s elements are non-null unless the type is written `vector<t?>`, and the
        // rule was enforced at the scalar seam (`x: integer = n`) and at the append seam
        // (`c += n`) but nowhere inside a collection literal: `v: vector<integer> = [n]` with
        // `n: integer?` stored the null and `v[0]` read back null, silently, on both backends.
        //
        // This is the CURE the language itself names: the bare `c += n` is refused and the
        // reader sent to `c += [n]`.  A diagnostic must not go quiet along the path it
        // recommends.
        //
        // Asked HERE because this is the one point every literal shape passes through with both
        // types settled: a typed local (`v: vector<integer> = [n]`), a field assignment
        // (`d.c = [n]`), a constructor field (`D { c: [n] }`) and a NESTED literal all reach
        // `parse_item`, so the three shapes the issue lists and their nested forms need no
        // separate checks.  Placed BEFORE the conversion chain below, which is what was silent:
        // `convert` peels the `Optional` and stores the sentinel without a word.
        //
        // `n_store_violation` is the shared home, so this seam cannot drift from the other two —
        // it carries the warn/error split (a full-width slot reserves its null distinctly and
        // WARNS with the store proceeding; a narrow one has no room and errors) and it already
        // declines on a nullable target, which is what keeps `vector<t?>` and the synthetic
        // `vector<__nullable<S>>` quiet.
        // @FR-N-Store: the element is a slot; both halves of the rule are asked by the store
        // face at the `convert` below (lenient, so a narrow element warns).  The
        // arms between here and there that bypass `convert` are the nullable-wrapper
        // spellings, whose slot holds absence by construction.
        let elem_index = res.len();
        let elem_slot = format!("element {elem_index} of this vector literal");
        // loft#1540 — an INFERRED literal of functions holds whichever element is read back, so
        // its element type promises only the `const` every element declares.  Asked before the
        // conversion below, which would otherwise keep the FIRST element's `const` and hand a
        // plain-parameter function a read-only value through the loop that walks it.
        if !declared
            && let (Some(have), Some(elem)) = (in_t.function_consts(), t.function_consts())
            && have.common(elem) != have
        {
            *in_t = in_t.with_function_consts(have.common(elem));
        }
        if let (Type::Reference(t_nr, _), Type::Reference(in_nr, _)) = (&t, &in_t.clone())
            && let (Type::Enum(t_e, true, _), Type::Enum(in_e, true, _)) = (
                self.data.def(*t_nr).returned(),
                self.data.def(*in_nr).returned(),
            )
            && *t_e == *in_e
        {
            *in_t = Type::Enum(*t_e, true, Deps::none());
        } else if let (Type::Enum(t_e, true, _), Type::Enum(in_e, true, _)) = (&t, &*in_t)
            && *t_e == *in_e
        {
            // @PLN25 E2 — the appended element ALREADY is the vector's nullable
            // enum (`result += [sa_sp]` where `sa_sp: __nullable<S>` and the
            // vector is `vector<__nullable<S>>`).  No conversion is needed — store
            // it as-is; the generic `convert` below does not recognise
            // enum→same-enum and would fire the spurious "would lose precision"
            // diagnostic.  Mirrors the `Reference`-to-same-enum arm above for the
            // case where the element is typed as the enum directly.
        } else if matches!(&*in_t, Type::Enum(syn, true, _) if self.data.def(*syn).name.starts_with("__nullable<"))
            && matches!(t, Type::Null)
        {
            // @PLN25 E2 — a `null` element in a `vector<__nullable<S>>` (e.g.
            // `v += [null]`): the appended element is the Null variant
            // (discriminant 0).  OpNewRecord zero-inits the element to disc 0, so
            // emit an empty construction; the generic convert would otherwise
            // reject `null` → the synthetic enum and fire the "cannot store"
            // diagnostic.
            p = Value::Insert(Vec::new());
            t = in_t.clone();
        } else if !self.first_pass
            && let Type::Enum(syn, true, _) = in_t.base()
            && self.needs_nullable_wrap(*syn, &t)
            && !matches!(p, Value::Insert(_))
        {
            // @PLN25 single-payload — store a value spelled `S` or `S?` into a
            // `vector<__nullable<S>>` element (`v += [p]`, `v += [make()]`): set the
            // discriminant present and copy the dense `S` into the inline `payload` field.
            // `emit_nullable_slot_write` is the shared home — it stashes the source once and
            // supplies the runtime null test this arm used to be written without, which is
            // what an `S?` source needs: the value is only dense when it is present.
            let syn = *syn;
            let steps = self.emit_nullable_slot_write(syn, &Value::Var(elm), p.clone(), true);
            p = Value::Insert(steps);
            t = in_t.clone();
        } else if matches!(t, Type::Null)
            && matches!(in_t.base(), Type::Enum(_, false, _))
            && !matches!(in_t, Type::Optional(_))
        {
            // A `null` into a DENSE value-enum element is a real precision loss: the slot
            // packs the raw discriminant byte and the author asked for a vector that holds
            // a `Color`, not the absence of one.  A NULLABLE element (`vector<Color?>`) is
            // a different question and takes the scalar `convert(Null, Enum)` typed-null
            // path below — `(L-Null)` covers every type that reserves a null VALUE, and a
            // value enum reserves two codes (`0` undefined, `255` null), which is why its
            // variants are numbered from 1.  Refusing there rejected the author's own
            // declared type while naming a type they had not written (loft#1416).
            diagnostic!(
                self.lexer,
                Level::Error,
                "cannot store null elements in a vector<{}> (would lose precision); \
                 declare the element nullable (`vector<{}?>`), or cast each element \
                 explicitly with 'as {}'",
                in_t.source_name(&self.data),
                in_t.source_name(&self.data),
                in_t.source_name(&self.data)
            );
        } else if self.first_pass
            && (crate::data::Data::type_has_unresolved(&t)
                || crate::data::Data::type_has_unresolved(in_t))
        {
            // loft#944 — neither side is a type yet.  A forward-referenced element member
            // (`vector<(integer, Q)>` with `Q` declared below) is `Unknown(stub)` for all of
            // pass 1, so `convert` fails and the arms below report a precision loss between
            // two spellings of the SAME type — an error that aborted the run before pass 2
            // could re-check against the resolved element.  Say nothing; pass 2 decides.
            // The struct-field store guard (`objects.rs`) already works this way.
        } else if !self.convert_store_lenient(&mut p, &t, in_t, &elem_slot, Some(&item_at)) {
            if declared {
                // The element type is DECLARED (typed local / struct
                // field).  A value that does not convert TO it must be cast
                // EXPLICITLY: silently promoting the declared element type
                // (e.g. Single→Float) would change the element storage WIDTH
                // (a vector<single> packs 4-byte slots; an 8-byte OpSetFloat
                // write overflows them → heap corruption) AND lose data
                // (float→single).  Consistent with scalar / local-vector
                // assignment, which already reject this.
                // loft#1146 — for `float` elements in a `vector<single>` the cheapest cure
                // is the literal SUFFIX, not a cast: `[1.0f, 2.0f]` is what `LOFT.md`'s own
                // example writes, and per-element `as single` was the only thing offered.
                // Named first because it costs no conversion; the cast stays for the case
                // where the elements are not literals.
                if let (Type::Function(.., have), Type::Function(.., want)) =
                    (t.base(), in_t.base())
                    && !have.stands_for(*want)
                {
                    // loft#1540 — not a precision question, and no cast cures it.
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "cannot store {} elements in a vector<{}>: a function whose parameter is \
                         plain cannot stand where `fn(const …)` is expected — declare that \
                         parameter `const` in the function, or drop `const` from the element type",
                        t.source_name(&self.data),
                        in_t.source_name(&self.data)
                    );
                } else if matches!(t, Type::Float) && matches!(in_t.base(), Type::Single) {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "cannot store float elements in a vector<single> (would lose precision); \
                         write `single` literals with the `f` suffix (`[1.0f, 2.0f]`), or cast each \
                         element with 'as single'"
                    );
                } else if numeric_narrowing(&t, in_t) {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "cannot store {} elements in a vector<{}> (would lose precision); \
                     cast each element explicitly with 'as {}'",
                        t.source_name(&self.data),
                        self.data.written_type_name(in_t),
                        self.data.written_type_name(in_t)
                    );
                } else {
                    // Not a precision question, and no cast makes one of these the other.
                    let cure = self.enum_number_cure(&t, in_t);
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "cannot store {} elements in a vector<{}>{cure}",
                        t.source_name(&self.data),
                        self.data.written_type_name(in_t)
                    );
                }
            } else if let wide = self.open_literal_item(open, &t)
                && let wide = if self.holds_null(in_t) {
                    Type::optional(wide)
                } else {
                    wide
                }
                && self.widen_literal_items(elm, in_t, &wide, res)
            {
                *in_t = wide;
            } else {
                self.refuse_uncommon_item(&t, in_t);
            }
        }
        if let Type::Enum(td_nr, true, _) = t
            && let Value::Enum(enum_nr, _) = &p
            && self.lexer.peek_token("{")
        {
            let mut ls = Vec::new();
            self.parse_enum_field(&mut ls, Value::Var(elm), td_nr, 0, *enum_nr);
            ls.push(p.clone());
            p = Value::Insert(ls);
        }
        // A collection takes non-capturing lambdas only (@C116):
        // refuse the statically-detectable capturing shapes — a direct lambda, a
        // local holding one, a closure factory's return — at the literal.
        if !self.first_pass
            && matches!(in_t, Type::Function(..))
            && (elem_capturing_lambda || self.fn_ref_source_captures(&p))
        {
            self.refuse_capturing_closure_in_collection();
        }
        res.push(p.clone());
        None
    }

    /// Does this fn-ref SOURCE carry a captured environment?
    ///
    /// The statically-detectable shapes only — a direct capturing lambda (bare or wrapped
    /// in its closure-allocation block), a local holding one, and a call whose return type
    /// carries the closure work-var in its dep list (a closure FACTORY, which is otherwise
    /// indistinguishable from a plain `fn()->T` by signature). `false` for anything
    /// unrecognised, which is the answer that keeps a plain fn-ref working; a capturing
    /// source that slips through reaches the deferred layout rather than a wrong answer.
    ///
    /// One predicate, because two destinations ask the same question and must not answer
    /// differently: the collection LITERAL (#247) and the element ASSIGNMENT (loft#1072).
    /// The first half is [`find_capturing_fn_ref`], which walks the Block/Set wrappers a
    /// lambda arrives inside and knows the pass-1 marker (a bare `Int` d_nr whose def has
    /// a synthesized closure record); the second half is the two source shapes it cannot
    /// see through, a LOCAL and a CALL, where the capture is a fact about the source
    /// rather than about this expression.
    /// The ONE refusal for a capturing closure headed into a collection element,
    /// raised by the collection literal and by the element assignment alike.  A
    /// collection has one element layout and each capture set is its own record
    /// shape, so the element slot holds a plain fn-ref only; a struct FIELD holds a
    /// capturing closure, which is the route the message names
    /// (@C116).
    /// An item typed `item` and the literal's `element` have no type in common.
    fn refuse_uncommon_item(&mut self, item: &Type, element: &Type) {
        diagnostic!(
            self.lexer,
            Level::Error,
            "No common type {} for vector {}",
            item.source_name(&self.data),
            element.source_name(&self.data)
        );
    }

    /// Has an element of type `tp` a place for absence: `τ?`, or the tagged slot of an `S?`?
    fn holds_null(&self, tp: &Type) -> bool {
        matches!(tp, Type::Optional(_)) || self.data.is_nullable_wrapper(tp)
    }

    /// `@FR-N-List` — the element type of a literal of `dense` items one of which may be absent.
    fn element_or_null(&mut self, dense: &Type) -> Type {
        self.inferred_element(Type::optional(dense.clone()))
    }

    /// `@FR-N-List` — `item`, read as a literal's `have` element, as an item of its `wide` one,
    /// which may be absent.  Only a record changes form (`@FR-L-Null-Tag`): one built in its slot
    /// is built in a work-ref, and the slot takes the tag and the record.
    fn item_or_null(&mut self, elm: u16, have: &Type, wide: &Type, mut item: Value) -> Value {
        if matches!(item.unspan(), Value::Return(_)) {
            return item;
        }
        let Type::Enum(syn, true, _) = wide.base().clone() else {
            self.convert(&mut item, have, wide);
            return item;
        };
        if !self.data.is_nullable_wrapper(wide) {
            self.convert(&mut item, have, wide);
            return item;
        }
        if *have == Type::Null {
            return Value::Insert(Vec::new());
        }
        if self.first_pass {
            return item;
        }
        let Value::Insert(built) = item.unspan() else {
            return Value::Insert(self.emit_nullable_slot_write(syn, &Value::Var(elm), item, true));
        };
        let record = have.without_deps();
        let known = have
            .heap_def_nr()
            .map_or(u16::MAX, |d| self.data.def(d).known_type());
        let w = self.vars.work_refs(&record, &mut self.lexer);
        let mut steps = vec![
            v_set(w, Value::Null),
            self.cl("OpDatabase", &[Value::Var(w), Value::Int(i32::from(known))]),
        ];
        for step in built {
            let mut step = step.clone();
            super::closures::replace_var(&mut step, elm, &Value::Var(w));
            steps.push(step);
        }
        steps.push(self.nullable_slot_write_from(syn, &Value::Var(elm), w, true));
        Value::Insert(steps)
    }

    /// INFERRED element type: does `in_t` WIDEN to this item's `t` (`[1, 2.5]` →
    /// vector<float>)?  Asked on a scratch, because the EARLIER items are what the widening
    /// converts — the item itself is already of type `t`, and converting IT wrote 2.5's bits
    /// through an integer conversion while `1` stayed an integer under a float vector.
    /// `true` with every earlier item converted to `t`; the caller then widens `in_t`.
    fn widen_literal_items(&mut self, elm: u16, in_t: &Type, t: &Type, res: &mut [Value]) -> bool {
        let mut probe = Value::Var(elm);
        if !self.convert(&mut probe, in_t, t) {
            return false;
        }
        for earlier in res.iter_mut() {
            if !matches!(earlier.unspan(), Value::Return(_)) {
                self.convert(earlier, in_t, t);
            }
        }
        true
    }

    /// `@FR-L-CapTuple` — the outer locals a tuple member's closure shares with its frame: a
    /// lambda literal's or a fn local's captures, or the arguments a factory call captures.
    /// Scalars are copied at the build (`@FR-L-CapScalar`), so only shared values count.  Only
    /// a member that IS a closure, or a nested tuple holding one, counts: a call that answers
    /// a plain value keeps nothing of the lambdas in its arguments.
    fn tuple_member_captures(&self, member: &Value, tp: &Type) -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        if !matches!(tp.base(), Type::Function(..) | Type::Tuple(_)) {
            return out;
        }
        let of_record = |w: u16, out: &mut Vec<u16>| {
            if let Some(cs) = self
                .closure_captures
                .get(&(self.first_pass, self.context, w))
            {
                out.extend(cs.iter().copied());
            }
        };
        match member.unspan() {
            Value::Var(f) => {
                if let Some(w) = self.vars.closure_var_of(*f) {
                    of_record(w, &mut out);
                }
            }
            Value::Call(d, args)
                if matches!(self.data.def(*d).returned().base(), Type::Function(..)) =>
            {
                for i in crate::capture_takeover::captured_params(&self.data, *d) {
                    if let Some(Value::Var(x)) = args.get(i).map(Value::unspan) {
                        out.push(*x);
                    }
                }
            }
            other => other.walk(&mut |n| {
                if let Value::FnRef(_, w, _) = n
                    && *w != u16::MAX
                {
                    of_record(*w, &mut out);
                }
            }),
        }
        self.shared_captures(&out)
    }

    /// `@FR-L-CapOne` — a lambda that captures a fn local a BRANCH chose (`a = if c { fwd } else
    /// { inner }`) captures the closures the branch chose from as well, so its record holds each
    /// under the name it was built as.  Which one `a` is stays a fact of the run; that the
    /// record owns them all, where it leaves the frame, is a fact of the text
    /// (`borrow_branch_shared`).  `outer` is the enclosing function's table.
    ///
    /// The same for a capture that names a place in a value (`q = &o.i`): the lambda captures `o`
    /// as well, and that slot owns the store (loft#3007, [`Function::viewed_values`]).
    ///
    /// Only a local the enclosing frame built, still in scope: a parameter's closure is the
    /// caller's.  The record's layout is the first pass's.
    fn capture_chosen_closures(&mut self, d_nr: u32, outer: &mut Function) {
        if self.captured_names.is_empty() {
            return;
        }
        std::mem::swap(&mut self.vars, outer);
        let mut found: Vec<u16> = Vec::new();
        for (name, _) in &self.captured_names {
            let v = self.vars.var(crate::variables::VarName::written(name));
            if v != u16::MAX && !self.vars.is_argument(v) {
                if crate::keys::chosen_closure_capture() {
                    self.chosen_closures(v, &mut found);
                }
                if crate::keys::viewed_value_capture() {
                    let data = &self.data;
                    self.vars.viewed_values(
                        v,
                        &|t| data.type_owns_droppable_anywhere(t),
                        &mut found,
                    );
                }
            }
        }
        let names: Vec<String> = found
            .iter()
            .map(|&v| self.vars.name(v).to_string())
            .collect();
        // What the second pass asks of a loop's own name for its source (`name_loop_source`).
        for &v in &found {
            if self.vars.name(v).ends_with("#source") {
                self.vars.set_captured(v);
            }
        }
        std::mem::swap(&mut self.vars, outer);
        let record = self.data.def(d_nr).closure_record();
        for name in names {
            if self.captured_names.iter().any(|(n, _)| *n == name)
                || (!self.first_pass
                    && (record == u32::MAX || self.capture_attr(d_nr, record, &name) == usize::MAX))
            {
                continue;
            }
            if let Some(entry) = self.capture_context.iter().find(|(n, _)| *n == name) {
                self.captured_names.push(entry.clone());
            }
        }
    }

    /// The fn locals, each holding a closure of its own, that fn local `v` was chosen from.
    /// Empty where every assignment of `v` so far gave it one and the same local, and where a
    /// choice is a closure with no name (`else { fn(q) { q + k } }`): no capture can own that
    /// one, so owning the others by name would settle nothing.  The same where the closure's own
    /// name was assigned again.
    fn chosen_closures(&self, v: u16, out: &mut Vec<u16>) {
        let mut chosen = false;
        let mut found = Vec::new();
        let mut work = vec![v];
        let mut seen = Vec::new();
        while let Some(d) = work.pop() {
            if seen.contains(&d) {
                continue;
            }
            seen.push(d);
            let Some(given) = self.vars.fn_sources(d) else {
                // A parameter, or a local bound some other way.
                return;
            };
            if given.named.is_empty() {
                if d == v {
                    return;
                }
                // Assigned twice, its name may hold another closure than the choice took.
                if given.unnamed && given.binds > 1 {
                    return;
                }
                if given.unnamed {
                    found.push(d);
                }
                continue;
            }
            if given.unnamed {
                return;
            }
            chosen |= given.named.len() > 1 || given.plain;
            work.extend(&given.named);
        }
        if chosen {
            for d in found {
                if !out.contains(&d) {
                    out.push(d);
                }
            }
        }
    }

    /// `@FR-L-CapTuple`, `@FR-L-CapFields` — the values behind the captured locals `caps` that
    /// another closure may share.  A fn local bound from another (`al = fwd`, `a = if c { fwd }
    /// else { inner }`) holds that one's closure, so capturing it shares what it names too
    /// (loft#2929).
    fn shared_captures(&self, caps: &[u16]) -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        let mut work: Vec<u16> = caps
            .iter()
            .rev()
            .copied()
            .filter(|v| self.is_shared_capture(*v))
            .collect();
        while let Some(v) = work.pop() {
            if out.contains(&v) {
                continue;
            }
            out.push(v);
            if let Type::Function(_, _, deps, ..) = self.vars.tp(v).base() {
                work.extend(deps.entries().filter_map(|e| match e {
                    crate::data::DepEntry::Attr(d)
                        if d < self.vars.count()
                            && matches!(self.vars.tp(d).base(), Type::Function(..))
                            && self.fn_local_captures(d) =>
                    {
                        Some(d)
                    }
                    _ => None,
                }));
            }
        }
        out
    }

    /// `@FR-L-CapTuple`, `@FR-L-CapFields` — is captured local `v` SHARED between the records
    /// that capture it?  A scalar or a text is copied into each record (`@FR-L-CapScalar`).
    fn is_shared_capture(&self, v: u16) -> bool {
        v < self.vars.count()
            && !matches!(
                self.vars.tp(v).base(),
                Type::Integer(..)
                    | Type::Float
                    | Type::Single
                    | Type::Boolean
                    | Type::Character
                    | Type::Text(_)
                    | Type::Enum(_, false, _)
            )
    }

    /// `@FR-L-CapFields` — refuse a closure written into field `f_nr` of host local `ref_code`
    /// when another closure field of that host captured one of the same shared values: a
    /// struct's closure fields are released apart, an overwrite of one field releasing its
    /// record alone, so no one of them can own the value.  Every write counts, in a literal and
    /// by assignment, so the fields' records are judged together however they were filled.
    pub(crate) fn refuse_shared_capture_in_fields(
        &mut self,
        d_nr: u32,
        f_nr: usize,
        ref_code: &Value,
        val_code: &Value,
    ) {
        if self.first_pass || f_nr == usize::MAX {
            return;
        }
        let Value::Var(host) = ref_code.unspan() else {
            return;
        };
        let Some((_, w)) = super::find_capturing_fn_ref(&self.data, val_code) else {
            return;
        };
        let caps: Vec<u16> = self
            .closure_captures
            .get(&(false, self.context, w))
            .map(|cs| self.shared_captures(cs))
            .unwrap_or_default();
        if caps.is_empty() {
            return;
        }
        let key = (self.context, *host);
        let fields = self.field_closure_captures.entry(key).or_default();
        // @C215 — two owners of one value read as one each, so they are refused, not shared.
        let clash = fields
            .iter()
            .filter(|(f, _)| *f != f_nr)
            .find_map(|(f, cs)| caps.iter().find(|c| cs.contains(c)).map(|c| (*f, *c)));
        match fields.iter_mut().find(|(f, _)| *f == f_nr) {
            Some((_, cs)) => {
                for c in &caps {
                    if !cs.contains(c) {
                        cs.push(*c);
                    }
                }
            }
            None => fields.push((f_nr, caps)),
        }
        if let Some((other, shared)) = clash {
            let name = self.vars.name(shared).to_string();
            let (a, b) = (
                self.data.attr_name(d_nr, other).clone(),
                self.data.attr_name(d_nr, f_nr).clone(),
            );
            diagnostic!(
                self.lexer,
                Level::Error,
                "the closures in fields `{a}` and `{b}` both capture `{name}`: a struct's closure \
                 fields are released separately, so they cannot share it — keep one closure field \
                 that takes a selector argument, or hold `{name}` in a field with plain methods"
            );
        }
    }

    /// `@FR-L-CapTuple` — refuse a tuple literal two of whose members are closures sharing one
    /// captured value: a tuple's members are released separately, so no one of them can own it.
    fn refuse_shared_capture_in_tuple(&mut self, values: &[Value], types: &[Type]) {
        let mut seen: Vec<u16> = Vec::new();
        for (m, tp) in values.iter().zip(types) {
            let caps = self.tuple_member_captures(m, tp);
            if let Some(&shared) = caps.iter().find(|c| seen.contains(c)) {
                let name = self.vars.name(shared).to_string();
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "two closures in one tuple capture `{name}`: a tuple's members are released \
                     separately, so they cannot share it — return one closure that takes a \
                     selector argument, or a struct that holds `{name}` with methods"
                );
                return;
            }
            for c in caps {
                if !seen.contains(&c) {
                    seen.push(c);
                }
            }
        }
    }

    /// `@FR-L-Escape`, `@FR-L-Ref` — refuse the closure `src` written into a member of a STORED
    /// tuple, and say whether it was.  Such a tuple (a collection element, a struct field, a
    /// value a function returns beside a text or a record) keeps a function's number in the
    /// member's slot and has no place for what a closure captured; read back, the call ran
    /// without its captures.
    pub(crate) fn refuse_closure_in_stored_tuple(&mut self, src: &Value) -> bool {
        if self.first_pass || !self.stored_tuple_member_captures(src) {
            return false;
        }
        diagnostic!(
            self.lexer,
            Level::Error,
            "a capturing closure cannot be stored in a tuple that is a collection element, a \
             struct field, a capture, or a returned value with a text, a collection or a record \
             in it: the member holds a plain function — store a non-capturing fn and pass it the \
             state it needs (`t.1(x, t.0)`), or hold the closure in a struct's `fn` field"
        );
        true
    }

    /// Does the tuple `p` bring a closure's captures in one of its members, however deep?
    pub(crate) fn tuple_captures(&self, p: &Value) -> bool {
        match p.unspan() {
            Value::Tuple(members) => members
                .iter()
                .any(|m| self.fn_ref_source_captures(m) || self.tuple_captures(m)),
            Value::Var(t) => match self.vars.tp(*t).base() {
                Type::Tuple(members) => (0..members.len() as u16)
                    .any(|i| self.stored_tuple_member_captures(&Value::TupleGet(*t, i))),
                _ => false,
            },
            _ => false,
        }
    }

    /// Does `src`, the value of a tuple's fn member, bring a closure's captures?  A member read
    /// out of a tuple local is asked by its type, which notes the record it came with; a dep on
    /// a collection or a record it was read out of is no closure, since those hold plain fns.
    fn stored_tuple_member_captures(&self, src: &Value) -> bool {
        let Value::TupleGet(t, i) = src.unspan() else {
            return self.fn_ref_source_captures(src);
        };
        let Type::Tuple(members) = self.vars.tp(*t).base() else {
            return false;
        };
        let Some(member) = members.get(usize::from(*i)) else {
            return false;
        };
        let Type::Function(_, _, deps, ..) = member.base() else {
            return false;
        };
        deps.entries().any(|e| match e {
            crate::data::DepEntry::CalleeFrame(_) => true,
            crate::data::DepEntry::Attr(d) => {
                d < self.vars.count()
                    && (self.vars.label(d).starts_with("___clos_") || self.fn_local_captures(d))
            }
        })
    }

    pub(crate) fn refuse_capturing_closure_in_collection(&mut self) {
        diagnostic!(
            self.lexer,
            Level::Error,
            "a capturing closure cannot be stored in a collection: a collection has one \
             element layout and each capture set is its own record shape — hold it in a \
             struct field, or store a non-capturing fn that reads the state from a \
             struct field"
        );
    }

    /// `@FR-L-Escape` (@C116) — did fn local `v` ever hold a closure record?  One this frame
    /// built (`closure_var_of`), or one a call minted and handed it, which the local's type
    /// names by the callee-frame note (`Deps::callee_frame_seen`): `g = mkf()` builds nothing
    /// here, yet `g` holds `mkf`'s record.  A copy of a fn PARAMETER carries an ordinary dep on
    /// the parameter and no note: whether the caller's value captures is checked at the call
    /// (`check_closure_keeps`).  A dep on a TUPLE local `v` was read out of may carry a
    /// closure the member type does not note, so it counts; a dep on another fn local asks
    /// that local.  A fn read out of a struct is plain or refused at the read
    /// (`@FR-L-FieldCall`).
    pub(crate) fn fn_local_captures(&self, v: u16) -> bool {
        self.fn_local_captures_at(v, 0)
    }

    fn fn_local_captures_at(&self, v: u16, depth: u8) -> bool {
        if self.vars.closure_var_of(v).is_some() {
            return true;
        }
        let Type::Function(_, _, deps, ..) = self.vars.tp(v).base() else {
            return false;
        };
        deps.entries().any(|e| match e {
            crate::data::DepEntry::CalleeFrame(_) => true,
            crate::data::DepEntry::Attr(d) => {
                d != v
                    && d < self.vars.count()
                    && !self.vars.is_argument(d)
                    && (matches!(self.vars.tp(d).base(), Type::Tuple(_))
                        || (matches!(self.vars.tp(d).base(), Type::Function(..))
                            && depth < 8
                            && self.fn_local_captures_at(d, depth + 1)))
            }
        })
    }

    pub(crate) fn fn_ref_source_captures(&self, p: &Value) -> bool {
        if super::find_capturing_fn_ref(&self.data, p).is_some() {
            return true;
        }
        match p.unspan() {
            Value::FnRef(_, clos_var, _) => *clos_var != u16::MAX,
            Value::Var(v) => self.fn_local_captures(*v),
            // A fn read out of a struct field that can hold a closure is refused where it is
            // read unless it is called there (`@FR-L-FieldCall`), so it reaches no consumer
            // that asks this; one that only ever holds plain fns brings no record.
            Value::Call(d_nr, _) => matches!(
                self.data.def(*d_nr).returned().base(),
                Type::Function(_, _, deps, ..) if !deps.is_empty()
            ),
            Value::TupleGet(_, _) => self.stored_tuple_member_captures(p),
            // A call through a function value: the value's own type says what its answer brings.
            Value::CallRef(v, _) => matches!(
                self.vars.tp(*v).base(),
                Type::Function(_, ret, ..)
                    if matches!(ret.base(), Type::Function(_, _, deps, ..) if !deps.is_empty())
            ),
            // A block hands on its last value, and a choice the value of either arm.
            Value::Block(bl) if matches!(bl.result.base(), Type::Function(..)) => bl
                .operators
                .last()
                .is_some_and(|v| self.fn_ref_source_captures(v)),
            Value::If(_, t, f) => self.fn_ref_source_captures(t) || self.fn_ref_source_captures(f),
            _ => false,
        }
    }

    /// The four bytes to write into a fn-ref SLOT, projected out of whatever `src` is,
    /// plus the statements that must run before the write.
    ///
    /// A fn-ref slot in a vector element is four bytes holding the d_nr, while a fn-ref
    /// VALUE on the stack is a 20-byte pair — 8 bytes of d_nr plus a 12-byte closure
    /// DbRef. Writing the value straight through `OpSetInt4` takes the wrong four bytes
    /// (the high end of the slot, part of the closure DbRef) and stores a garbage d_nr
    /// that crashes when the element is later called or freed (#263). So each source
    /// shape is projected to its d_nr:
    ///
    /// * `Value::Var(v)` — a fn-ref local. `FnRefDnr(v)` projects the d_nr via `OpVarInt`.
    /// * `Value::Int(d)` — what `parse_fn_ref` lowers a bare function name to — and
    ///   `Value::Call(…)` — a call that returns a fn-ref.  Materialised into a temp first,
    ///   then projected; the temp is marked `skip_free` because its closure half is the null
    ///   sentinel and scope-exit must never dereference it.
    ///
    /// Anything else is handed back untouched, which is what the struct-field path
    /// (`emit_fn_ref_field_write`) and the #247 guard are there to judge.
    /// @PLN199 G0b-2 — `OpSetInt4(at, pos, d)` for the constant function `d` of type `fn_tp`:
    /// through a temporary, as [`Self::fn_ref_slot_dnr`] does, so the write is the
    /// variable's projection (`FnRefDnr`), where a library artifact writes the program's
    /// number of a function it numbers itself.
    pub(crate) fn fn_number_write(&mut self, at: Value, pos: Value, d: i32, fn_tp: &Type) -> Value {
        let (dnr, mut ops) = self.fn_ref_slot_dnr(&Value::Int(d), fn_tp);
        ops.push(self.cl("OpSetInt4", &[at, pos, dnr]));
        v_block(ops, Type::Void, "fn_number_write")
    }

    /// The write of function value `src` into the list element `at` names (`@FR-H-Stride`): its
    /// number, behind the statements the projection needs.  One that holds captures is refused,
    /// as in a list literal (`@C116`).
    pub(crate) fn fn_element_write(
        &mut self,
        at: Value,
        pos: Value,
        src: &Value,
        tp: &Type,
    ) -> Value {
        if !self.first_pass && self.fn_ref_source_captures(src) {
            self.refuse_capturing_closure_in_collection();
            return Value::Null;
        }
        self.fn_element_put(at, pos, src, tp)
    }

    /// [`Self::fn_element_write`] of a value known to hold no captures: one read out of a list,
    /// or a local whose source was asked.
    pub(crate) fn fn_element_put(
        &mut self,
        at: Value,
        pos: Value,
        src: &Value,
        tp: &Type,
    ) -> Value {
        let (dnr, mut ops) = self.fn_ref_slot_dnr(src, tp);
        let write = self.cl("OpSetInt4", &[at, pos, dnr]);
        if ops.is_empty() {
            return write;
        }
        ops.push(write);
        v_block(ops, Type::Void, "fn_ref_slot_set")
    }

    pub(crate) fn fn_ref_slot_dnr(&mut self, src: &Value, in_t: &Type) -> (Value, Vec<Value>) {
        match src.unspan() {
            Value::Var(v) if matches!(self.vars.tp(*v).base(), Type::Function(..)) => {
                (Value::FnRefDnr(*v), Vec::new())
            }
            // A named function (`Int(d_nr)`) goes through a temporary as a call result does,
            // so the store write is the variable's projection: a library artifact numbers
            // its own functions, and the projection is where it writes the program's
            // number instead (@PLN199 G0b-2).
            // A fn read out of a struct field (`[p.f]`) is a twenty-byte value as a call's is,
            // so it takes the same temporary; written whole into the four-byte slot it left
            // the rest on the interpreter's stack.  A field that can hold a capture never
            // reaches here (`fn_ref_source_captures`, @C116), so the temporary's closure half
            // is null and it frees nothing.
            Value::Block(bl)
                if bl.name == "fn_ref_field_read" || bl.name == "fn_ref_field_base" =>
            {
                self.fn_ref_slot_through_temp(src, in_t)
            }
            // So is the answer of a block or a choice (`f[2]!`, `if c { one } else { two }`).
            Value::Block(bl) if matches!(bl.result.base(), Type::Function(..)) => {
                self.fn_ref_slot_through_temp(src, in_t)
            }
            Value::Int(_)
            | Value::Call(_, _)
            | Value::CallRef(_, _)
            | Value::TupleGet(_, _)
            | Value::If(_, _, _)
            | Value::FnRef(_, u16::MAX, _) => self.fn_ref_slot_through_temp(src, in_t),
            _ => (src.clone(), Vec::new()),
        }
    }

    /// The four bytes of a fn value that is not a local, through a `skip_free` temporary of
    /// its fn type: the slot is written from the temporary's projection (`FnRefDnr`).
    fn fn_ref_slot_through_temp(&mut self, src: &Value, in_t: &Type) -> (Value, Vec<Value>) {
        let fn_type = in_t.without_deps();
        let src = match src.unspan() {
            Value::Int(d) if *d > 0 => self.fn_number_value(*d, &fn_type),
            _ => src.clone(),
        };
        let tmp = self.create_unique("__fn_ref_tmp", &fn_type);
        self.vars.defined(tmp);
        self.vars.set_skip_free(tmp);
        if !self.first_pass {
            self.change_var_type(tmp, &fn_type);
        }
        (Value::FnRefDnr(tmp), vec![v_set(tmp, src)])
    }

    pub(crate) fn is_field(&self, val: &Value) -> bool {
        // Plan-07 phase 1: unspan() so wraps on `.` (step 1.12) don't
        // hide the field-access shape from compound-assignment dispatch.
        if let Value::Call(o, _) = val.unspan() {
            *o == self.data.def_nr("OpGetField")
        } else {
            false
        }
    }

    /// A bare collection captured into a closure resolves, inside the closure body,
    /// to an `OpGetDbRef` of the closure-record field — a borrowed 12-byte DbRef, not
    /// a local `Var` (like a plain local) nor an `OpGetField` (like a struct field).
    /// It is still a DbRef-producing append lvalue: `coll += elem` must insert into the
    /// shared store the DbRef points at, exactly as a field target does.  Recognising it
    /// lets `parse_object` build a `Value::Insert` (not a fresh `Object`) and lets
    /// `new_record` emit `OpNewRecord`/`OpFinishRecord` against the captured DbRef.
    /// See @PLN93.
    pub(crate) fn is_captured_dbref(&self, val: &Value) -> bool {
        matches!(val.unspan(), Value::Call(o, _) if *o == self.data.def_nr("OpGetDbRef"))
    }

    /// `@FR-H-RefSet` — is this the read of a `reference<T>` POINTER field (`h.link`): an
    /// `OpGetDbRef` whose base is not a closure record?  Assigning a record to one re-points
    /// it, so a record literal is built in a record of its own rather than written into the
    /// record the field names now (`@FR-R-InPlaceLiteral` writes into a PLACE, and a pointer
    /// field's read is the record it points at, not a place of the holder's).
    pub(crate) fn reads_a_pointer_field(&self, val: &Value) -> bool {
        let Value::Call(o, args) = val.unspan() else {
            return false;
        };
        *o == self.data.def_nr("OpGetDbRef")
            && !matches!(
                args.first().map(Value::unspan),
                Some(Value::Var(v)) if *v == self.closure_param
                    || (*v < self.vars.count() && self.vars.label(*v) == "__closure")
            )
    }

    /// Is this expression a WHOLE-VALUE read of a CAPTURED variable — an `OpGetDbRef` whose
    /// BASE is the closure record itself?
    ///
    /// A closure reaches a capture through its record, so the read wears a PROJECTION's
    /// spelling while naming a whole value the author bound by NAME — the same thing a
    /// PARAMETER names.  `calls.md` `(F-ParamHeap)` and `closures.md` `(L-CapHeap)` share
    /// that value in both cases, and `binding.md` `(B-Copy)` then copies a plain bind out of
    /// it: `e = p` inside a plain function and `e = q` inside a closure are one rule wearing
    /// two ops.
    ///
    /// [`Self::is_captured_dbref`] is the LOOSE spelling of the same op and stays loose on
    /// purpose: its callers ask *"is this a DbRef-producing append lvalue"*, and an
    /// auto-`Reference` POINTER FIELD (`h.link`) belongs to that question.  A BIND has to
    /// tell the two apart, because a pointer-field read IS the `(B-View)` projection this is
    /// not — so this one asks about the base.
    pub(crate) fn reads_a_capture_whole(&self, val: &Value) -> bool {
        let Value::Call(o, args) = val.unspan() else {
            return false;
        };
        *o == self.data.def_nr("OpGetDbRef")
            && matches!(
                args.first().map(Value::unspan),
                Some(Value::Var(v)) if *v < self.vars.count() && self.vars.label(*v) == "__closure"
            )
    }

    /// Is `val` a field or an element, however deep, of a variable the closure captured?  The
    /// variable is the one outside (`@FR-L-CapHeap`), so a part of it is a place as it is there.
    pub(crate) fn place_in_a_capture(&self, val: &Value) -> bool {
        let Value::Call(d, args) = val.unspan() else {
            return false;
        };
        matches!(
            self.data.def(*d).name(),
            "OpGetField" | "OpGetVector" | "OpVectorRef"
        ) && args
            .first()
            .is_some_and(|a| self.reads_a_capture_whole(a) || self.place_in_a_capture(a))
    }

    /// Which RECORD TYPE declares the collection field that `val` reads, and at which byte
    /// offset?
    ///
    /// One home, because two questions ask it and a disagreement between them is silent: the
    /// record emission below resolves the field NUMBER against this type, and
    /// [`Self::origin_is_group_member`] asks the schema whether that same field is a member of
    /// a linked group.  Answered for a field READ (`OpGetField(base, pos, content)`) alone;
    /// `None` for every other spelling, which is what keeps both callers on the path they
    /// already have.
    /// Does the field access `val` (`OpGetField(base, pos, …)`) land on a FIELD of the record
    /// the field form would address, rather than inside one?  The owner is the one
    /// [`Self::new_record_field_op`] uses — [`Self::field_owner_and_offset`]'s, else the
    /// parent's key owner — and a position no field of it declares (a tuple member's, which
    /// is the field's offset plus the member's) answers `false`.  On pass 1 the layout is not
    /// known yet and every access answers `true`, the form it always took there.
    fn field_access_names_a_field(&self, val: &Value, parent_tp: &Type) -> bool {
        let Value::Call(_, ps) = val.unspan() else {
            return true;
        };
        let Some(Value::Int(pos)) = ps.get(1).map(Value::unspan) else {
            return true;
        };
        let owner = self.field_owner_and_offset(val, parent_tp).map_or_else(
            || {
                self.database
                    .key_owner(self.data.def(self.data.type_def_nr(parent_tp)).known_type())
            },
            |(owner, _)| owner,
        );
        if owner == u16::MAX || self.first_pass {
            return true;
        }
        match &self.database.types[owner as usize].parts {
            crate::parser::Parts::Struct(fields) | crate::parser::Parts::EnumValue(_, fields) => {
                fields.iter().any(|f| i32::from(f.position) == *pos)
            }
            _ => true,
        }
    }

    pub(super) fn field_owner_and_offset(
        &self,
        val: &Value,
        parent_tp: &Type,
    ) -> Option<(u16, u16)> {
        let Value::Call(_, ps) = val.unspan() else {
            return None;
        };
        // A captured link's list is read from the record in its slot, whose type the read says.
        let parent = match self.data.type_def_nr(parent_tp) {
            u32::MAX => self.holder_type(&self.vars, ps.first()?)?,
            d => self.data.def(d).known_type(),
        };
        // @PLN25 single-payload: appending to a NESTED collection field of a `__nullable<S>`
        // element (`b.items += […]` where `b` is a nullable element) — the field-access
        // unwrap already made `ps[0]` the dense-`S` payload sub-ref and `ps[1]` its
        // S-relative offset, so resolve the field number against the payload's `S`, NOT the
        // enum (`field_nr(enum, S_offset)` = 0 → `OpNewRecord(field=0)` = the wrong field).
        // `key_owner` maps a synth `__nullable<S>` to its payload struct; identity otherwise.
        let parent = self.database.key_owner(parent);
        let Value::Int(pos) = ps.get(1)? else {
            return None;
        };
        let pos = u16::try_from(*pos).ok()?;
        // loft#977 — the same fact for a USER struct-enum: `c.limbs` where `c: Shape`
        // and `limbs` lives in the `Circle` variant.  The enum type carries a variant
        // list and no fields, so resolving against it answers field 0 and a `u16::MAX`
        // field type, which `record_new` then uses as a type-table index.  Redirect to
        // the variant that declares the field, named by the offset AND the content type
        // the read (`OpGetField(base, pos, content)`) already resolved — two variants
        // each holding a collection put its handle at the same offset, so the offset
        // alone picks the wrong one.  Identity for a plain struct, so both halves of the
        // append still agree for every non-enum parent.
        // The content operand is matched UNSPANNED-FREE, exactly as the record emission has
        // always matched it: a spanned operand fell back to the enum itself, and widening that
        // here would change which variant a two-variant offset collision resolves to in a
        // refactor that is meant to move no answer.
        let owner = match ps.get(2) {
            Some(Value::Int(content)) => match u16::try_from(*content) {
                Ok(content) => self.database.variant_owning_field(parent, pos, content),
                Err(_) => parent,
            },
            _ => parent,
        };
        Some((owner, pos))
    }

    /// The record type a field READ reads out of, for a `&` link's origin (`d = &cv.data`).
    ///
    /// `mv_field_origin` was built for the `match` payload binding, whose parent type the arm
    /// already knows; a `&` link's bind site knows only the right-hand side, so the parent is
    /// recovered from the base it names.  Answered for `OpGetField(<local>, pos, content)`
    /// alone — a nested or computed base declines, which costs the group walk and never
    /// correctness, since declining leaves the write exactly where it was.
    pub(crate) fn field_read_parent_type(&self, val: &Value) -> Option<Type> {
        let Value::Call(d, ps) = val.unspan() else {
            return None;
        };
        if self.data.def(*d).name() != "OpGetField" {
            return None;
        }
        match ps.first().map(Value::unspan) {
            Some(Value::Var(v)) => Some(self.vars.tp(*v).clone()),
            _ => None,
        }
    }

    /// Is the field a payload binding projects a member of a LINKED COLLECTION GROUP — the one
    /// thing resolving the binding back to its field buys?
    ///
    /// `(Col-Group)` is what the resolution serves: a record entering through one member is in
    /// every member, and `Stores::record_finish` can only walk the siblings when it is handed
    /// the owning record and the field.  A field in no group has no sibling to reach, so the
    /// field spelling answers exactly what the binding answers — and the binding is the
    /// spelling that stays right when `(B-View)` MATERIALISES it (loft#1662).
    ///
    /// ⚠ Asked through `field_is_group_member`, NOT `keyed_field_is_linked`: the latter answers
    /// one direction (a field that lists its views) and so says `false` of the VIEW member,
    /// which is half of every one-vector-plus-one-keyed group.  That cost the keyed member's
    /// `&` link its sibling while the vector member's got it (loft#1664).
    fn origin_is_group_member(&self, origin: &Value, parent_tp: &Type) -> bool {
        self.field_owner_and_offset(origin, parent_tp)
            .is_some_and(|(owner, pos)| self.database.field_is_group_member(owner, pos))
    }

    /// Where a write spelled through a payload BINDING or a `&` LINK must be spelled instead —
    /// against its ORIGIN FIELD — and `None` where the binding's own spelling is right.
    ///
    /// ONE home, because two sites build the record a write adds: `build_vector_list` for a
    /// vector literal, and the keyed `+=` fast path in `expressions.rs`.  They answered
    /// differently — the keyed one never asked at all — so `d = &a.vp_look; d += [r]` reached
    /// `vp_look` and never the `vp_data` beside it, where the same link to the VECTOR member
    /// reached both (loft#1664).  A caller that forgets to ask gets the binding's own
    /// destination, which is never wrong, only blind to the siblings.
    pub(crate) fn resolved_group_write(&self, vec: u16) -> Option<(Value, Type)> {
        if self.first_pass || vec == u16::MAX {
            return None;
        }
        self.note_link_write(vec);
        let (origin, parent) = self.vars.mv_field_origin.get(&vec)?.clone();
        (self.origin_is_group_member(&origin, &parent)
            || self.in_group(&self.group_holders(&origin, Some(&parent))))
        .then_some((origin, parent))
    }

    pub(crate) fn new_record_field_op(&mut self, val: &Value, parent_tp: &Type, op: &str) -> Value {
        if let Value::Call(_, ps) = val.unspan() {
            let parent = self.field_owner_and_offset(val, parent_tp).map_or_else(
                || {
                    self.database
                        .key_owner(self.data.def(self.data.type_def_nr(parent_tp)).known_type())
                },
                |(owner, _)| owner,
            );
            let field_nr = if let Value::Int(pos) = ps[1] {
                self.database.field_nr(parent, pos)
            } else {
                0
            };
            if op == "OpNewRecord" {
                self.cl(
                    "OpNewRecord",
                    &[
                        ps[0].clone(),
                        Value::Int(i32::from(parent)),
                        Value::Int(i32::from(field_nr)),
                    ],
                )
            } else {
                self.cl(
                    "OpFinishRecord",
                    &[
                        ps[0].clone(),
                        Value::Var(0), // placeholder, caller replaces with Value::Var(elm)
                        Value::Int(i32::from(parent)),
                        Value::Int(i32::from(field_nr)),
                    ],
                )
            }
        } else {
            Value::Null
        }
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn new_record(
        &mut self,
        val: &mut Value,
        parent_tp: &Type,
        elm: u16,
        vec: u16,
        res: &[Value],
        in_t: &Type,
    ) -> Vec<Value> {
        let mut ls = Vec::new();
        // A keyed LOCAL declared `= null` owns no store, so the record would be added
        // through the null sentinel.  Build the empty collection first — `(N-Default)` —
        // here rather than at each append spelling, because every one of them reaches this
        // function to add its record and no two reach it by the same route.
        if let Some(guard) = self.keyed_local_materialise(vec) {
            ls.push(guard);
        }
        // @FR-N-Shape — `τ?` is a nullability bit over τ's own layout: every question below
        // about the element's SHAPE (a vector handle, a record, a nullable enum) is asked of
        // the peeled type, and only the nullability question reads `in_t`.  Asked of
        // `Optional(Vector)` they all answered "no", so `v += [x]` with `x: vector<T>?`
        // stored the DbRef as a 4-byte int.
        let shape = in_t.base();
        // An append enters every list of the record, so any one of them says it.
        let several = self.captured_several_read(val);
        if let Some((read, _)) = &several {
            *val = read.clone();
        }
        let is_field = self.is_field(val);
        let captured = several
            .map(|(_, record)| record)
            .or_else(|| self.captured_link_record(val, parent_tp));
        let parent_tp = captured.as_ref().unwrap_or(parent_tp);
        let ed_nr = self.data.type_def_nr(in_t);
        if ed_nr == u32::MAX && self.first_pass && crate::data::Data::type_has_unresolved(in_t) {
            // loft#944 — "never resolved" is the wrong word for it in pass 1: the element
            // names a type declared LOWER in the file, so it resolves at the end of this
            // pass and pass 2 builds the record normally.  This diagnostic is Fatal, so
            // firing it here aborted the whole compile on a program that is correct —
            // `v: vector<(integer, Q)> = [(71, Q { … })]` with `Q` below.  Emit nothing and
            // let pass 2 decide; a name that is still unresolved THERE reports below.
            return ls;
        }
        if ed_nr == u32::MAX {
            // The element type never resolved, so there is no record shape to build.  An
            // `assert_ne!` here made that an internal compiler error on ordinary source:
            // `v = [Nope { n: 1 }]` — one undefined name in a vector literal — was enough
            // to abort the compiler and send the reader looking for a compiler bug.
            //
            // The undefined name itself is always reported before this, so say nothing
            // about WHICH type is missing: by the time the element reaches here it is the
            // synthesised `never`, and naming that (or prescribing a `use` for it) points
            // at something the author never wrote.  Fatal because every caller below needs
            // a record shape, so the parse cannot usefully go on.
            // (A tuple with a member that is a bare `null` names no undefined type: it says so.)
            let said = if crate::variables::Function::holds_untyped_member(&self.data, in_t, false)
            {
                crate::variables::Function::untyped_member_message("this tuple")
            } else {
                "cannot build this record — its type never resolved".to_string()
            };
            diagnostic!(self.lexer, Level::Fatal, "{said}");
            return ls;
        }
        // P188: when the LHS local is a keyed collection
        // (sorted/hash/index/spatial<T[key]>), the container type id
        // must be the keyed-collection's own known_type so OpNewRecord
        // dispatches to sorted_new / hash::add / btree::add / etc.
        // Falling back to `vector_of(in_t)` returns the wrap-`vector<T>`
        // id which would route through `Parts::Vector` → vector_append
        // and crash with index 65535.
        //
        // P188-followup: previously this used
        // `data.def(type_def_nr(lhs_tp)).known_type`, but
        // `type_def_nr` returns the GENERIC alias (`hash` / `index`)
        // not the specific `hash<Score[name]>` instantiation.  The
        // alias's `known_type` happened to be a vector type, so
        // record_finish dispatched through `Parts::Vector` instead of
        // `Parts::Hash`/`Parts::Index` — producing 6 records for 3
        // adds (vector_finish appends without dedup) and bypassing
        // btree::add entirely (1 record for 2 adds).  Fix: register
        // the keyed-collection db type directly (idempotent — same
        // call as gen_set_first_keyed_null and the typedef walker).
        // @PLN93 (#511): the keyed-collection type that drives the record-kind dispatch
        // (`record_new`/`record_finish` read it when the field is `u16::MAX`).  Normally it is
        // the LHS local's own type.  A captured-collection target (`val` = `OpGetDbRef`) has no
        // owning var, so read the collection type the append branch passed as `parent_tp`.
        let cap_target: Option<Value> =
            if !is_field && !self.first_pass && self.is_captured_dbref(val) {
                Some(val.clone())
            } else {
                None
            };
        let keyed_src: Option<Type> = if is_field || self.first_pass {
            None
        } else if vec != u16::MAX {
            Some(self.vars.tp(vec).clone())
        } else if cap_target.is_some() {
            Some(parent_tp.clone())
        } else {
            None
        };
        let lhs_known = match keyed_src.as_ref() {
            Some(tp) => self.keyed_known_type(tp),
            _ => None,
        };
        // #246: `vv[i] += [...]` — `is_field` is true (the LHS is an indexed
        // access) but the parent is a VECTOR, not a struct, so there is no
        // struct/field to locate.  `parse_part`'s `[` branch now records the
        // indexed container's type as `parent_tp`, so a `Type::Vector` parent is
        // the signal — covering both `vv[0]` and `h.vv[0]` (a vector element
        // reached through a struct field, where `parent_tp` would otherwise be
        // the stale struct from the preceding `.field`).  Append directly to the
        // inner vector that `val`'s read yields (`ps[0]`), with `fld = u16::MAX`,
        // mirroring the plain-local path — instead of routing through
        // `new_record_field_op` (struct-only, which mis-locates a field).
        let vector_elem_target: Option<Value> = if is_field
            && matches!(parent_tp, Type::Vector(_, _))
            && let Value::Call(_, ps) = val.unspan()
            && !ps.is_empty()
        {
            Some(ps[0].clone())
        } else {
            None
        };
        // The container new elements are appended INTO — derived ONCE, because all three
        // append ops must agree on it.  `OpNewRecord`/`OpFinishRecord` may name a struct
        // field indirectly (enclosing record plus field number, no resolved handle
        // needed), but `OpAppendCopy` copies WITHIN one vector, so it can only be handed
        // that vector's own handle.  Give the copy the enclosing record instead and it
        // appends into whichever vector that resolves to — the first vector field — so
        // `Pair { a: [0; 3], b: [0; 3] }` builds `a` with seven elements and `b` with one
        // (loft#892).
        let container: Value = if let Some(target) = &vector_elem_target {
            // The inner vector that `val`'s indexed read yields.
            target.clone()
        } else if let Some(target) = &cap_target {
            // The captured collection the `OpGetDbRef` points at.
            target.clone()
        } else if is_field {
            // `val` IS the field read (`OpGetField(record, pos, vector_tp)`), so it
            // already evaluates to the field's own handle.  Unspanned, because
            // `is_field` looks through a span and the container has to agree with the
            // test that selected it — otherwise a spanned field read (`q.a = [7; 3]`,
            // `q.a += [7; 3]`, `vv[i] += [7; 3]`) misses the match below, falls back to
            // `Value::Var(u16::MAX)`, and indexes the variable table out of bounds.
            val.unspan().clone()
        } else {
            Value::Var(vec)
        };
        // Only a struct field reached directly — not through an index, not through a
        // capture — can use the field-numbered form.
        // …and only when the field access NAMES a field of its owner.  A vector that is a
        // MEMBER of a tuple-typed field (`k.p.1`) is read as `OpGetField(k, <field + member
        // offset>, …)`, an offset no field of `K` has, and `Stores::field_nr` answers `0` on a
        // miss — so the field form appended into field 0 of the record: "Cannot add to
        // none-structure 'integer'" on both backends for `k.p.1 = [9]` and `k.p.1 += [9]`
        // (loft#1689).  Such a target takes the plain form, whose container is the field
        // access itself — the vector.
        let field_form = is_field
            && vector_elem_target.is_none()
            && cap_target.is_none()
            && self.field_access_names_a_field(val, parent_tp);
        // @PLN157 § V-m — the vector reference a fused push addresses.  The plain form's
        // `container` IS the vector; the field form addresses the vector through its parent
        // record and field number, which `record_new` may REDIRECT (a `__nullable<S>`
        // payload, an enum variant's owning field) — only when it would not is the field
        // access `val` the same slot, and only then may the push take it.
        let fused_container: Option<Value> = if !field_form {
            Some(container.clone())
        } else if let Value::Call(_, ps) = val.unspan()
            && ps.len() >= 3
            && let Value::Int(pos) = ps[1]
            && let Value::Int(content) = ps[2]
            && let (Ok(pos), Ok(content)) = (u16::try_from(pos), u16::try_from(content))
        {
            let parent = self.data.def(self.data.type_def_nr(parent_tp)).known_type();
            (parent != u16::MAX
                && self.database.key_owner(parent) == parent
                && self.database.variant_owning_field(parent, pos, content) == parent)
                .then(|| val.clone())
        } else {
            None
        };
        // `(E-Asgn-Compound)` at a keyed destination, which takes no snapshot (loft#2008): a
        // literal of several elements, one of which reads the destination, stages EVERY
        // element's values ahead of the FIRST mint, in source order — the second element's
        // read must see what the destination held before the first was filed.
        // So does an append whose values call what may change the list by another name.
        let staged_answers = std::mem::take(&mut self.staged_answers);
        let stage_all = std::mem::take(&mut self.stage_before_elements)
            || !self.first_pass
                && crate::keys::append_staging_enabled()
                && res.len() > 1
                && res.iter().all(|p| matches!(p, Value::Insert(_)))
                && self.keyed_destination(vec, val)
                && match container.unspan() {
                    Value::Var(v) => Some(*v),
                    other => crate::use_analysis::projection_container_place(&self.data, other)
                        .map(|p| p.0),
                }
                .is_some_and(|root| res.iter().any(|p| p.reads_var(root)));
        let mut stage_at: Option<usize> = None;
        // The destination's reads end where the staged values of the elements that read it
        // end; the `=` clear goes there (P17-D10).
        let keyed_root_read = !self.first_pass
            && self.keyed_destination(vec, val)
            && self
                .literal_dest_root(&container)
                .is_some_and(|root| res.iter().any(|p| p.reads_var(root)));
        let mut keyed_stage_end: Option<(u16, u16)> = None;
        let link_kt = self.link_word_elem_kt(in_t);
        let record_shape = Type::Reference(ed_nr, Deps::none());
        for p in res {
            // A tuple read out of a record of the element's own shape is laid in as that record.
            let (p, shape) = match self.record_of_unbox(p, ed_nr) {
                Some(record) => (record, &record_shape),
                None => (p, shape),
            };
            // route through `vector_of` so narrow integer
            // aliases (i32, u8) produce the same narrow-element vector
            // db type as struct fields get via `fill_database`.  Without
            // this the literal-append path would register
            // `vector<integer>` (8-byte stride) into a narrow-registered
            // local, and reads would mis-align with writes.
            // The boolean outer-handle stride: for a nested
            // element (`in_t` is a vector), the OUTER vector stores 4-byte rec-id
            // HANDLES.  `vector_of(in_t)` yields the ELEMENT type whose content is
            // the inner scalar — so `record_new` strides the outer slot by the
            // inner scalar size.  ≥4 is fine, but a 1-byte `boolean` inner makes
            // adjacent handles OVERLAP.  When the inner content is <4 bytes, pass
            // the OUTER vector type (`vector(elem)`) so `record_new` strides by the
            // handle size (4).  Integer/single (≥4) and the inner scalar append
            // (`in_t` not a vector) are untouched.
            let elem_known = lhs_known.unwrap_or_else(|| self.vector_of(in_t));
            // Inside a template a vector over a type variable has no row yet (`vector_of`
            // bakes the `u16::MAX` sentinel), so there is no content to size.
            let known_tp = if matches!(shape, Type::Vector(_, _))
                && elem_known != u16::MAX
                && self.database.size(self.database.content(elem_known)) < 4
            {
                self.database.vector(elem_known)
            } else {
                elem_known
            };
            let known = Value::Int(i32::from(known_tp));
            if let Value::Return(multiply) = p {
                ls.push(self.cl(
                    "OpAppendCopy",
                    &[container.clone(), *multiply.clone(), known],
                ));
                continue;
            }
            // `@C182` — an element that is a link word is a four-byte slot, `0` when absent: the
            // append pushes an absent slot, and a value is written into it as into a `τ?`
            // field, through the place the element's read names (`out_of_line_set`).
            if let Some(kt) = link_kt {
                let (push, field) = self.link_word_push(&container, kt);
                ls.push(push);
                if self.is_null_source(p) {
                    continue;
                }
                if let Value::Insert(steps) = p {
                    // A literal writes its fields into `elm`: the record the slot is filled with.
                    ls.push(v_set(
                        elm,
                        self.cl("OpChildRecInPlace", &[field, Value::Int(kt)]),
                    ));
                    ls.extend(steps.iter().cloned());
                } else {
                    ls.push(self.out_of_line_set(field, kt, p));
                }
                continue;
            }
            // loft#1664 — a write through a VECTOR payload binding resolved to its origin field
            // (`resolved_group_write`): record the type the binding's own spelling passes, so
            // the scope pass can spell the write back to the binding where `(B-View)`
            // materialises it.  The same value the plain arm below would pass as `known`.
            if field_form
                && !self.first_pass
                && vec != u16::MAX
                && self.vars.mv_field_origin.contains_key(&vec)
            {
                // A keyed binding's own spelling dispatches on its keyed type, a vector's on
                // the element type the plain arm computes here.
                let plain = if matches!(self.vars.tp(vec).base(), Type::Vector(_, _)) {
                    Some(known_tp)
                } else {
                    let btp = self.vars.tp(vec).clone();
                    self.keyed_known_type(&btp)
                };
                if let Some(plain) = plain {
                    self.vars.group_write_views.insert(vec, plain);
                }
            }
            let fld = Value::Int(i32::from(u16::MAX));
            let app_v = if field_form {
                self.new_record_field_op(val, parent_tp, "OpNewRecord")
            } else {
                // `fld = u16::MAX` so `record_new` keys off `known` (the keyed db-type
                // resolved above), the same shape on every addressed container.
                self.cl(
                    "OpNewRecord",
                    &[container.clone(), known.clone(), fld.clone()],
                )
            };
            let mint_at = ls.len();
            ls.push(v_set(elm, app_v));
            // A freshly-created
            // vector-of-vectors element is a VECTOR HANDLE (rec-id at offset 0),
            // but `OpNewRecord` default-inits it with the mis-resolved inner
            // scalar's null sentinel.  For an 8-byte inner (`integer`/`float`)
            // the sentinel's low-32 bits are 0 (a harmless empty handle), but a
            // 4-byte `single` NaN (0x7FC00000) is a non-zero garbage rec-id →
            // wild `get_u32_raw` → SIGSEGV when later read as a rec-id.  Zero the
            // handle on EVERY construction path — the literal/`Insert` path lacked
            // it (only the copy branch below had it), so nested `single` literals
            // crashed.  No-op for the already-zero 8-byte cases.
            if !self.first_pass && matches!(shape, Type::Vector(_, _)) {
                ls.push(self.cl(
                    "OpSetInt4",
                    &[Value::Var(elm), Value::Int(0), Value::Int(0)],
                ));
            }
            if self.is_null_source(p) && Self::is_collection_type(shape) {
                // A `null` ELEMENT of a collection-typed element writes the element's 4-byte
                // record id, the slot a collection FIELD has, so it takes the field's rule
                // (`mark_collection_absent`): a NULLABLE element (`vector<vector<T>?>`) is
                // ABSENT — `DbRef::ABSENT_REC`, what `v[i] = null` writes and
                // `vector::is_absent_collection` reads — and a non-nullable one is the EMPTY
                // collection, record id `0` (`(N-Default)`).  Writing `0` for the nullable
                // element made `[[1], null]` read back `[]` and answer `v[1] == null` false
                // (@FR-N-Shape).
                //
                // The generic `set_field` below cannot take this value: `convert` made the
                // `null` a 16-byte REFERENCE sentinel, and the element's setter writes 4.
                let (_, nullable) = in_t.peel_optional();
                #[allow(clippy::cast_possible_wrap)]
                let slot = if nullable {
                    crate::keys::DbRef::ABSENT_REC as i32
                } else {
                    0
                };
                ls.push(self.cl(
                    "OpSetInt4",
                    &[Value::Var(elm), Value::Int(0), Value::Int(slot)],
                ));
            } else if matches!(
                shape,
                Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
            ) {
                let inner_nr = match shape {
                    Type::Reference(nr, _) => *nr,
                    _ => self.data.type_def_nr(in_t),
                };
                if let Value::Insert(steps) = p {
                    // Inline struct initialization: the steps already write fields into elm.
                    let (staged, steps) =
                        self.stage_append_fields(steps, elm, &container, stage_all);
                    ls.extend(steps);
                    let at = if stage_all {
                        *stage_at.get_or_insert(mint_at)
                    } else {
                        mint_at
                    };
                    let staged_len = staged.len();
                    ls.splice(at..at, staged);
                    if stage_all {
                        stage_at = Some(at + staged_len);
                    }
                    if keyed_root_read
                        && (stage_all || keyed_stage_end.is_none())
                        && staged_len > 0
                        && let Some(Value::Set(first, _)) = ls.get(at).map(Value::unspan)
                        && let Some(Value::Set(last, _)) =
                            ls.get(at + staged_len - 1).map(Value::unspan)
                    {
                        let first = keyed_stage_end.map_or(*first, |(f, _)| f);
                        keyed_stage_end = Some((first, *last));
                    }
                } else if !self.first_pass
                    && crate::keys::append_in_place_enabled()
                    && let Some((fn_nr, buf_idx, args)) = self.element_call_takes_record_buffer(p)
                {
                    // @PLN157 § V-d — the element's record exists before the call, so the
                    // call builds INTO it: its hidden buffer argument becomes the element
                    // itself, and the callee's reuse-or-allocate `OpDatabase` (the R1 guard)
                    // writes the fields where they live.  The answer is bound to a
                    // never-free temp and compared at run time: a callee that minted its
                    // own store on some path, or returned a parameter's record, answers a
                    // different store and takes today's copy — the free-source bit then
                    // releases exactly what it releases today, a store nobody else names.
                    // In place there is no copy and nothing to release.
                    let mut args = args;
                    args[buf_idx] = Value::Var(elm);
                    let ret = self.data.def(fn_nr).returned().base().clone();
                    let r = self.vars.work_refs_p2(&ret, &mut self.lexer);
                    self.vars.set_skip_free(r);
                    ls.push(v_set(r, Value::Call(fn_nr, args)));
                    // A callee that hands back a VISIBLE argument's record (`fn id(p: S)
                    // -> S { p }`) answers a store the caller still owns: the copy must not
                    // release it.  This site emits no bracket protecting the call's
                    // arguments, so it takes the conservative answer and its stated cost.
                    let free_source_bit: i32 = if self.call_gives_away_its_store(p) {
                        0x8000
                    } else {
                        0
                    };
                    // The element record was created just above: a fresh destination
                    // (`COPY_FRESH_DEST`, the flag's doc in `keys.rs`).
                    let type_nr = Value::Int(
                        i32::from(self.data.def(inner_nr).known_type())
                            | free_source_bit
                            | i32::from(crate::keys::COPY_FRESH_DEST),
                    );
                    let distinct = self.cl("OpDistinctStore", &[Value::Var(r), Value::Var(elm)]);
                    let copy = self.cl("OpCopyRecord", &[Value::Var(r), Value::Var(elm), type_nr]);
                    ls.push(v_if(distinct, copy, Value::Null));
                } else {
                    // Source is a variable, field access, or function call — the bytes
                    // must be explicitly copied into the new element slot.
                    //
                    // When the source is a STRUCT-RETURNING function call (or an
                    // inline struct-literal Object block — same shape as
                    // `copy_ref::is_struct_returning_call`), set the high
                    // bit (0x8000) on the type parameter so OpCopyRecord
                    // also frees the callee's temporary source store after
                    // the deep copy.  Without this, `vec += [fn_call()]`
                    // leaks one store per call (the `__ref_N` that the
                    // callee's `OpDatabase` allocated to build the return
                    // value).  Mirrors the existing fix in `copy_ref` for
                    // the plain-variable assignment path.  Suppressed
                    // under WASM where frame yield/resume creates store
                    // aliases that cannot yet be tracked.
                    // The answer of a staged call is read by this copy alone.
                    let staged = match p.unspan() {
                        Value::Var(v) if staged_answers.contains(v) => Some(*v),
                        _ => None,
                    };
                    #[cfg(not(feature = "wasm"))]
                    let free_source_bit: i32 = if !self.first_pass
                        && (staged.is_some() || self.call_gives_away_its_store(p))
                    {
                        0x8000
                    } else {
                        0
                    };
                    #[cfg(feature = "wasm")]
                    let free_source_bit: i32 = 0;
                    let type_nr = if self.first_pass {
                        Value::Int(i32::from(u16::MAX))
                    } else if matches!(shape, Type::Vector(_, _)) {
                        // The ELEMENT type of the outer vector, from the shared
                        // resolver — the same id the literal, slice and comprehension
                        // paths use.  `vector(db_type(inner))` named a different row:
                        // `db_type`'s scalar arm sizes a narrow int as if nullable, so
                        // a `vector<vector<u8>>` element deep-copied against a
                        // `vector<short>` row (loft#624 nested).
                        let elem_id = self
                            .data
                            .vector_element_type(in_t, &mut self.database)
                            .unwrap_or(u16::MAX);
                        Value::Int(i32::from(elem_id) | free_source_bit)
                    } else {
                        Value::Int(
                            i32::from(self.data.def(inner_nr).known_type()) | free_source_bit,
                        )
                    };
                    // The handle-zero is hoisted above (after the element
                    // is created), covering this copy path AND the literal/`Insert`
                    // path — so the destination is FRESH and the copy's own clear has
                    // nothing to release: `COPY_FRESH_DEST` (its doc in `keys.rs`) skips
                    // it.  Pass 1 carries the `u16::MAX` placeholder unflagged.
                    let type_nr = match type_nr {
                        Value::Int(n) if !self.first_pass => {
                            debug_assert!(
                                (n & i32::from(crate::keys::COPY_TP_MASK)) == (n & 0x7FFF),
                                "type id {n} collides with the OpCopyRecord flag bits"
                            );
                            Value::Int(n | i32::from(crate::keys::COPY_FRESH_DEST))
                        }
                        other => other,
                    };
                    let copy = self.cl("OpCopyRecord", &[p.clone(), Value::Var(elm), type_nr]);
                    if matches!(shape, Type::Vector(_, _)) && in_t.peel_optional().1 {
                        // A `vector<T>?` source that is null leaves the element ABSENT, as the
                        // literal `null` does (`@FR-N-Shape`) — copying nothing would leave the
                        // zeroed handle, the EMPTY vector.
                        #[allow(clippy::cast_possible_wrap)]
                        let absent = Value::Int(crate::keys::DbRef::ABSENT_REC as i32);
                        let is_null = self.cl("OpVectorIsNull", std::slice::from_ref(p));
                        let mark = self.cl("OpSetInt4", &[Value::Var(elm), Value::Int(0), absent]);
                        ls.push(v_if(is_null, mark, copy));
                    } else {
                        ls.push(copy);
                    }
                    // `@FR-H-FreeTwice` — the source-free released the construction's work-ref
                    // store inside the copy (`v += [S { op: 0, ..n }]`), while the work-ref
                    // still named it and freed it again at the scope's end, after another
                    // store had taken the slot.  The work-ref stops naming it here.
                    if free_source_bit != 0
                        && !self.first_pass
                        && let Some(w) = staged.or_else(|| object_work_ref(p, &self.vars))
                        && !append_source_disarm_off()
                    {
                        ls.push(v_set(w, self.cl("OpNullRefSentinel", &[])));
                    }
                }
            } else if let Value::Tuple(values) = p {
                // P189c — vector-element tuple literal.  Emit
                // per-attribute writes against the synthetic
                // `__tuple<T1,T2,…>` struct that P189's `tuple_def`
                // registered.  Mirrors the struct-literal path
                // (`Value::Insert` arm below) but tuple literals
                // arrive as `Value::Tuple([v0, v1, …])` without
                // pre-emitted `SetField` steps — `parse_single` at
                // src/parser/vectors.rs:223 builds a bare wrapper —
                // so we emit them here.  `ed_nr` is already the
                // synthetic struct's d_nr (`type_def_nr(Type::Tuple)`),
                // and `set_field` with an explicit attribute index
                // routes through the standard per-field layout
                // dispatch (Integer/Text/Reference/etc.).
                // @PLN25 — a member declared `S?` is STORED as the tagged `__nullable<S>`
                // (`@FR-L-Null-Tag`: an inline struct slot has no out-of-band absent value),
                // while the value was parsed against the spelling the author writes and so
                // arrives DENSE.  Build the tag here or presence is decided by the payload's
                // first byte — `S { a: 0, … }` reads back absent, and `null` reads present.
                // `emit_nullable_slot_write` is the shared home; a struct field holding the
                // same slot goes through it too.
                let src_elems = self.tuple_elements(in_t).unwrap_or_default();
                // A tuple of a type variable has no member offsets yet: each monomorph writes
                // the tuple it closes to (loft#1868).
                let open_members = (!self.first_pass && self.data.is_open_instance(ed_nr))
                    .then(|| self.data.def(ed_nr).instance_args.clone());
                if let Some(members) = open_members {
                    ls.extend(self.emit_tuple_set_ops(&Value::Var(elm), 0, &members, p.clone()));
                } else {
                    for (i, val) in values.iter().enumerate() {
                        if !self.first_pass
                            && let Type::Enum(syn, true, _) = self.data.attr_type(ed_nr, i)
                            && let Some(src_tp) = src_elems.get(i)
                            && self.needs_nullable_wrap(syn, src_tp)
                        {
                            let enum_kt = i32::from(self.data.def(syn).known_type());
                            let name = self.data.def(ed_nr).attributes[i].name.clone();
                            let pos = i32::from(
                                self.database
                                    .position(self.data.def(ed_nr).known_type(), &name),
                            );
                            let slot = self.cl(
                                "OpGetField",
                                &[Value::Var(elm), Value::Int(pos), Value::Int(enum_kt)],
                            );
                            let write =
                                self.emit_nullable_slot_write(syn, &slot, val.clone(), true);
                            ls.extend(write);
                            continue;
                        }
                        ls.push(self.set_field(ed_nr, i, 0, Value::Var(elm), val.clone()));
                    }
                }
            } else if let Value::Insert(steps) = p {
                for l in steps {
                    ls.push(l.clone());
                }
            } else if let Some(op) = self.narrow_elm_set(in_t, elm, p) {
                // @PLN25 item 2 / #624 — narrow integer element write, shared with
                // the slice-materialise site.  The fallback (an element outside the
                // narrow gate) keeps the wide `set_field` path below.
                ls.push(op);
            } else if matches!(in_t, Type::Function(..)) {
                // Plan-06 phase 4d.A.2 — a fn-ref vector element stores the 4-byte i32
                // d_nr, so the write is `OpSetInt4` (4 bytes) and not `OpSetInt` (8),
                // which would overflow into the next element's slot.  What to WRITE is
                // [`Self::fn_ref_slot_dnr`]'s job — the source is a 20-byte pair and the
                // slot is four bytes of it.  Capturing sources are rejected above (the
                // #247 guard), so discarding the closure half here is lossless.
                let (dnr_val, pre) = self.fn_ref_slot_dnr(p, in_t);
                ls.extend(pre);
                ls.push(self.cl("OpSetInt4", &[Value::Var(elm), Value::Int(0), dnr_val]));
            } else {
                ls.push(self.set_field(ed_nr, usize::MAX, 0, Value::Var(elm), p.clone()));
            }
            let finish = if field_form {
                let mut finish_v = self.new_record_field_op(val, parent_tp, "OpFinishRecord");
                // Replace placeholder Var(0) with the actual elm variable.
                if let Value::Call(_, ref mut args) = finish_v
                    && args.len() >= 2
                {
                    args[1] = Value::Var(elm);
                }
                self.finish_field_record(val, parent_tp, &Value::Var(elm), finish_v)
            } else {
                // Commit the new element into the container resolved above.
                self.cl(
                    "OpFinishRecord",
                    &[container.clone(), Value::Var(elm), known, fld],
                )
            };
            ls.push(finish);
            // @PLN157 § V-m — a scalar element on a plain vector: the three ops just
            // pushed become ONE fused push (the switch and the ops' doc in
            // `default/01_code.loft`; `keys::fused_append_enabled`).
            if !self.first_pass
                && crate::keys::fused_append_enabled()
                && !self.keyed_local_kind(vec)
                && let Some(target) = &fused_container
            {
                self.fuse_scalar_append(&mut ls, elm, target);
            } else if crate::env_once!(std::env::var_os("LOFT_TRACE_FUSE").is_some()) {
                eprintln!(
                    "[fuse] fn={} decline=gate first_pass={} keyed={} container={}",
                    self.fuse_context(),
                    self.first_pass,
                    self.keyed_local_kind(vec),
                    fused_container.is_some()
                );
            }
        }
        self.keyed_stage_end = keyed_stage_end;
        ls
    }

    /// The function a `[fuse]` trace line names: a constant's initialiser
    /// (`NAMES: vector<text> = ["a", "b"];`) is lowered outside any function, with no
    /// definition to name, and a trace must never change what compiles.
    fn fuse_context(&self) -> String {
        if (self.context as usize) < self.data.definitions.len() {
            self.data.def(self.context).name().to_string()
        } else {
            "<top level>".to_string()
        }
    }

    /// The fused scalar append (@PLN157 § V-m): when `ls` ends in exactly
    /// `elm = OpNewRecord(…) · OpSet<Kind>(elm, 0, val) · OpFinishRecord(…, elm, …)` for one
    /// of the eight scalar setter kinds, replace the three with `OpPush<Kind>(container,
    /// val)` — `container` the vector reference the caller decided (`fused_container`).  `val` moves verbatim — every
    /// conversion the literal lowering applied is already inside it.  The byte kind's setter
    /// carries a `min` bias (`OpSetByte(elm, 0, min, val)`), which moves into
    /// `OpPushByte(container, min, val)`.  The other narrow kinds (a nullable byte, a short,
    /// an unsigned int), a keyed container (`keyed_local_kind` at the call site), a record
    /// or collection element (a different setter) and the field form all fall through and
    /// keep the general path — the fallback is the shape as it was.
    fn fuse_scalar_append(&mut self, ls: &mut Vec<Value>, elm: u16, container: &Value) {
        let n = ls.len();
        let trace = crate::env_once!(std::env::var_os("LOFT_TRACE_FUSE").is_some());
        if n < 3 {
            if trace {
                eprintln!("[fuse] fn={} decline=short({n})", self.fuse_context());
            }
            return;
        }
        let name_of = |d: u32| self.data.def(d).name().to_string();
        let new_ok = matches!(&ls[n - 3], Value::Set(v, inner)
            if *v == elm
                && matches!(inner.unspan(), Value::Call(d, args)
                    if name_of(*d) == "OpNewRecord" && args.len() == 3));
        let fin_ok = matches!(&ls[n - 1], Value::Call(d, args)
            if name_of(*d) == "OpFinishRecord"
                && args.len() >= 2
                && args[1] == Value::Var(elm));
        let Value::Call(set_d, set_args) = &ls[n - 2] else {
            if trace {
                eprintln!("[fuse] fn={} decline=no-setter-call", self.fuse_context());
            }
            return;
        };
        // `OpSetByte` carries the byte's `min` bias as a fourth operand; it rides along into
        // `OpPushByte`.  Every other kind is `(elm, 0, val)`.
        let biased = name_of(*set_d) == "OpSetByte";
        let want_args = if biased { 4 } else { 3 };
        if !new_ok || !fin_ok || set_args.len() != want_args {
            if trace {
                eprintln!(
                    "[fuse] fn={} decline=shape new_ok={new_ok} fin_ok={fin_ok} nargs={}",
                    self.fuse_context(),
                    set_args.len()
                );
            }
            return;
        }
        // The container must be a PLAIN vector of a scalar kind, read off the schema and
        // not off the op shape: a one-field record (`Rec { nr }`) lowers to exactly this
        // triple, and an `index<Rec[nr]>` of them turns `OpFinishRecord` into the keyed
        // insert — fused by shape, every walk of that collection answered empty.
        let new_args = match &ls[n - 3] {
            Value::Set(_, inner) => match inner.unspan() {
                Value::Call(_, args) => args,
                _ => return,
            },
            _ => return,
        };
        let (Value::Int(tp), Value::Int(fld)) = (new_args[1].unspan(), new_args[2].unspan()) else {
            return;
        };
        if !self.fusable_scalar_vector(*tp, *fld) {
            if trace {
                eprintln!(
                    "[fuse] fn={} decline=container tp={tp} fld={fld}",
                    self.fuse_context()
                );
            }
            return;
        }
        if set_args[0] != Value::Var(elm) || set_args[1] != Value::Int(0) {
            if trace {
                eprintln!("[fuse] fn={} decline=operands", self.fuse_context());
            }
            return;
        }
        let set_name = name_of(*set_d);
        let Some((_, push)) = super::FUSED_PUSH_KINDS
            .iter()
            .find(|(set, _)| *set == set_name)
        else {
            if trace {
                eprintln!("[fuse] fn={} decline=kind {set_name}", self.fuse_context());
            }
            return;
        };
        let push_args = if biased {
            let Value::Int(_) = set_args[2].unspan() else {
                return;
            };
            vec![container.clone(), set_args[2].clone(), set_args[3].clone()]
        } else {
            vec![container.clone(), set_args[2].clone()]
        };
        ls.truncate(n - 3);
        let fused = self.cl(push, &push_args);
        ls.push(fused);
        if trace {
            eprintln!("[fuse] fn={} fused={push}", self.fuse_context());
        }
    }

    /// Does `OpNewRecord(_, tp, fld)` name a PLAIN vector whose elements are one scalar —
    /// the only container a fused push (@PLN157 § V-m) may address?  `fld == u16::MAX`
    /// means `tp` IS the vector's schema type; otherwise `tp` is the parent record and
    /// `fld` the field that holds it.  A keyed kind, an array, and a vector of records
    /// (even a one-field record, whose element build has the same three-op shape) all
    /// answer `false` and keep the general path.
    fn fusable_scalar_vector(&self, tp: i32, fld: i32) -> bool {
        use crate::database::Parts;
        let Ok(tp) = u16::try_from(tp) else {
            return false;
        };
        let vector_tp = if fld == i32::from(u16::MAX) {
            tp
        } else {
            let Ok(fld) = u16::try_from(fld) else {
                return false;
            };
            let holds = matches!(
                self.database.types.get(tp as usize).map(|t| &t.parts),
                Some(Parts::Struct(fields) | Parts::EnumValue(_, fields)) if (fld as usize) < fields.len()
            );
            if !holds {
                return false;
            }
            self.database.field_type(tp, fld)
        };
        let Some(Parts::Vector(elem)) = self
            .database
            .types
            .get(vector_tp as usize)
            .map(|t| &t.parts)
        else {
            return false;
        };
        match self.database.types.get(*elem as usize).map(|t| &t.parts) {
            // A non-null byte is the one narrow kind with a fused push (`OpPushByte`); a
            // nullable byte keeps `OpSetByteNullable` and the general path.
            Some(Parts::Base | Parts::Int(_, _) | Parts::Byte(_, false)) => true,
            // `@FR-H-Stride`, `@FR-L-Enum` — an enum with fields is a record: a variant without any writes
            // its tag alone, and that write is no element of one byte.
            Some(Parts::Enum(values)) => values.iter().all(|(variant, _)| *variant == u16::MAX),
            _ => false,
        }
    }

    /// Return the database `known_type` of a `main_vector<T>` wrapper struct,
    /// registering it on the spot if it is still unassigned (`u16::MAX`).
    ///
    /// The wrapper is normally registered by `fill_all`'s sweep, which scans
    /// struct fields and (P191) function-local keyed collections — but NOT
    /// function-local plain vectors.  When the element type only resolves on
    /// pass 2 (a cross-package forward reference whose dependency is parsed
    /// after the importing package — #375), the `main_vector<T>` wrapper is
    /// born here during pass-2 codegen, AFTER this file's `fill_all` already
    /// ran, so it never receives a `known_type`.  Codegen would then bake an
    /// `OpDatabase(db_tp=u16::MAX)` operand and crash in `set_default_value` at
    /// runtime.  Mirror the keyed-collection codegen path (`database.hash` /
    /// `database.sorted` register on demand) by filling the wrapper here; the
    /// content type is fully resolved by pass 2.
    ///
    /// `fill_database` registers the wrapper struct and adds its `vector` field,
    /// but the field's POSITION is assigned by `finish_type` (run from
    /// `database.finish()`).  That finish normally runs at end of `parse_file` —
    /// AFTER the codegen that reads the position here — so without finishing now
    /// the `vector` field sits at `u16::MAX` and `OpGetField`/`get_field` read
    /// through a bogus offset, corrupting the interpreter free path (a heap
    /// write that SIGSEGVs at teardown after the correct value prints).  Finish
    /// immediately so the position is laid out before codegen consumes it.
    pub(super) fn vector_wrapper_known_type(&mut self, vec_def: u32) -> u16 {
        let tp = self.data.def(vec_def).known_type();
        if tp != u16::MAX {
            return tp;
        }
        crate::typedef::fill_database(&mut self.data, &mut self.database, vec_def);
        self.database.finish();
        self.data.def(vec_def).known_type()
    }

    /// Does a PROJECTION member need a copy of its own, or does its root already give one?
    ///
    /// The `Value::Var` arm of [`Self::tuple_member_owned_copy`] skips a by-value heap ARGUMENT
    /// because `@FR-T-Cons` says so out loud — "a PARAMETER handed to a tuple keeps aliasing its
    /// caller: that is `B-Ref-Alias`, and it is a property of the parameter rather than of the
    /// construction".  A projection off such a parameter inherits that: the callee's own copy of
    /// the struct already makes `q.items` independent of the caller's, so copying again is a
    /// copy of a copy.  Measured: without this,
    /// `1350-a-lifetime-tuple-result-joins-a-tuple-literal.loft` gained a `__vdb` backing per
    /// exit and its three `advice[avoidable-copy]` lines lost their `line:col`, reporting `0:0`
    /// and a synthetic lambda name instead of the site the author can act on.
    ///
    /// A `&` link is the opposite case and must copy: there the root IS an argument, and what it
    /// names is the CALLER's place, so a member read through it aliases across the frame
    /// boundary (`@FR-T-Cons` names a member read through a `&(…)` link — a swap through one
    /// lost an element).  So the question is the root's TYPE, not whether it is an argument.
    fn projection_root_needs_copy(&self, val: &Value) -> bool {
        let Some(root) = val.base_var() else {
            return true;
        };
        if root >= self.vars.count() || !self.vars.is_argument(root) {
            return true;
        }
        // `@FR-N-Shape` — through `base()`, the spelling the five other "is this a link?" sites
        // use: asked bare, an `Optional` wrapper hides the link from its own test and the
        // `ir_walker_audit.py optional` ratchet counts this as a new opaque shape test.
        matches!(self.vars.tp(root).base(), Type::RefVar(_))
    }

    /// The tuple type a declaration writes for the record a call answers one in
    /// (`Reference(__tuple<…>)`); `None` for any other type.  A tuple has ONE type inside a tuple
    /// or a list, whatever built it: the record is how a call hands the value over
    /// (`@FR-T-Record`, loft#3379).  A tuple with a droppable member stays the record: a list of
    /// records releases its elements' hooks, a list of written tuples leaves them to the frame
    /// that built them (`Parser::cascade_element_for`).
    fn written_tuple(&self, tp: &Type) -> Option<Type> {
        match tp {
            Type::Reference(d, _)
                if !crate::keys::boxed_member_kept()
                    && !self.data.type_owns_droppable_anywhere(tp) =>
            {
                self.data
                    .boxed_tuple(*d)
                    .map(|t| self.data.untagged_members(&t))
            }
            // (A tuple that may be absent is no written one.)
            Type::Optional(_) => None,
            _ => None,
        }
    }

    /// The record of `td` a tuple value `v` is only read out of, member by member: written to a
    /// place of the same shape it is one record copy, or none where the call that answers it
    /// builds in the place (`@FR-T-Record`).  `None` where a member is a copy already, and for a
    /// tuple with a droppable member, whose hook runs once however the record is copied.
    pub(crate) fn record_of_unbox<'a>(&self, v: &'a Value, td: u32) -> Option<&'a Value> {
        let Value::Block(b) = v.unspan() else {
            return None;
        };
        if self.first_pass || b.name != "tuple_unbox" || td == u32::MAX {
            return None;
        }
        let [head, members] = &b.operators[..] else {
            return None;
        };
        let Value::Set(cursor, record) = head.unspan() else {
            return None;
        };
        let Type::Reference(d, _) = self.vars.tp(*cursor).base() else {
            return None;
        };
        let read_only = !members
            .any_node(&mut |n| matches!(n, Value::Block(b) if b.name == "tuple_member_copy"));
        (*d == td
            && read_only
            && !self
                .data
                .type_owns_droppable_anywhere(&Type::Reference(td, Deps::none())))
        .then_some(&**record)
    }

    /// The tuple record `val` as the written tuple a literal's member is, answering its type: its
    /// members read off the record a call filled, or off a copy of the place `val` names
    /// (`@FR-T-Cons`).  `None` for a value of any other type.
    pub(crate) fn record_as_tuple(&mut self, val: &mut Value, tp: &Type) -> Option<Type> {
        let written = self.written_tuple(tp)?;
        let Type::Tuple(elems) = written.base().clone() else {
            return None;
        };
        if self.first_pass {
            return Some(Type::Tuple(elems));
        }
        let copy = self
            .tuple_member_owned_copy(val, tp)
            .and_then(|owned| owned.deps_ref().cloned());
        let record = std::mem::replace(val, Value::Null);
        *val = self.unbox_tuple(record, &elems, false, copy.as_ref());
        Some(Type::Tuple(Self::unboxed_member_types(val, &elems)))
    }

    /// Rewrite a tuple member that names a heap LOCAL into an owned copy of it,
    /// answering the copy's type.
    ///
    /// A struct literal deep-copies a vector member into the field's own storage
    /// (`OpAppendVector(OpGetField(s, …), vl)`) and a vector literal copies its elements.  A
    /// tuple had no such storage to copy INTO — its element slot holds a `DbRef` — so it stored
    /// the source's handle and the tuple element and the local became two names for one store.
    /// Nothing at the construction said so, and `@FR-T-Cons` did not cover it.
    ///
    /// The store the copy needs does not have to belong to the TUPLE: a frame-local backing owns
    /// it and frees it at scope exit, exactly as a user-written `o: vector<T> = []; o += vl; o`
    /// does.  That is the shape emitted here, and it is the same one
    /// [`jo_copy_borrowed_arm_yield`](Self::jo_copy_borrowed_arm_yield) uses for a borrowed match
    /// arm.  Built at PARSE time and re-parsed each pass, so `create_unique` and `vector_db` stay
    /// pass-consistent.
    ///
    /// Only a NAMED non-argument local is copied.  A vector ARGUMENT aliases the caller by design
    /// (`@FR-B-Ref-Alias` — a parameter reaches the source), so copying it here would change what
    /// the caller sees; and a member that is already a fresh value has no source to diverge from.
    pub(crate) fn tuple_member_owned_copy(&mut self, val: &mut Value, tp: &Type) -> Option<Type> {
        self.tuple_member_copy(val, tp, false)
    }

    /// The copy [`tuple_member_owned_copy`](Self::tuple_member_owned_copy) makes, for a member of
    /// a tuple a plain bind takes: `m = h.p` off a PARAMETER is a copy too (`@FR-B-View-Base`),
    /// where a literal's member keeps the parameter's alias.
    pub(crate) fn tuple_member_bound_copy(&mut self, val: &mut Value, tp: &Type) -> Option<Type> {
        self.tuple_member_copy(val, tp, true)
    }

    fn tuple_member_copy(&mut self, val: &mut Value, tp: &Type, bound: bool) -> Option<Type> {
        if self.first_pass {
            return None;
        }
        // `@FR-T-Cons`'s TEXT leg.  On the interpreter a tuple's text member is a borrowed
        // string, and its type records the place it reads out of (`text["s"]`, `text["k"]`):
        // a text local, a struct field, a `vector<text>` element.  Left that way the member
        // FOLLOWED its place — `t = (s, 1); s = "z"` read `z`, a record replaced or an element
        // removed read the new text or `null` — while `--native`, which holds a `String`,
        // answered the value at construction.  The copy is the one a format string
        // already gets: the text is written into a frame-owned work text and the member
        // borrows THAT, so it depends on nothing the program can reach.  Keyed on the TYPE's
        // deps, not on the read's spelling, because a text place is read by five different
        // ops.  A member backed by a work text (a format string, an earlier copy) or read off
        // a parameter (`@FR-B-Ref-Alias`, as for every heap kind below) is left alone.
        if let Type::Text(deps) = tp.base() {
            let borrows_a_place = deps.iter().any(|&d| {
                (d as usize) < self.vars.count() as usize
                    && !self.vars.work_texts().contains(&d)
                    && !(self.vars.is_argument(d)
                        && !(bound && self.vars.tp(d).heap_def_nr().is_some()))
            });
            // A `??` answers its present value through its own `__ncc_N` temporary, which is
            // freed when the statement ends — a type with no deps says nothing about that, so
            // `(opt() ?? "d", 1.5)` stored into a local left the member reading freed text
            // (loft#1740).
            let discharge_temp = matches!(val.unspan(), Value::Block(bl) if bl.name == "ncc");
            // A BRANCH is delivered per arm below whatever its type says: left whole it reaches
            // native as one expression whose arms are a `String` and a `&str`.
            let branch = matches!(val.unspan(), Value::If(..))
                || matches!(val.unspan(), Value::Block(bl) if bl.name == "block");
            if !borrows_a_place && !discharge_temp && !branch {
                return None;
            }
            let w = self.vars.work_text_p2(&mut self.lexer);
            let mut src = std::mem::replace(val.unspan_mut(), Value::Null);
            let owned = Type::Text(Deps::none()).depending(w);
            // A branch delivers per ARM into the work text, as a plain bind of one does
            // (`try_branch_text_bind`'s `push_text_arms_into`): written whole, `(if k { s } else { "zz" }, 2)` joined
            // a `String` arm and a `&str` arm in one native expression, which rustc refused.
            // Every arm assigns the work text whole, so no clear goes ahead of them: in a loop
            // the previous round's member MOVED the work text, and a clear borrows it.
            let arms = Self::if_tail_yields_text(&src)
                || matches!(src.unspan(), Value::Block(bl) if bl.name == "block"
                    && Self::arm_yields_text(&src));
            let fill = if arms && !src.reads_var(w) {
                Self::push_text_arms_into(&mut src, w, &self.data);
                src
            } else {
                v_set(w, src)
            };
            *val.unspan_mut() = crate::data::v_block(
                vec![fill, Value::Var(w)],
                owned.clone(),
                "tuple_member_copy",
            );
            return Some(owned);
        }
        // A tuple read off a record (`h.p.0`) is the tuple of its members' reads, each a place of
        // its own: every one is asked as a member is.  One already copied answers `None`.
        if let Type::Tuple(elems) = tp.base()
            && let Value::Tuple(items) = val.unspan_mut()
        {
            let owned = self.tuple_members_copied(items, elems, bound)?;
            return Some(if tp.is_optional() {
                Type::optional(owned)
            } else {
                owned
            });
        }
        // `LOFT_NO_TUPLE_FN_LOCAL=1` (STORE_RECORDS.md § The checks) keeps the member's read.
        if matches!(tp.base(), Type::Function(..))
            && !crate::env_once!(crate::keys::env_set("LOFT_NO_TUPLE_FN_LOCAL"))
        {
            return self.tuple_member_fn_local(val, tp);
        }
        // `@FR-T-Cons`: a heap element is COPIED into the tuple.  The source is a heap LOCAL,
        // or a member read off a tuple local — the whole-tuple bind and the destructure lower
        // onto this same copy, so the member of a tuple PARAMETER copies too:
        // `u = p` is a plain bind, and `@FR-B-Copy` has no parameter carve-out (`w = v` off a
        // vector parameter copies today).  A bare heap
        // ARGUMENT as a literal member keeps its documented alias.  Anything else is a fresh
        // value with no source to diverge from.
        let src = match val.unspan() {
            Value::Var(v) => {
                // A parameter of a type that declares `OpCopy` is copied like any other source:
                // the member takes a lease of its own (`@FR-H-Copy-Lease`), so it is no alias.
                if *v >= self.vars.count()
                    || (self.vars.is_argument(*v)
                        && !tp
                            .heap_def_nr()
                            .is_some_and(|r| crate::lease::leases_whole(&self.data, r)))
                {
                    return None;
                }
                Value::Var(*v)
            }
            Value::TupleGet(base, i) => {
                if *base >= self.vars.count() {
                    return None;
                }
                Value::TupleGet(*base, *i)
            }
            // A record PROJECTION (`h.s`, `v[0]`) names a place exactly as a local
            // does, so `@FR-T-Cons` copies it too.  Stored as the handle, `(1, h.s)` and
            // `w.1 = h.s` were second names for the field's record.
            //
            // Not a record that owns a DROPPABLE: copying one out of a live container leaves the
            // resource in two records with nothing moving the container's release to the copy —
            // the double release its struct-field, payload, push and vector-literal siblings
            // already carry in `tests/ownership_drop_gate.baseline` (`c_field_field`,
            // `c_elem_push`, …).  Until that hand-off exists such a member keeps its alias, which
            // releases once.
            //
            // ⚠ `@FR-T-Cons` — the droppable question is asked of the member's TYPE, not through
            // `heap_def_nr()`.  That accessor answers `Some` for a `Reference` and a
            // struct-enum and NOTHING else, so a COLLECTION-typed projection —
            // `(s.q, s.p)` over a `vector` or `hash` field — failed the guard and fell to
            // `_ => return None`: no copy, the source's handle stored, the member a second
            // name for the field's store.  Measured in one program on both
            // backends: `vs = (s.q, s.p)` viewed its `vector<text>` field while
            // `vt = (t.1, t.0)` copied the same type off a tuple local, because those take
            // the `TupleGet` arm above.  `Data::type_owns_droppable_anywhere` is the twin
            // built for the container case — its own doc says "for a container that has no
            // def of its own (a `vector<S>`)" — and it forwards a collection to its element,
            // which is the same hazard stated for the right shape.
            //
            // A collection whose ELEMENT owns a droppable answers `false` here and takes no
            // copy — and that is not the alias it looks like: the shape is REFUSED further on,
            // by `copy-of-droppable` ("`s` still owns that member and releases it when it
            // goes"), pre-existing and on both backends.  So this arm's `false` keeps a
            // program that is refused anyway, which is why the record case's `leases_whole`
            // escape has no twin here: a collection has no def to lease, and admitting one
            // would need the element-level question plus a measurement of what the refusal
            // then has left to say.
            Value::Call(d, _)
                if crate::use_analysis::is_projection_op(&self.data, *d)
                    && match tp.heap_def_nr() {
                        Some(r) => {
                            !self.data.owns_droppable(r)
                                || crate::lease::leases_whole(&self.data, r)
                        }
                        // The parameter carve-out belongs to THIS branch alone — the record
                        // branch above copies a projection off a by-value parameter and
                        // must keep doing so.  Asked of both, it REMOVED that
                        // copy: two corpus files that the wide form left byte-identical moved
                        // (`1367-a-tagged-projection-bound-to-a-local-is-the-pointer`,
                        // `147-view-producer-invalidator-boundary`), which is a change in the
                        // opposite direction to the cure and one no value cell would have shown.
                        None => {
                            !self.data.type_owns_droppable_anywhere(tp)
                                && (bound || self.projection_root_needs_copy(val))
                        }
                    } =>
            {
                val.unspan().clone()
            }
            // A COMPOUND value — an `if`, a `match`, a block, a `??` — may answer a NAMED
            // place from one of its arms: `(c ?? v, 1)` and `(if k { v } else { w }, 1)` were
            // second names for `v`, so an append through the member reached it, on every
            // backend, while a plain bind, a struct field and a vector-literal element of the
            // same spelling copied (loft#2253).  The whole value is copied once, after it is
            // evaluated, when some arm answers a place (`compound_answers_place`); a compound
            // that only builds — a struct or vector literal is a block too — is left as the
            // fresh value it is, since copying it would orphan the record it built.  The
            // droppable guard is the projection arm's.
            v @ (Value::If(..) | Value::Block(_))
                if self.compound_answers_place(v)
                    && !self.data.type_owns_droppable_anywhere(tp)
                    && tp.heap_def_nr().is_none_or(|r| {
                        !self.data.owns_droppable(r) || crate::lease::leases_whole(&self.data, r)
                    }) =>
            {
                v.clone()
            }
            _ => return None,
        };
        self.owned_heap_copy(val, src, tp)
    }

    /// `@FR-L-CapKeep`, `@FR-T-Cons` — a fn member that brings a closure record no local of
    /// this frame names: one a call hands back (`(mkf(), 1)`).  The member is bound to a fn
    /// local first, which owns the record as `g = mkf()` does, and the tuple names that local
    /// as `(g, 1)` does; the local's own release, and its stand-down when a return hands the
    /// tuple out, are then the ones every fn local has.
    ///
    /// `None` for every other member: a lambda literal's record is the frame's own, a local
    /// releases through itself, and a struct field's closure is never a member
    /// (`@FR-L-FieldCall` refuses the read).
    fn tuple_member_fn_local(&mut self, val: &mut Value, tp: &Type) -> Option<Type> {
        let src = match val.unspan() {
            Value::Call(d, _)
                if matches!(self.data.def(*d).def_type, DefType::Function)
                    && matches!(self.data.def(*d).returned().base(), Type::Function(..)) =>
            {
                val.unspan().clone()
            }
            _ => return None,
        };
        let own = tp.without_deps();
        let w = self.create_unique("__tuple_fn", &own);
        self.vars.defined(w);
        self.change_var_type(w, &own);
        let member = own.depending(w);
        *val.unspan_mut() = crate::data::v_block(
            vec![v_set(w, src), Value::Var(w)],
            member.clone(),
            "tuple_member_copy",
        );
        Some(member)
    }

    /// `@FR-H-Free`, `@FR-T-Cons` — what a call answers inside a tuple in a tuple
    /// (`((mk(5), 2), 1)`) is bound to a local of its own first, as `k = mk(5); ((k, 2), 1)`
    /// writes it: the local releases the value, once, and runs its hooks.  A tuple releases its
    /// own members only, so such a value had no owner (loft#3086).  So is what a branch or a
    /// block hands a member at any depth: with a literal in one arm (`(if c { K { … } } else {
    /// mk(5) }, 2)`) the tuple and the literal's own work ref both freed the record, and a hook
    /// of a call's never ran.
    ///
    /// `val` is a member of a tuple; `nested` says it stands in one that is itself a member.
    /// Answers the member's type where a call in it is held now.
    /// `LOFT_NO_TUPLE_MEMBER_HOLD=1` leaves the call as it is.
    pub(crate) fn hold_unowned_members(
        &mut self,
        val: &mut Value,
        tp: &Type,
        nested: bool,
    ) -> Option<Type> {
        if self.first_pass || crate::env_once!(crate::keys::env_set("LOFT_NO_TUPLE_MEMBER_HOLD")) {
            return None;
        }
        if let Type::Tuple(tps) = tp.base() {
            let Value::Tuple(members) = val.unspan_mut() else {
                return None;
            };
            if members.len() != tps.len() {
                return None;
            }
            let mut taken = std::mem::take(members);
            let mut types = tps.clone();
            let mut held = false;
            for (m, t) in taken.iter_mut().zip(&mut types) {
                if let Some(owned) = self.hold_unowned_members(m, t, true) {
                    *t = owned;
                    held = true;
                }
            }
            if let Value::Tuple(members) = val.unspan_mut() {
                *members = taken;
            }
            return held.then_some(Type::Tuple(types));
        }
        // A call answering a VECTOR fills the buffer this frame handed it, which this frame
        // frees: held here too, it was freed twice.
        // Nor is a `T` held: a template cannot say whether its instance is a record, nor whether
        // the callee hands its argument back.
        let in_a_store = match tp.base() {
            Type::Reference(d, _) => !self.data.is_type_var_placeholder(*d),
            Type::Enum(_, true, _) => true,
            other => Self::is_keyed_collection_of(other),
        };
        // A tuple releases the record a call hands its own member, but not one that a branch or a
        // block chose: with a literal in another arm, two owners named what one of them freed.
        // Nor what a call may only hand back (`id(k)`): that is the argument's record.
        let direct = matches!(val.unspan(), Value::Call(..) | Value::CallRef(..));
        let borrows = matches!(val.unspan(), Value::Call(d, _)
            if crate::use_analysis::may_return_a_borrow(&self.data, *d));
        if (direct && !borrows && !nested) || !in_a_store || !self.brings_an_unowned_value(val) {
            return None;
        }
        // @FR-O-Proxy asks free — a VALUE that names an owner is released by it: a `??`'s temporary, a branch
        // that joins one, a member held already by the literal inside this one.  A call names
        // what it was handed, which is no owner of what it answers.  So a choice of calls may
        // answer a view on one path and a record of its own on another: it is bound to a view
        // local, and the member is a copy of that, as `k = if …; (k, 1)` writes it.
        let call = val.unspan().clone();
        if !direct && !tp.depend().is_empty() {
            if tp.heap_def_nr().is_none()
                || self.data.type_owns_droppable_anywhere(tp)
                || !self.ends_in_calls(val)
            {
                return None;
            }
            let k = self.create_unique("__tuple_src", tp);
            self.vars.defined(k);
            self.change_var_type(k, tp);
            let owned = self.owned_heap_copy(val, Value::Var(k), tp)?;
            if let Value::Block(bl) = val.unspan_mut() {
                bl.operators.insert(0, v_set(k, call));
            }
            return Some(owned);
        }
        let own = tp.without_deps();
        // The bind below copies a record a call only hands back; a keyed collection is copied
        // here, as a write of it into a member is.
        if borrows && Self::is_keyed_collection_of(tp.base()) {
            return self.owned_heap_copy(val, call, &own);
        }
        let w = self.vars.work_refs_p2(&own, &mut self.lexer);
        self.change_var_type(w, &own);
        let member = own.depending(w);
        *val.unspan_mut() = crate::data::v_block(
            vec![v_set(w, call), Value::Var(w)],
            member.clone(),
            "tuple_member_copy",
        );
        Some(member)
    }

    /// Is `v` a branch whose every arm ends in a call, a record written out, or null?  What its
    /// type names is then what the calls were handed.  An arm that ends in a local names an owner.
    fn ends_in_calls(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Null | Value::CallRef(..) => true,
            Value::Call(d, args) => {
                self.data.loft_defined(*d)
                    || args.is_empty() && self.data.def(*d).name() == "OpNullRefSentinel"
            }
            Value::If(_, yes, no) => self.ends_in_calls(yes) && self.ends_in_calls(no),
            // A record written out; a call bound to the buffer its arm was given, or copied out.
            Value::Block(bl)
                if bl.name == "Object"
                    || bl.name == Self::JOIN_ARM_OWNER
                    || bl.name == "materialized_view_return" =>
            {
                true
            }
            // `a ?? b`: the temporary that holds `a`, or `b`.
            Value::Block(bl) if bl.name == "ncc" => match bl.operators.as_slice() {
                [Value::Set(held, a), Value::If(_, yes, no)] => {
                    matches!(yes.unspan(), Value::Var(v) if v == held)
                        && self.ends_in_calls(a)
                        && self.ends_in_calls(no)
                }
                _ => false,
            },
            Value::Block(bl) => bl.operators.last().is_some_and(|l| self.ends_in_calls(l)),
            Value::Insert(ops) => ops.last().is_some_and(|l| self.ends_in_calls(l)),
            _ => false,
        }
    }

    /// Does `v` hand on what a call answered or a branch chose: the call itself, by name or
    /// through a function value, an `if`, or a block ending in one or in the local that took it
    /// (`mb(4)!`)?  Any other value is a local, a copy already made or a literal, each
    /// with an owner of its own.
    fn brings_an_unowned_value(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Call(d, _) => self.data.loft_defined(*d),
            Value::CallRef(..) => true,
            Value::If(..) => true,
            // A block's own local, copied out where the block ends (`{ k = mk(3); k }`).
            Value::Block(bl) if bl.name == "materialized_view_return" => true,
            Value::Block(bl) => match bl.operators.split_last() {
                Some((last, rest)) => match last.unspan() {
                    Value::Var(x) => rest.iter().any(|op| {
                        matches!(op.unspan(), Value::Set(y, from)
                            if y == x && self.brings_an_unowned_value(from))
                    }),
                    _ => self.brings_an_unowned_value(last),
                },
                None => false,
            },
            Value::Insert(ops) => ops.last().is_some_and(|l| self.brings_an_unowned_value(l)),
            _ => false,
        }
    }

    /// `@FR-T-Record`, `@FR-B-Copy` — a heap value WRITTEN into a tuple member (`t.0 = x`) is
    /// copied in, as a struct field's write copies it.  A literal's member may keep a
    /// parameter's alias (`@FR-T-Cons`), and [`Self::tuple_member_owned_copy`] leaves such a
    /// member and a call's answer alone; the member written to is the tuple's own, released with
    /// it, so storing a borrow there released the caller's store and wrote through to it
    /// (loft#2975).  A value that is itself a tuple literal is written member by member.
    ///
    /// The copy is made for a type that owns a droppable too, so the copy verdict sees it: such a
    /// write leases or is refused (`@FR-H-Copy-Refuse`), where the alias released twice at run
    /// time.  `LOFT_NO_TUPLE_WRITE_COPY=1` switches the copy off.
    pub(crate) fn tuple_member_write_copy(&mut self, val: &mut Value, tp: &Type) {
        if self.first_pass {
            return;
        }
        if let Type::Tuple(tps) = tp.base()
            && let Value::Tuple(members) = val.unspan_mut()
            && members.len() == tps.len()
        {
            let mut taken = std::mem::take(members);
            for (m, t) in taken.iter_mut().zip(tps) {
                self.tuple_member_write_copy(m, t);
            }
            if let Value::Tuple(members) = val.unspan_mut() {
                *members = taken;
            }
            return;
        }
        if self.tuple_member_owned_copy(val, tp).is_some()
            || crate::env_once!(crate::keys::env_set("LOFT_NO_TUPLE_WRITE_COPY"))
            || !self.may_answer_a_borrow(val)
        {
            return;
        }
        let src = val.unspan().clone();
        self.owned_heap_copy(val, src, tp);
    }

    /// May `v` answer a store something else owns — a parameter, a projection, a call that may
    /// hand back what it was given, or a branch or block ending in one?  Any other value is a
    /// construction, a copy already made or a call's own record: nothing else names it.
    fn may_answer_a_borrow(&self, v: &Value) -> bool {
        self.an_arm_answers(v, &[], &|e| match e.unspan() {
            Value::Var(x) => *x < self.vars.count() && self.vars.is_argument(*x),
            Value::Call(d, _) => {
                !self.reads_built_store(e)
                    && (crate::use_analysis::names_a_place(&self.data, *d)
                        || (matches!(self.data.def(*d).def_type, DefType::Function)
                            && crate::use_analysis::may_return_a_borrow(&self.data, *d)))
            }
            _ => false,
        })
    }

    /// Does `test` hold for what an arm of `v` ends in?  A parser temporary a block binds and
    /// answers (`y.sub[0]!` is `{ _ncr_1 = y.sub[0]; …; _ncr_1 }`, `a ?? b` binds `__ncc_1`)
    /// stands for the value it was bound to.
    pub(super) fn an_arm_answers(
        &self,
        v: &Value,
        temps: &[(u16, &Value)],
        test: &dyn Fn(&Value) -> bool,
    ) -> bool {
        match v.unspan() {
            Value::If(_, t, e) => {
                self.an_arm_answers(t, temps, test) || self.an_arm_answers(e, temps, test)
            }
            // A member copied already: its answer is the copy.
            Value::Block(bl) if bl.name == "tuple_member_copy" => false,
            // A tuple record read out: a local's is copied into the reader's own, any other
            // names what the record does.
            Value::Block(bl) if bl.name == "tuple_unbox" => match bl.operators.first() {
                Some(op) if let Value::Set(_, record) = op.unspan() => {
                    !matches!(record.unspan(), Value::Var(_))
                        && self.an_arm_answers(record, temps, test)
                }
                _ => false,
            },
            Value::Block(bl) => {
                let mut inner = temps.to_vec();
                for op in &bl.operators {
                    if let Value::Set(x, bound) = op.unspan()
                        && *x < self.vars.count()
                        && self.vars.label(*x).starts_with('_')
                        && !crate::keys::unwrapped_member_aliased()
                    {
                        inner.push((*x, bound));
                    }
                }
                bl.operators
                    .last()
                    .is_some_and(|tail| self.an_arm_answers(tail, &inner, test))
            }
            Value::Var(x) if temps.iter().any(|(t, _)| t == x) => {
                // What the temporary was bound to was read before it existed.
                let outer: Vec<(u16, &Value)> =
                    temps.iter().filter(|(t, _)| t != x).copied().collect();
                temps
                    .iter()
                    .filter(|(t, _)| t == x)
                    .any(|(_, bound)| self.an_arm_answers(bound, &outer, test))
            }
            e => test(e),
        }
    }

    /// Can the compound value `v` — an `if`, a `match`, a block, a `??` — answer a NAMED place
    /// from one of its arms?  A tail is a place when it is a local the program declared (a
    /// parser temporary, named with a leading `_`, holds a value the expression built), a
    /// member of a tuple local, or a record projection.  `@FR-T-Cons`.
    fn compound_answers_place(&self, v: &Value) -> bool {
        self.an_arm_answers(v, &[], &|e| match e.unspan() {
            // (A parameter the body writes is read through a local of its own.)
            Value::Var(x) => {
                *x < self.vars.count()
                    && (!self.vars.label(*x).starts_with('_')
                        || self.vars.promoted_from(*x) != u16::MAX)
            }
            Value::TupleGet(b, _) => *b < self.vars.count(),
            Value::Call(d, _) => {
                crate::use_analysis::names_a_place(&self.data, *d) && !self.reads_built_store(e)
            }
            // A tuple read off a record is the tuple of its members' reads.
            Value::Tuple(items) => items.iter().any(|i| self.compound_answers_place(i)),
            _ => false,
        })
    }

    /// Does the projection `v` read out of the store a list literal, or a copy, built for
    /// itself (`_vec_1 = OpGetField(__vdb_1, 0, …)`)?  What it answers is the value just made,
    /// no place something else names, so a tuple member takes it as it is (`@FR-T-Cons`).
    fn reads_built_store(&self, v: &Value) -> bool {
        crate::use_analysis::view_source_place(&self.data, v).is_some_and(|(root, _)| {
            root < self.vars.count() && self.vars.label(root).starts_with("__vdb_")
        })
    }

    /// Is `v` a tuple an `if`, a `match`, a block, a `!` or a `??` answers, with a NAMED place in
    /// one of its arms?  A plain bind of one copies it (`@FR-B-Copy`).
    /// `LOFT_NO_TUPLE_CHOICE_COPY=1` binds the place's own members.
    pub(crate) fn tuple_choice_answers_place(&self, v: &Value) -> bool {
        !self.first_pass
            && !crate::keys::tuple_choice_shared()
            && match v.unspan() {
                Value::If(..) => true,
                Value::Block(b) => b.name != "tuple_unbox",
                _ => false,
            }
            && self.compound_answers_place(v)
    }

    /// The variable the first arm of `v` that answers a named place reads.
    fn choice_place_root(&self, v: &Value) -> Option<u16> {
        let root = std::cell::Cell::new(None);
        self.an_arm_answers(v, &[], &|e| {
            let of = |e: &Value| match e.unspan() {
                Value::Var(x) | Value::TupleGet(x, _) => Some(*x),
                other => other.base_var(),
            };
            root.set(match e.unspan() {
                Value::Tuple(items) => items
                    .iter()
                    .find(|i| self.compound_answers_place(i))
                    .and_then(of),
                other => of(other),
            });
            root.get().is_some_and(|r| r < self.vars.count())
        });
        root.get().filter(|r| *r < self.vars.count())
    }

    /// Each of the member reads `items` a tuple literal's member would copy, copied; the type of
    /// the tuple they are then, `None` where none was.
    fn tuple_members_copied(
        &mut self,
        items: &mut [Value],
        elems: &[Type],
        bound: bool,
    ) -> Option<Type> {
        let mut types = elems.to_vec();
        let mut copied = false;
        for (item, tp) in items.iter_mut().zip(types.iter_mut()) {
            if let Some(owned) = self.tuple_member_copy(item, tp, bound) {
                *tp = owned;
                copied = true;
            }
        }
        copied.then_some(Type::Tuple(types))
    }

    /// `@FR-E-Once`, `@FR-T-Cons` — the record `src` a member copies, and the bind that reads it
    /// once: the copy of a nullable record tests it and then reads it, so a call in its index ran
    /// twice (`(3, h.ws[at(c, 0)])`).  The bind is a view of every local the source may lie in, the
    /// owner an arm's call is given among them.  A source whose holder nothing names is left as it
    /// is, since a bind of it would release it.
    fn member_source_once(&mut self, src: Value, tp: &Type) -> (Option<Value>, Value) {
        if !tp.is_optional() || !self.addressing_has_effects(&src) {
            return (None, src);
        }
        let mut holders = Vec::new();
        crate::scopes::projection_roots(&src, &self.data, true, &mut holders);
        if holders.is_empty() {
            holders.extend(crate::use_analysis::projection_root(&src, &self.data));
        }
        if holders.is_empty() {
            return (None, src);
        }
        let view = tp.with_deps(&Deps::frame(holders));
        let k = self.create_unique("__tuple_src", &view);
        self.vars.defined(k);
        self.change_var_type(k, &view);
        (Some(v_set(k, src)), Value::Var(k))
    }

    /// The COPY half of [`Self::tuple_member_owned_copy`]: rewrite `val` into a block that
    /// copies `src`, a heap value of type `tp`, into a frame-local backing and answers it,
    /// answering the copy's type.  A keyed collection, a record, a tuple with a heap leaf and
    /// a vector each copy as a plain bind copies them; any other type answers `None` and
    /// leaves `val` alone.  Which sources are COPIED is the caller's question — this half
    /// only builds the copy.  `@FR-B-Copy`.
    #[expect(clippy::too_many_lines, reason = "one branch per heap kind")]
    pub(crate) fn owned_heap_copy(
        &mut self,
        val: &mut Value,
        src: Value,
        tp: &Type,
    ) -> Option<Type> {
        // The KEYED half of `D-tup-4`, closed with the copy the keyed family already has.
        // `OpReplaceKeyed` is what a STRUCT literal emits for a keyed member (`S { h: a }`),
        // and a tuple RETURN copies through the synthetic `__tuple<…>` record — so both
        // siblings `(T-Cons)` names were already independent and only the tuple LITERAL
        // aliased.  The register left this open because the shape was a codegen ICE; that is
        // fixed (the `TuplePut` arm), and what remained was reaching for the copy.
        //
        // The copy keeps the SOURCE's nullability.  `keyed_known_type` is nullability-agnostic
        // so the store type is the same either way, but a tuple's element slot is `τ?` when
        // the source is, and a dense-typed copy loses its ownership dep entering that slot —
        // which leaks the copy's store.
        // The backing is created OWNED.  The member's type may carry the deps of the tuple it
        // was read from — a copied tuple's member depends on the literal's own backing — and a
        // backing that inherited them would be read as a borrow and never freed.
        let owned_create = tp.with_deps(&Deps::none());
        // The backing for a KEYED or STRUCT member is a function-scope work ref (`__ref_N`),
        // the same temp an inline record literal mints: declared at the body's top and freed
        // at function exit, so a copy built inside an ARGUMENT tuple (`show((s, 5))`) is
        // released too.  A block-scoped local was the block's own value and nothing freed it
        // there.  The vector branch's store is its `__vdb`, which already has that discipline.
        if is_keyed(tp) {
            let keyed_tp = owned_create.clone();
            let kt = self.keyed_known_type(&keyed_tp)?;
            let o = self.vars.work_refs(&keyed_tp, &mut self.lexer);
            if o == u16::MAX {
                return None;
            }
            let db = self.cl("OpDatabase", &[Value::Var(o), Value::Int(i32::from(kt))]);
            let copy = self.cl(
                "OpReplaceKeyed",
                &[src, Value::Var(o), Value::Int(i32::from(kt))],
            );
            let ops = vec![v_set(o, Value::Null), db, copy, Value::Var(o)];
            // DEPENDING on `o`, exactly as the vector branch's result does: that dep is what
            // tells the scope pass the copy's store has an owner in this frame.
            let owned_tp = keyed_tp.depending(o);
            *val.unspan_mut() = crate::data::v_block(ops, owned_tp.clone(), "tuple_member_copy");
            return Some(owned_tp);
        }
        // A STRUCT (or struct-enum) member: the record is copied into a frame-local backing
        // the same way (`OpDatabase` + `OpCopyRecord`, the shape a whole-value struct bind
        // emits).  A nullable source copies only when it holds a record — a null stays null,
        // which `OpCopyRecord` alone would turn into a default record.
        if let Some(d_nr) = match tp.base() {
            Type::Reference(d, _) | Type::Enum(d, true, _) => Some(*d),
            _ => None,
        } {
            // A member typed by a generic's TYPE VARIABLE is not copied here.  Its record
            // row is the template placeholder (`__typevar_T`), which no record may be
            // allocated with (loft#1070's guard), and what the member IS — a scalar with
            // nothing to copy, or a record — is decided per instantiation, after this parse.
            // So the generic keeps the pre-copy layout here, the element slot holding the
            // local's handle, and the copy is made per instantiation.
            let kt = self.data.def(d_nr).known_type();
            if kt == u16::MAX {
                return None;
            }
            // The PASS-2-ONLY sequence, because this whole function is guarded by
            // `!self.first_pass` and a mint that can fire only on pass 2 must not draw from
            // the shared `__ref_N` names.  The shared mint deliberately re-finds a promoted
            // RETURN BUFFER when the type matches — pass 2 re-claiming a name for the same
            // ROLE is how the buffer is found again (`Vars::retypes_argument`) — and a
            // member's backing is a different role, so sharing the sequence made the
            // member's store and the buffer ONE variable in any function returning that
            // record, where the materialised-view return re-mints the buffer before copying
            // into it (loft#1509; loft#848 is the same collision at a block used as a
            // value).  `work_refs_p2` is otherwise identical.
            let o = self.vars.work_refs_p2(&owned_create, &mut self.lexer);
            if o == u16::MAX {
                return None;
            }
            let (held, src) = self.member_source_once(src, tp);
            let db = self.cl("OpDatabase", &[Value::Var(o), Value::Int(i32::from(kt))]);
            let copy = self.cl(
                "OpCopyRecord",
                &[src.clone(), Value::Var(o), Value::Int(i32::from(kt))],
            );
            let fill = if matches!(tp, Type::Optional(_))
                && let Some(is_null) = self.null_test(src, tp, false)
            {
                // (In a loop the backing still names the record of an earlier round.)
                let ended = self.cl("OpFreeRef", &[Value::Var(o)]);
                let none = self.cl("OpNullRefSentinel", &[]);
                crate::data::v_if(
                    is_null,
                    crate::data::v_block(
                        vec![ended, v_set(o, none)],
                        Type::Void,
                        "tuple_member_copy_none",
                    ),
                    crate::data::v_block(vec![db, copy], Type::Void, "tuple_member_copy_fill"),
                )
            } else {
                crate::data::v_block(vec![db, copy], Type::Void, "tuple_member_copy_fill")
            };
            let mut ops = Vec::from_iter(held);
            ops.extend([v_set(o, Value::Null), fill, Value::Var(o)]);
            let owned_tp = owned_create.depending(o);
            *val.unspan_mut() = crate::data::v_block(ops, owned_tp.clone(), "tuple_member_copy");
            return Some(owned_tp);
        }
        // A nested TUPLE member with a heap leaf: hold the inner tuple once, then copy each
        // of ITS heap members through this same function — the copy is one level deep per
        // call and recursion reaches every leaf.
        if let Type::Tuple(elems) = tp
            && elems.iter().any(|e| !crate::data::is_scalar(e.base()))
        {
            // The hold BORROWS its source; it is the one branch here that mints no store.
            // The three above create a backing (`OpDatabase` + a copy) and so are created
            // with `owned_create`, whose empty dep list is `@FR-O-Proxy`'s proxy for "this
            // binding owns its store" — which is what places their free.  This hold only
            // names the source tuple so each member can be read once, so `@FR-O-Borrow`
            // applies instead: it is tracked and never frees, and `@FR-O-Derived` then
            // derives no free for it.  Created with the SOURCE's dep, since `with_deps`
            // carries a tuple's dep into every element and the free is decided per element.
            let base = match &src {
                Value::Var(v) => *v,
                Value::TupleGet(b, _) => *b,
                // A member of a member (`t.0.1`) lives in the tuple its temp was read out of; a
                // choice in the place its first naming arm reads.
                other => match crate::use_analysis::nested_member_read(other) {
                    Some((tmp, ..)) => tmp,
                    None => self
                        .choice_place_root(other)
                        .or_else(|| tp.depend().first().copied())?,
                },
            };
            let hold_tp = tp.depending(base);
            let h = self.create_unique("tuphold", &hold_tp);
            if h == u16::MAX {
                return None;
            }
            self.vars.defined(h);
            // Which member this hold is a view OF — the one fact its own type cannot carry.
            // The dep above names the base variable and nothing else, so a copy reading a
            // leaf through this hold has no way back to the tuple whose type pairs that leaf
            // with its work-ref (`scopes::tuple_member_backing`, `formal/heap-history.md D-heap-1`).
            let member = match &src {
                Value::TupleGet(_, i) => Some(*i),
                _ => None,
            };
            self.vars.tuphold_origin.insert(h, (base, member));
            let mut members: Vec<Value> = Vec::with_capacity(elems.len());
            let mut types = elems.clone();
            for (i, t) in elems.iter().enumerate() {
                let mut m = Value::TupleGet(h, i as u16);
                if let Some(owned) = self.tuple_member_owned_copy(&mut m, t) {
                    types[i] = owned;
                }
                members.push(m);
            }
            let owned_tp = Type::Tuple(types);
            let ops = vec![v_set(h, src), Value::Tuple(members)];
            *val.unspan_mut() = crate::data::v_block(ops, owned_tp.clone(), "tuple_member_copy");
            return Some(owned_tp);
        }
        let Type::Vector(b, _) = tp.base() else {
            return None;
        };
        let elm = (**b).clone();
        let o = self.create_unique("tupcopy", &owned_create);
        if o == u16::MAX {
            return None;
        }
        self.vars.defined(o);
        let mut ops = self.vector_db(&elm, o);
        let elem_tp = self.append_elem_tp(&elm);
        if tp.is_optional() {
            // A copy of an absent list is absent (`@FR-L-Null`): the replace carries the null, as
            // it does for a plain bind, and reads the source once.
            ops.push(self.cl(
                "OpReplaceVector",
                &[Value::Var(o), src, Value::Int(elem_tp)],
            ));
        } else {
            // The clear says once, where the replace is: a no-op on a fresh store and correct on
            // a reused one — the same reason the match-arm copy beside this one clears.
            ops.push(self.cl("OpClearVector", &[Value::Var(o)]));
            ops.push(self.cl("OpAppendVector", &[Value::Var(o), src, Value::Int(elem_tp)]));
        }
        ops.push(Value::Var(o));
        let owned_tp = owned_create.depending(o);
        *val.unspan_mut() = crate::data::v_block(ops, owned_tp.clone(), "tuple_member_copy");
        Some(owned_tp)
    }

    /// A capturing lambda a `yield` hands over gets STORES OF ITS OWN — `@FR-G-Own`'s lambda
    /// clause.  Every HEAP capture the closure
    /// record would have named (`OpSetDbRef(__clos, pos, v)`, a handle to the generator's own
    /// local) is copied into a fresh local first, and the record names — and so ADOPTS
    /// (`@FR-L-CapOwn`) — the copy.  The generator keeps `v`; the consumer's closure releases
    /// its copy when it dies.  A record, a vector and a keyed collection copy as a plain bind
    /// copies them; a type that owns a droppable is refused, as a yield of an existing one is
    /// (`@FR-H-Copy-Refuse`).  A scalar or text capture is already a value in the record.
    ///
    /// Shared, the capture was a handle into the generator's frame: a closure kept past the
    /// generator read a released store, and two lambdas over one `v` corrupted it on both
    /// backends, differently.  The store the rebuild DISPLACED (the previous pass's record) is
    /// the consumer's now, so the displaced release the build prefixes is dropped with it.
    ///
    /// @C128 — a yielded lambda owns copies of what it captures.
    pub(crate) fn yield_owned_closure(&mut self, val: &mut Value) {
        if self.first_pass {
            return;
        }
        let Value::Block(bl) = val.unspan_mut() else {
            return;
        };
        if bl.name != "fn_ref_with_closure" {
            return;
        }
        let Some(Value::FnRef(_, w, _)) = bl.operators.last().map(Value::unspan) else {
            return;
        };
        let w = *w;
        if w == u16::MAX {
            return;
        }
        let set_dbref = self.data.def_nr("OpSetDbRef");
        let ops = std::mem::take(&mut bl.operators);
        // Everything before the record's own `Set(w, Null)` is the displaced release.
        let start = ops
            .iter()
            .position(|o| matches!(o, Value::Set(v, n) if *v == w && matches!(**n, Value::Null)))
            .unwrap_or(0);
        let mut out = Vec::with_capacity(ops.len());
        for op in ops.into_iter().skip(start) {
            let Value::Call(d, args) = &op else {
                out.push(op);
                continue;
            };
            let captured = match (
                args.first().map(Value::unspan),
                args.get(2).map(Value::unspan),
            ) {
                (Some(Value::Var(r)), Some(Value::Var(c))) if *d == set_dbref && *r == w => {
                    Some(*c)
                }
                _ => None,
            };
            let Some(c) = captured else {
                out.push(op);
                continue;
            };
            let tp = self.vars.tp(c).clone();
            if matches!(tp.base(), Type::RefVar(_)) {
                out.push(op);
                continue;
            }
            if self.data.type_owns_droppable_anywhere(tp.base()) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "cannot yield a lambda that captures `{}` — a yielded lambda gets a copy of \
                     what it captures, and `{}` owns a resource, so the copy would release it a \
                     second time",
                    self.vars.name(c),
                    tp.source_name(&self.data)
                );
                out.push(op);
                continue;
            }
            let Some((copy_ops, o)) = self.yield_capture_copy(c, &tp) else {
                out.push(op);
                continue;
            };
            out.extend(copy_ops);
            // The copy reads `c` here, as `b = a` does: once the flag is cleared below, the
            // never-read lint counts this read in place of the capture.
            self.var_usages(c, true);
            let mut args = args.clone();
            args[2] = Value::Var(o);
            out.push(Value::Call(*d, args));
            self.vars.set_captured(o);
            let key = (self.context, c);
            let copied = self.yield_copied_captures.entry(key).or_insert(0);
            *copied += 1;
            if self.closure_capture_builds.get(&key).copied().unwrap_or(0) <= *copied {
                // Every record that captured `v` so far took a copy: the generator's `v` is
                // its own again, and its frame releases it.  A later kept build marks it again.
                self.vars.clear_captured(c);
            }
        }
        bl.operators = out;
    }

    /// `@FR-G-Own` — a yield hands the consumer a lambda it owns, and only a lambda written at
    /// the yield gets the copies of its captures that make it so ([`Self::yield_owned_closure`]).
    /// A fn value that holds a closure this frame keeps — a local bound to a lambda, to another
    /// such local or to a call's closure (`f = fn…; yield f`) — names the generator's own record,
    /// and so does a fn capture of one inside a yielded lambda (`yield fn() { f() }`).  Handed
    /// over as it is, the consumer and the generator would each release that record (loft#2909),
    /// so each is refused; the lambda written in place, or the call that makes it, is the cure.
    /// A plain fn (no closure) is a value and passes: [`Self::fn_local_captures`] answers no.
    pub(crate) fn refuse_yielded_closure_holder(&mut self, val: &Value, r_type: &Type) {
        if self.first_pass || crate::keys::yield_fn_refuse_off() {
            return;
        }
        if !matches!(r_type.base(), Type::Iterator(inner, ..) if matches!(inner.base(), Type::Function(..)))
        {
            return;
        }
        // A fn member of a local tuple may hold a closure the tuple keeps: read as
        // `fn_local_captures` reads a local bound from a tuple (any tuple dependency captures).
        let held = match val.unspan() {
            Value::Var(f)
                if *f < self.vars.count()
                    && !self.vars.is_argument(*f)
                    && self.fn_local_captures(*f) =>
            {
                Some(self.vars.name(*f).to_string())
            }
            Value::TupleGet(t, i)
                if *t < self.vars.count()
                    && !self.vars.is_argument(*t)
                    && matches!(self.vars.tp(*t).base(), Type::Tuple(elems)
                        if elems.get(usize::from(*i)).is_some_and(|e| matches!(e.base(), Type::Function(..)))) =>
            {
                Some(format!("{}.{i}", self.vars.name(*t)))
            }
            _ => None,
        };
        if let Some(name) = held {
            diagnostic!(
                self.lexer,
                Level::Error,
                "cannot yield `{name}` — a yield hands the consumer a lambda it owns, and \
                 `{name}` holds a closure this generator keeps, so both would release it. Yield \
                 the lambda written in place (`yield fn(…) {{ … }}`), or the call that makes it"
            );
            return;
        }
        let Value::Block(bl) = val.unspan() else {
            return;
        };
        if bl.name != "fn_ref_with_closure" {
            return;
        }
        let set_dbref = self.data.def_nr("OpSetDbRef");
        let fn_closure = self.data.def_nr("OpFnRefClosure");
        for op in &bl.operators {
            let Value::Call(d, args) = op.unspan() else {
                continue;
            };
            if *d != set_dbref {
                continue;
            }
            let Some(Value::Call(c_op, c_args)) = args.get(2).map(Value::unspan) else {
                continue;
            };
            let Some(Value::Var(c)) = c_args.first().map(Value::unspan) else {
                continue;
            };
            if *c_op != fn_closure
                || *c >= self.vars.count()
                || self.vars.is_argument(*c)
                || !self.fn_local_captures(*c)
            {
                continue;
            }
            let name = self.vars.name(*c).to_string();
            diagnostic!(
                self.lexer,
                Level::Error,
                "cannot yield a lambda that captures `{name}` — a yielded lambda gets a copy of \
                 what it captures, and `{name}` holds a closure, which is not copied: write \
                 `{name}`'s lambda in the one yielded, or capture what `{name}` reads"
            );
            return;
        }
    }

    /// The owned copy [`Self::yield_owned_closure`] hands a record in place of capture `c`,
    /// and the ops that build it — the copy a plain bind makes of each heap kind.
    fn yield_capture_copy(&mut self, c: u16, tp: &Type) -> Option<(Vec<Value>, u16)> {
        let owned = tp.with_deps(&Deps::none());
        if let Type::Vector(elm, _) = owned.base() {
            let elm = (**elm).clone();
            let o = self.create_unique("ycap", &owned.base().clone());
            self.vars.defined(o);
            let mut ops = self.vector_db(&elm, o);
            let elem_tp = self.append_elem_tp(&elm);
            ops.push(self.cl(
                "OpAppendVector",
                &[Value::Var(o), Value::Var(c), Value::Int(elem_tp)],
            ));
            return Some((ops, o));
        }
        if is_keyed(&owned) {
            let kt = self.keyed_known_type(&owned)?;
            let o = self.create_unique("ycap", &owned.base().clone());
            self.vars.defined(o);
            let ops = vec![
                v_set(o, Value::Null),
                self.cl("OpDatabase", &[Value::Var(o), Value::Int(i32::from(kt))]),
                self.cl(
                    "OpReplaceKeyed",
                    &[Value::Var(c), Value::Var(o), Value::Int(i32::from(kt))],
                ),
            ];
            return Some((ops, o));
        }
        let d_nr = match owned.base() {
            Type::Reference(d, _) | Type::Enum(d, true, _) => *d,
            _ => return None,
        };
        let kt = self.data.def(d_nr).known_type();
        if kt == u16::MAX {
            return None;
        }
        let o = self.create_unique("ycap", &owned.base().clone());
        self.vars.defined(o);
        let ops = vec![
            v_set(o, Value::Null),
            self.cl("OpDatabase", &[Value::Var(o), Value::Int(i32::from(kt))]),
            self.cl(
                "OpCopyRecord",
                &[Value::Var(c), Value::Var(o), Value::Int(i32::from(kt))],
            ),
        ];
        Some((ops, o))
    }

    /// Make the value a `yield` hands over one the consumer owns — `@FR-G-Own`.  What an
    /// advance produces is the consumer's, so the generator must
    /// not still hold it once it is yielded.
    ///
    /// A FRESH value — a record built in place, or a call result that views none of the
    /// generator's variables — is handed over as it is: the temp holding it is the one
    /// [`yield_handed_temps`](crate::coroutine_layout::yield_handed_temps) names, and the
    /// generator forgets that temp at the yield.  An EXISTING value — a local, a parameter, a
    /// member, or a call result that views one — is COPIED into a store of its own first,
    /// because `@FR-H-Move` does not list a yield among the positions that move: a later change
    /// the generator makes must not reach the consumer's value, and the consumer releasing its
    /// value must not release the generator's.  A type that owns a droppable is refused there
    /// (`@FR-H-Copy-Refuse`): the copy would be a second structure releasing the resource again.
    pub(crate) fn yield_owned_value(&mut self, val: &mut Value, tp: &Type) {
        if !matches!(tp.base(), Type::Tuple(_)) && self.value_is_fresh(val, tp) {
            return;
        }
        self.yield_copied_value(val, tp);
    }

    /// [`Self::yield_owned_value`] for a value already known to EXIST: the copy its type needs,
    /// or nothing for a type a yield does not hand over (a scalar, a text).
    ///
    /// A monomorph asks this directly (`settle_parametric_yield_copies`): whether the value is
    /// fresh was decided in the template, where its type still named the place it was read
    /// from, and the copy's own type does not say it.
    pub(crate) fn yield_copied_value(&mut self, val: &mut Value, tp: &Type) {
        if self.first_pass || !crate::coroutine_layout::yield_handed_over(tp) {
            return;
        }
        if let Type::Tuple(elems) = tp.base() {
            self.yield_owned_tuple(val, elems);
            return;
        }
        if self.data.type_owns_droppable_anywhere(tp) {
            // `@FR-H-Copy-Refuse` — no function answers a value with a resource that something
            // else still holds: handing back a parameter, a capture or a part of one is refused
            // where that function is compiled.  So the answer of a function value is new.
            if matches!(val.tail().unspan(), Value::CallRef(..)) {
                return;
            }
            diagnostic!(
                self.lexer,
                Level::Error,
                "cannot yield an existing `{}` here — a yield hands the consumer a copy it owns, \
                 and `{}` owns a resource, so the copy would release it a second time. Yield a \
                 value built here instead (a literal, or a call that builds one)",
                tp.source_name(&self.data),
                tp.source_name(&self.data)
            );
            return;
        }
        self.yield_copy(val, tp, "OpCopyRecord");
    }

    /// The copy [`Self::yield_copied_value`] makes of `val`, a record or a vector of type `tp`,
    /// into a backing of its own; `fill` is the operator that fills a record's.
    fn yield_copy(&mut self, val: &mut Value, tp: &Type, fill: &str) {
        let rec = tp.heap_def_nr();
        // The copy's backing is created OWNED: the value's own type may carry the deps of the
        // place it was read from, and a backing that inherited them would read as a borrow.
        let owned_create = tp.with_deps(&Deps::none());
        let src = val.clone();
        if let Some(d_nr) = rec {
            let kt = self.data.def(d_nr).known_type();
            if kt == u16::MAX {
                return;
            }
            // The pass-2-only work-ref sequence, for the reason `tuple_member_owned_copy`
            // gives: this backing's role is not the return buffer's.
            let o = self.vars.work_refs_p2(&owned_create, &mut self.lexer);
            if o == u16::MAX {
                return;
            }
            let db = self.cl("OpDatabase", &[Value::Var(o), Value::Int(i32::from(kt))]);
            // A null yields null: `OpCopyRecord` alone would turn it into a default record.  The
            // test and the copy read ONE value, so what a call answers is held for them.
            let (held, mut src) = self.member_source_once(src, tp);
            let mut answers = Vec::new();
            if matches!(tp, Type::Optional(_)) && matches!(src.unspan(), Value::CallRef(..)) {
                let item = self.create_unique("yielditem", tp);
                if item != u16::MAX {
                    self.vars.defined(item);
                    answers.push(v_set(item, std::mem::replace(&mut src, Value::Var(item))));
                }
            }
            let copy = self.cl(
                fill,
                &[src.clone(), Value::Var(o), Value::Int(i32::from(kt))],
            );
            let fill = if matches!(tp, Type::Optional(_))
                && let Some(is_null) = self.null_test(src, tp, false)
            {
                v_if(
                    is_null,
                    Value::Null,
                    v_block(vec![db, copy], Type::Void, "yield_copy_fill"),
                )
            } else {
                v_block(vec![db, copy], Type::Void, "yield_copy_fill")
            };
            let owned_tp = owned_create.depending(o);
            let mut ops = Vec::from_iter(held);
            ops.push(v_set(o, Value::Null));
            ops.append(&mut answers);
            ops.push(fill);
            ops.push(Value::Var(o));
            *val = v_block(ops, owned_tp, "yield_copy");
            return;
        }
        let Type::Vector(b, _) = tp.base() else {
            return;
        };
        let elm = (**b).clone();
        let o = self.create_unique("yieldcopy", &owned_create);
        if o == u16::MAX {
            return;
        }
        self.vars.defined(o);
        let mut ops = self.vector_db(&elm, o);
        let elem_tp = self.append_elem_tp(&elm);
        let args = [Value::Var(o), src, Value::Int(elem_tp)];
        // An absent vector stays absent (`@FR-L-Null`): appended, it would become the empty one.
        // The replace carries the absence over and reads the source once.
        if matches!(tp, Type::Optional(_)) {
            ops.push(self.cl("OpReplaceVector", &args));
        } else {
            ops.push(self.cl("OpClearVector", &[Value::Var(o)]));
            ops.push(self.cl("OpAppendVector", &args));
        }
        ops.push(Value::Var(o));
        *val = v_block(ops, tp.with_deps(&Deps::frame1(o)), "yield_copy");
    }

    /// The tuple half of [`Self::yield_owned_value`].
    // A TUPLE hands over each heap member: a literal's members one by one, and a tuple
    // the generator holds through a literal of its members, which copies each of them.
    fn yield_owned_tuple(&mut self, val: &mut Value, elems: &[Type]) {
        if let Value::Var(t) = val.unspan()
            && *t < self.vars.count()
            && (self.vars.is_argument(*t) || !self.vars.is_compiler_generated(*t))
        {
            let t = *t;
            *val = Value::Tuple(
                (0..elems.len())
                    .map(|i| Value::TupleGet(t, i as u16))
                    .collect(),
            );
        }
        if let Value::Tuple(items) = val.unspan_mut() {
            for (item, elm) in items.iter_mut().zip(elems.to_vec()) {
                self.yield_owned_value(item, &elm);
            }
        }
        // A tuple RECORD held by an existing value (`t = mkp(5); yield t`) arrives unboxed
        // through a work-ref that VIEWS it: its members are that value's, so each is copied
        // like a literal's member.  Handed over as they were, the consumer released `t`'s
        // record and the generator released it again (`@FR-H-FreeTwice`).  A record a CALL
        // just filled is the yield's own and is handed over whole
        // (`coroutine_layout::yield_handed_temps`).
        if let Value::Block(bl) = val.unspan_mut()
            && bl.name == "tuple_unbox"
            && matches!(bl.operators.first().map(Value::unspan),
                Some(Value::Set(_, r)) if !matches!(r.unspan(), Value::Call(..) | Value::CallRef(..)))
            && !crate::keys::unbox_yield_handover_off()
            && let Some(Value::Tuple(items)) = bl.operators.last_mut().map(Value::unspan_mut)
        {
            for (item, elm) in items.iter_mut().zip(elems.to_vec()) {
                self.yield_owned_value(item, &elm);
            }
        } else if let Value::Block(bl) = val.unspan_mut()
            && bl.name == "tuple_unbox"
            && !crate::env_once!(std::env::var_os("LOFT_NO_UNBOX_MEMBER_COPY").is_some())
            && let Some(Value::Tuple(items)) = bl.operators.last_mut().map(Value::unspan_mut)
        {
            self.yield_members_apart(items, elems);
        }
    }

    /// `@FR-G-Own`, `@FR-H-FreeTwice` — the members of the record a call answered, for a
    /// consumer that releases each of them: one heap member takes the record's store along, and every other is moved into a store of its own.  The bytes that stay behind go
    /// with the record's store and their hook is not run, so a member that owns a resource is
    /// released once.  A nullable member may hold nothing to release, so it never takes the store
    /// along; where every heap member is nullable the generator keeps the record and releases it
    /// (`coroutine_layout::unboxed_answer`).
    fn yield_members_apart(&mut self, items: &mut [Value], elems: &[Type]) {
        fn flat<'a>(items: &'a mut [Value], elems: &[Type], out: &mut Vec<(&'a mut Value, Type)>) {
            for (item, elm) in items.iter_mut().zip(elems) {
                if let Type::Tuple(tps) = elm.base()
                    && matches!(item.unspan(), Value::Tuple(_))
                {
                    if let Value::Tuple(inner) = item.unspan_mut() {
                        flat(inner, tps, out);
                    }
                } else if crate::data::holds_dbref(elm) {
                    out.push((item, elm.clone()));
                }
            }
        }
        let mut members = Vec::new();
        flat(items, elems, &mut members);
        let keeps = members.iter().position(|(_, t)| !t.is_optional());
        for (i, (item, elm)) in members.into_iter().enumerate() {
            if keeps != Some(i) {
                self.yield_copy(item, &elm, "OpMoveField");
            }
        }
    }

    /// Is the value FRESH — held by nothing of the function's but the compiler temp it was
    /// built in?  A record built in place ends in such a temp, and a call result is fresh
    /// unless its type views one of the function's own variables or parameters.  Anything the
    /// author named — a local, a parameter, a member read, a view — is an existing value.
    /// Two readers: what a `yield` may hand over without a copy
    /// ([`Self::yield_owned_value`]), and what a concatenation's destination may adopt
    /// ([`Self::concat_may_adopt`]).
    fn value_is_fresh(&self, val: &Value, tp: &Type) -> bool {
        let named = |v: u16| {
            v < self.vars.count()
                && (self.vars.is_argument(v) || !self.vars.is_compiler_generated(v))
        };
        if tp.depend().iter().any(|&d| named(d)) {
            return false;
        }
        let mut tail = val.unspan();
        while let Value::Block(bl) = tail {
            let Some(last) = bl.operators.last() else {
                return false;
            };
            tail = last.unspan();
        }
        match tail {
            Value::Var(v) => !named(*v),
            // `peek(c)` shows an item the cursor keeps (`@FR-I-Peek`).
            Value::Call(d, _) => {
                !crate::use_analysis::is_projection_op(&self.data, *d)
                    && *d != self.data.def_nr("OpCursorPeek")
            }
            _ => false,
        }
    }

    /// The heap local a [`Self::tuple_member_owned_copy`] block was built from — `None` for
    /// any other value.
    ///
    /// That copy exists so a tuple ELEMENT does not become a second name for the member's
    /// store.  A tuple written as a function's RETURN tail is rewritten to a synthetic
    /// `__tuple<…>` record whose vector field is filled by `set_field_no_check`, and THAT
    /// copies into the record's own storage — so on the return path the member is copied into
    /// a frame-local backing and then copied again out of it.  The rewrite unwraps back to
    /// this source and lets the record's copy be the only one (loft#1109); the element is
    /// still copied, so `@FR-T-Cons` holds and the local cannot alias the tuple.
    ///
    /// Only the RETURN path may unwrap.  A tuple literal bound to a LOCAL has no second copy
    /// to fall back on, and dropping the backing there is exactly the aliasing `@FR-T-Cons`
    /// forbids.
    ///
    /// One home, two readers, kept adjacent on purpose: the block is BUILT directly above and
    /// MATCHED here, so its shape and the matcher cannot drift into different files.
    pub(crate) fn tuple_member_copy_source(&self, val: &Value) -> Option<Value> {
        let Value::Block(b) = val.unspan() else {
            return None;
        };
        if !matches!(
            b.name,
            "tuple_member_copy" | "tuple_member_move" | "yield_copy"
        ) {
            return None;
        }
        // A `yield` copy ([`Self::yield_owned_value`]) has the same shape under its own name.
        // The block ends `OpAppendVector(backing, source, elem_tp); backing` for a VECTOR
        // member, `OpReplaceKeyed(source, backing, tp); backing` for a KEYED one and
        // `OpCopyRecord(source, backing, tp)` (inside the fill block) for a STRUCT one, and the
        // SOURCE is the only part of any of them that the record's own copy still needs.  The
        // source sits at a DIFFERENT argument position, which is why this cannot be a
        // name-agnostic `args.get(1)`.
        // The STRUCT branch nests its `OpCopyRecord` one block down (the fill, guarded by a
        // null test when the source is nullable); its source is the first argument too.
        fn source_in(data: &crate::data::Data, ops: &[Value]) -> Option<Value> {
            ops.iter().rev().find_map(|op| match op.unspan() {
                Value::Call(d, args) => match data.def(*d).name() {
                    "OpAppendVector" | "OpReplaceVector" => args.get(1).cloned(),
                    "OpReplaceKeyed" | "OpCopyRecord" => args.first().cloned(),
                    _ => None,
                },
                Value::Block(inner)
                    if matches!(inner.name, "tuple_member_copy_fill" | "yield_copy_fill") =>
                {
                    source_in(data, &inner.operators)
                }
                Value::If(_, t, f) => source_in(data, std::slice::from_ref(t.as_ref()))
                    .or_else(|| source_in(data, std::slice::from_ref(f.as_ref()))),
                _ => None,
            })
        }
        let source = source_in(&self.data, &b.operators)?;
        // A source bound in the block itself (`{ k = if c { f(x) } else { x }; … }`) is what it
        // was bound to: the block goes, and the bind with it.
        match (source.unspan(), b.operators.first().map(Value::unspan)) {
            (Value::Var(k), Some(Value::Set(bound, made))) if k == bound => Some((**made).clone()),
            _ => Some(source),
        }
    }

    ///
    /// `assign_tp` is the ELEMENT type: the backing is `main_vector<assign_tp>` (`@FR-H-ClearRelease`
    /// reads the element type off it), so a caller holding the vector's whole type passes its
    /// content.
    pub(crate) fn vector_db(&mut self, assign_tp: &Type, vec: u16) -> Vec<Value> {
        self.vector_db_init(assign_tp, vec, 0, false)
    }

    /// [`Self::vector_db`] with the collection slot's initial value spelled out.
    ///
    /// `0` is the EMPTY collection and is what a backing minted for a write wants.
    /// `DbRef::ABSENT_REC` is the reserved id that means ABSENT (loft#917), and it is what a
    /// backing minted to give a NULL local something shareable wants: the local gains its
    /// slot without gaining a collection, so `v == null` still answers true —
    /// `vector::is_absent_collection` reads the slot, not the handle.
    ///
    /// `guarded` mints only into a local whose HANDLE is still null, and is for a site that
    /// can run more than once — a closure built inside a loop mints at every pass, and an
    /// unguarded mint then re-points the local at a fresh store and orphans what the previous
    /// pass put in it (the shape loft#1219 measured at the append site).  The test is
    /// `OpRefIsNull` and not `OpVectorIsNull`: the slot this writes says ABSENT, so the
    /// collection test answers true afterwards as well and would re-mint every time.  The
    /// backing is `mark_inline_ref` for the same reason the rebind branch above is — a
    /// CONDITIONAL `OpDatabase` leaves the untaken path holding an eagerly allocated store.
    pub(crate) fn vector_db_init(
        &mut self,
        assign_tp: &Type,
        vec: u16,
        slot_init: i32,
        guarded: bool,
    ) -> Vec<Value> {
        // @PLN87 P2.4 — a REBIND vector param (`v = [..]` whole-binding replace on
        // a visible vector param, marked via `ensure_rebind_witness`) DOES get a
        // fresh backing: it rebinds locally rather than appending to the caller's
        // store.  Every other argument keeps the caller-provided backing (no
        // local `__vdb` that would be freed before the return).
        let rebind = self.vars.rebind_orig(vec).is_some();
        // loft#703 — a keyed local already owns a keyed store; wrapping it in a
        // `vector<T>` backing repointed `h` at `OpGetField(__vdb, …)`, so the elements
        // went in through the keyed container and came back out through the vector one.
        if self.first_pass
            || vec == u16::MAX
            || (self.vars.is_argument(vec) && !rebind)
            || self.keyed_local(vec)
            || self.is_amp_vector_local(vec)
        {
            Vec::new()
        } else {
            let mut ls = Vec::new();
            let vec_def = self.data.vector_def(&mut self.lexer, assign_tp);
            let db = self
                .vars
                .work_vec_db(&Type::Reference(vec_def, Deps::none()), &mut self.lexer);
            // The rebind param's fresh backing is freed at function exit by the
            // param's own `OpFreeRefIfDistinct(v, witness)` (it frees v's store);
            // skip_free keeps scopes from ALSO freeing the `__vdb` (a double-free).
            if rebind {
                self.vars.set_skip_free(db);
                // inline_ref makes the `__vdb`'s ENTRY null-init a non-allocating
                // sentinel rather than `OpInitRef` (which eagerly allocates a store).
                // The null-init is hoisted to function scope, but the `OpDatabase`
                // that fills it sits at the rebind site — which may be CONDITIONAL
                // (`if c { v = [..] }`).  Without the sentinel, the untaken path
                // leaks the eagerly-allocated backing.  `OpDatabase` allocates fresh
                // from the sentinel when the rebind does run.
                self.vars.mark_inline_ref(db);
                // Pre-free a PRIOR rebind backing before repointing `vec` at this
                // fresh one: on the FIRST rebind `vec == witness` (the caller's
                // store) so it no-ops; on a REPEAT (`v = [..]; v = [..]`) `vec` is
                // the previous fresh `__vdb`, now orphaned, so it is freed — without
                // this, every repeat rebind leaks the prior backing.  Emitted INSIDE
                // vector_db's op list (not as an outer `Insert` wrap, which would
                // make `create_vector` re-fire and re-allocate), and BEFORE the
                // `OpDatabase` below that repoints `vec`.
                if let Some(orig) = self.vars.rebind_orig(vec) {
                    ls.push(self.cl("OpFreeRefIfDistinct", &[Value::Var(vec), Value::Var(orig)]));
                }
            }
            // A GUARDED backing the local is leaving goes back to owning its store.  It was
            // `skip_free`'d because the local releases what it names (loft#1486), and from here
            // the local names this new backing: left marked, nobody released the old store —
            // `e: vector<T>? = null; e += [x]; e = [y]` leaked one store per function (`r = null`
            // takes this route too, @C118).  A backing minted unconditionally already owns its
            // store and is freed at scope exit, so a view of the old contents stays valid.
            if !rebind {
                let guarded = |vars: &crate::variables::Function, d: u16| {
                    vars.is_skip_free(d)
                        && vars.is_inline_ref(d)
                        && vars.label(d).starts_with("__vdb")
                };
                // Borrowed first: `vector_db_init` runs at every vector write.
                let any = self
                    .vars
                    .tp(vec)
                    .base()
                    .deps_ref()
                    .is_some_and(|ds| ds.iter().any(|&d| guarded(&self.vars, d)));
                if any {
                    for d in self.vars.tp(vec).depend() {
                        if guarded(&self.vars, d) {
                            self.vars.clear_skip_free(d);
                        }
                    }
                }
            }
            self.vars.depend(vec, db);
            let tp = self.vector_wrapper_known_type(vec_def);
            debug_assert_ne!(
                tp,
                u16::MAX,
                "Undefined type {} at {}",
                self.data.def(vec_def).name(),
                self.lexer.pos()
            );
            ls.push(self.cl("OpDatabase", &[Value::Var(db), Value::Int(i32::from(tp))]));
            // Reference to the vector field.
            ls.push(v_set(vec, self.get_field(vec_def, 0, Value::Var(db))));
            // Write the initial slot value into this reference.
            ls.push(self.set_field(vec_def, 0, 0, Value::Var(db), Value::Int(slot_init)));
            if guarded {
                self.vars.mark_inline_ref(db);
                let test = self.cl("OpRefIsNull", &[Value::Var(vec)]);
                return vec![crate::data::v_if(test, Value::Insert(ls), Value::Null)];
            }
            ls
        }
    }

    /// `@FR-Col-Insert-Absent` for a nullable vector LOCAL that already has a backing: an
    /// append onto it while it holds null builds the empty vector first, at runtime.
    ///
    /// The mint above covers only the local with NO dependency yet — the parse-time stand-in
    /// for "does it hold a store?".  A `vector<τ>?` that got its dependency from an earlier
    /// value (`c = f()`, `c = [1]; c = null`, `c = if … { null } else { … }`) answers "yes"
    /// to that stand-in while holding null, and the append wrote through the null handle —
    /// a no-op — so `c += [7]` left `c` null, silently, on both backends.  A struct field
    /// was always right: the runtime materialises it in place (`collection_rec`).
    ///
    /// The store goes into a FRESH backing that the scope pass frees like any other `__vdb`
    /// (the local's own free is its backings', never the local's), whose entry null-init is
    /// the non-allocating sentinel because the mint is conditional.  `None` for every other
    /// append: a replace (`v = [..]` rebuilds, and a guard would turn it into an append), an
    /// argument (the caller's store), a keyed local (its own `keyed_local_materialise`), or a
    /// non-nullable local.
    fn absent_append_mint(&mut self, in_t: &Type, vec: u16, substituted: bool) -> Option<Value> {
        if self.first_pass
            || substituted
            || vec == u16::MAX
            || self.assign_replaces
            || self.assign_target != vec
            || self.vars.is_argument(vec)
            || self.keyed_local(vec)
            || self.is_amp_vector_local(vec)
            || !matches!(self.vars.tp(vec), Type::Optional(_))
        {
            return None;
        }
        let db_ops = self.vector_db(in_t, vec);
        let &db = self.vars.tp(vec).depend().last()?;
        self.vars.mark_inline_ref(db);
        // `OpRefIsNull`, not `OpVectorIsNull`: the question is whether the local has a STORE.
        // A local shared with a closure holds a store whose slot says ABSENT (loft#1218), and
        // the ordinary append builds the collection in that slot, in place; minting a fresh
        // backing there split the local off the closure's store and lost its elements.
        let absent = self.cl("OpRefIsNull", &[Value::Var(vec)]);
        Some(v_if(absent, Value::Insert(db_ops), Value::Null))
    }

    pub(crate) fn insert_new(
        &mut self,
        vec: u16,
        elm: u16,
        in_t: &Type,
        ls: &mut Vec<Value>,
    ) -> u16 {
        // determine the element size by the resulting type
        let vec_def = self.data.vector_def(&mut self.lexer, in_t);
        // Use work_vec_db (separate __vdb_N counter) so that these calls do NOT
        // consume __ref_N counter slots.  Both vector_db and insert_new contribute
        // to the __vdb_N namespace; at any given vector site exactly one of them
        // runs per pass (vector_db is guarded by !first_pass; insert_new is called
        // on first pass when vector_db has not yet created a dep, but on second pass
        // vector_needs_db returns false after vector_db ran, so insert_new is
        // skipped).  The __ref_N counter is reserved exclusively for add_defaults
        // and other return-value work-refs, ensuring ref_return can match the same
        // name across both passes.
        let db = self
            .vars
            .work_vec_db(&Type::Reference(vec_def, Deps::none()), &mut self.lexer);
        self.vars.depend(elm, db);
        self.vars.depend(vec, db);
        let known = Value::Int(i32::from(self.vector_wrapper_known_type(vec_def)));
        ls.insert(0, self.cl("OpDatabase", &[Value::Var(db), known]));
        // Reference to the vector field.
        ls.insert(1, v_set(vec, self.get_field(vec_def, 0, Value::Var(db))));
        // Write 0 into this reference.
        ls.insert(
            2,
            self.set_field(vec_def, 0, 0, Value::Var(db), Value::Int(0)),
        );
        db
    }

    pub(crate) fn type_info(&mut self, in_t: &Type) -> Value {
        Value::Int(i32::from(self.get_type(in_t)))
    }

    pub(crate) fn get_type(&mut self, in_t: &Type) -> u16 {
        if self.first_pass {
            return u16::MAX;
        }
        match in_t {
            Type::Integer(spec) => {
                // honour `forced_size` via
                // `vector_narrow_width`.  Gate covers 1/2/4 bytes.
                // 2-byte uses `Parts::ShortRaw` (direct encoding) —
                // parallel to `Parts::Byte` / `Parts::Int` so that
                // source literal vectors and destination fields share
                // encoding and `vector_add`'s raw-byte copy stays
                // valid.  Narrow path registers on demand so locals /
                // params / returns don't depend on a struct field
                // having registered the name first.
                // One derivation, and it REGISTERS.  The width now comes
                // from `byte_width` (`forced_size` first, then the range), so the
                // `limit(lo, hi)` spelling lands in this arm too.  It used to fall to
                // a bounds-heuristic branch that only LOOKED UP a name — and looked up
                // `short<min,false>` (the `+1` sentinel encoding) where this arm
                // registers `short_raw` (direct), so the two spellings of one range
                // could not agree on a Part even when both found one.
                // The width→Part decision has ONE home, shared with the struct-field and
                // element mints and keyed on the same `NarrowIntKind` the ops come from
                // (`NarrowIntKind::part`).  A width with no narrow Part keeps the wide
                // 8-byte `integer`.
                match spec.vector_narrow_width(false) {
                    Some(n) => crate::data::NarrowIntKind::of(n, false, true, spec.unsigned_wide())
                        .part(&mut self.database, spec.min, false)
                        .unwrap_or_else(|| self.database.name("integer")),
                    None => self.database.name("integer"),
                }
            }
            Type::Character => self.database.name("integer"),
            Type::Float => self.database.name("float"),
            Type::Single => self.database.name("single"),
            Type::Text(_) => self.database.name("text"),
            // Plan-06 phase 4d.A.2 — fn-ref in a vector stores as
            // 4-byte i32 d_nr.  Use the same DB type as `i32`
            // (signed 32-bit, registered via `database.int(0, false)`)
            // so vector storage uses the flat narrow-int path.  The
            // semantic difference (d_nr vs. integer) is recovered at
            // read-back time via fn-ref unbox.
            Type::Function(..) => self.database.function(&self.data.function_slot_name(in_t)),
            Type::Reference(r, _) | Type::Enum(r, _, _) => self.data.def(*r).known_type(),
            Type::Hash(tp, key, _) => {
                let r = self.database.keyed_type(&self.data, in_t);
                if r != u16::MAX {
                    return r;
                }
                // P190 — local-var hash iteration: register on demand.
                let c_tp = self.data.def(*tp).known_type();
                if c_tp == u16::MAX {
                    return u16::MAX;
                }
                self.database.hash(c_tp, key)
            }
            Type::Radix(tp, key, _) => {
                // @PLN48 — mirror Hash: resolve the spatial<T[…]> db type id, and
                // register it on demand for a local-only var (whose type would else
                // be absent from the schema, so iteration/`get_type` sees u16::MAX).
                let r = self.database.keyed_type(&self.data, in_t);
                if r != u16::MAX {
                    return r;
                }
                let c_tp = self.data.def(*tp).known_type();
                if c_tp == u16::MAX {
                    return u16::MAX;
                }
                self.database.spatial(c_tp, key)
            }
            Type::Trie(tp, key, _) => {
                // The Radix shape, for a trie: resolve the registered id, and register
                // on demand for a local-only var whose type is otherwise absent from
                // the schema.  Same spelling `Stores::trie` uses.
                let r = self.database.keyed_type(&self.data, in_t);
                if r != u16::MAX {
                    return r;
                }
                let c_tp = self.data.def(*tp).known_type();
                if c_tp == u16::MAX {
                    return u16::MAX;
                }
                self.database.trie(c_tp, key)
            }
            Type::Sorted(tp, key, _) => {
                let r = self.database.keyed_type(&self.data, in_t);
                if r != u16::MAX {
                    return r;
                }
                // P190 — local-var keyed collection iteration: the
                // sorted/ordered type wasn't pre-registered by
                // fill_database (which only runs on struct fields).
                // Register on demand here so OpIterate gets the right
                // db type id and `fill_iter` produces all 6 args.
                let c_tp = self.data.def(*tp).known_type();
                if c_tp == u16::MAX {
                    return u16::MAX;
                }
                self.database.sorted(c_tp, key)
            }
            Type::Index(tp, key, _) => {
                let r = self.database.keyed_type(&self.data, in_t);
                if r != u16::MAX {
                    return r;
                }
                // P190 — same on-demand registration for local-var index.
                let c_tp = self.data.def(*tp).known_type();
                if c_tp == u16::MAX {
                    return u16::MAX;
                }
                self.database.index(c_tp, key)
            }
            Type::Vector(tp, _) => {
                // route through `vector_of` so narrow-alias
                // content (vector<i32>, vector<u8>) registers the same
                // narrow vector db_tp that `fill_database` registers for
                // struct fields.  Without this, locals / returns / file
                // writes fall back to `database.name(...)` which only
                // succeeds for pre-registered type names and returns
                // `u16::MAX` otherwise — triggering an index-out-of-bounds
                // in `assemble_write_data` when the resulting db_tp is
                // passed to the write path.
                self.vector_of(tp)
            }
            // @PLN25 — `Optional(τ)` is a compile-time nullability marker over τ's own
            // storage, so it names the SAME db type.  Its sibling resolvers
            // (`type_def_nr`, `type_elm`, `rust_type`, `element_stack_size`) all peel;
            // this one did not, so an `Optional`-typed collection answered `u16::MAX` —
            // the "no such type" sentinel — which callers read as "not a collection".
            Type::Optional(inner) => self.get_type(inner),
            _ => u16::MAX,
        }
    }

    /// Classify a `c += e` source against the collection `dest` it is appended to — the one
    /// home for [`AppendSource`], so the routes below cannot disagree about which of them
    /// owns a statement, and a source none of them owns is NAMED rather than guessed at.
    ///
    /// The element test is asked of [`Parser::can_convert`], the predicate that already
    /// answers *"may this value satisfy that slot"* for arguments, returns and struct
    /// literals.  It has to be that one, because "the element type" has more than one
    /// spelling and a fresh `is_equal` knows only the first: a nullable record is
    /// `Reference(d)` where `content()` reads it off a keyed kind and `Enum(d, true, …)`
    /// where a vector carries it (@FR-L-Null), and `(C-Var)` makes a VARIANT satisfy its
    /// enum, so `vector<Tagged>` holds a `Named`.  Both spellings are live in the corpus.
    ///
    /// `Unknown` on either side answers [`AppendSource::Whole`] — a generic body carries
    /// placeholder types until monomorphisation, and refusing there would refuse the
    /// template rather than any of its instances.
    /// Does this source VALUE name a collection that ALREADY EXISTS — a binding, a field, a
    /// capture, a tuple member — rather than one constructed on the spot?
    ///
    /// [`Self::append_source`] answers with TYPES, and a keyed literal is built THROUGH its
    /// destination (loft#703), so `t.0 += [E { … }]` reports the destination's own
    /// `hash<E[k]>` and reads as `Whole`.  The refusal that fires on `Whole` is about MERGING
    /// two collections, which is a thing only a source that names one can be: three place
    /// kinds never reach it because they parse the literal per element first, and the fourth —
    /// a TUPLE ELEMENT, which builds the append through a `__kvb_N` accumulator — does, so a
    /// bracketed one-element append there was refused as a merge.
    pub(crate) fn source_names_a_collection(&self, val: &Value) -> bool {
        match val.unspan() {
            Value::Var(v) => *v != u16::MAX,
            Value::TupleGet(_, _) => true,
            // A function's result is a collection that exists too (loft#2563): `d.h += mk()`
            // slipped past as "constructed on the spot" and emitted no write at all.
            Value::Call(d, _) => {
                let name = self.data.def(*d).name();
                name.starts_with("OpGet") || !name.starts_with("Op")
            }
            // A value block answers its tail and a branch one of its arms, so `h += mk()!`,
            // `h += mk() ?? return` and `h += if c { a } else { b }` name what those do.  The
            // block a literal builds in (`Vector`) is the one constructed on the spot.
            Value::Block(bl) => {
                bl.name != "Vector"
                    && bl
                        .operators
                        .last()
                        .is_some_and(|tail| self.source_names_a_collection(tail))
            }
            Value::If(_, a, b) => {
                self.source_names_a_collection(a) || self.source_names_a_collection(b)
            }
            _ => false,
        }
    }

    pub(crate) fn append_source(&mut self, dest: &Type, s_type: &Type) -> AppendSource {
        let dest = dest.base();
        let content = dest.content();
        if s_type.is_unknown() || content.is_unknown() {
            return AppendSource::Whole;
        }
        // A `&` link to a collection is a source of the collection it names (`v += walls` with
        // `walls: &vector<T>`, `@FR-B-Ref-Read`): the append reads through the link.
        let s_type = match s_type.base() {
            Type::RefVar(_) if is_collection(s_type.peel_link()) => s_type.peel_link(),
            _ => s_type,
        };
        if s_type.is_equal(dest) {
            return AppendSource::Whole;
        }
        if self.holds_element(&content, s_type) {
            return AppendSource::Element;
        }
        if is_keyed(dest)
            && let Type::Vector(elm, _) = s_type.base()
            && self.holds_element(&content, elm)
        {
            return AppendSource::ElementVector;
        }
        AppendSource::Unrelated
    }

    /// May a value of type `src` be ONE element of a collection whose element type is
    /// `content`?  Delegates to [`Parser::can_convert`] in both directions, because the two
    /// spellings of a record element are not ordered: a keyed kind reads its element off
    /// `content()` as `Reference(d)` while a vector carries the synthetic `Enum(d, true, …)`,
    /// and which side holds which depends on the destination's kind rather than on the value.
    pub(crate) fn holds_element(&mut self, content: &Type, src: &Type) -> bool {
        // `Unknown` is not a match, and saying so here is what keeps the predicate usable by a
        // REFUSAL.  [`Parser::can_convert`] answers TRUE for an unknown `test_type` — the right
        // answer for a validator, which must not report a generic body's placeholder as a
        // mismatch — but read as "this IS an element" it turns every unresolved element type
        // into a hit: a struct-enum's collection field resolves lazily, so `j.xs += [Item { … }]`
        // asked while `xs` was still `Unknown` looked like a bare element append and earned
        // the bracket-ambiguity refusal with the brackets already written.
        if content.is_unknown() || src.is_unknown() {
            return false;
        }
        content.is_equal(src) || self.can_convert(src, content) || self.can_convert(content, src)
    }

    // <children> ::=
}

/// Does this type name a KEYED collection — one whose elements are reached by key
/// rather than by position (`hash` / `sorted` / `index` / `spatial`)?
///
/// loft#703: a `[…]` literal infers `vector<T>`, and a keyed type is not a wider or
/// narrower version of that but a DIFFERENT container, so the two are never
/// interchangeable and every site that builds a literal has to ask which it is.
///
/// **The one home for this question.**  It is the union of the five kind rules, and all five
/// are cited on purpose: a sixth keyed kind must update exactly this function, so
/// `idx tag:@FR-Col-Spatial` has to return it.  Spelled inline at a call site instead, the
/// list drifts — there is nothing to keep the copies in step.
///
/// Enforces @FR-Col-Hash · @FR-Col-Sorted · @FR-Col-Index · @FR-Col-Spatial · @FR-Col-Trie.
///
/// ⚠ No rule names the KEYED FAMILY as a category, though that is the question 16 sites
/// actually ask — see doc/claude/formal/IMPLEMENTATIONS.md.
///
/// Nullability-agnostic: the operand is read through `.base()`.  A `hash<S[k]>?` is a keyed
/// collection that may be absent, and `Optional(τ)` occupies τ's storage exactly
/// (@FR-L-Null), so which keyed kind a type names does not depend on the wrapper.  Asking
/// bare instead answers "not keyed" for every `τ?`, and the call sites that gate a WRITE on
/// it then emit no write at all.
///
/// [`is_collection`] must peel on BOTH of its arms for the same reason.  The two differ by
/// the `Vector` variant and by nothing else — a difference on the nullability axis makes a
/// `vector<τ>?` the one collection `is_collection` denies.
impl Parser {
    /// Refuse a KEYED collection in a vector ELEMENT position, and say so once.
    ///
    /// `true` when it fired, so the caller can abandon the construction.
    ///
    /// One home for a refusal two sites have to make: the DECLARED spelling
    /// (`vector<hash<E[k]>>`, caught while the type is parsed) and the INFERRED one
    /// (`hs = [mk(1), mk(2)]`, which writes no type and so passed the first site by).  A
    /// keyed collection has no element form anything can write — measured: giving the
    /// element the collection's own registered row gets past the type table and then
    /// corrupts the block chain, so the storage has no room for one either.
    ///
    /// Named by its KIND, not by `Type::name`: a keyed type's registered name carries its
    /// key list in the schema's own spelling (`sorted<E,[("k", true)]>`), which is not what
    /// the author wrote and not something to hand back to them.
    ///
    /// @C114 — a keyed collection is refused as a vector element.
    pub(crate) fn refuse_keyed_vector_element(&mut self, tp: &Type) -> bool {
        let kind = match tp.base() {
            Type::Hash(_, _, _) => "hash",
            Type::Sorted(_, _, _) => "sorted",
            Type::Index(_, _, _) => "index",
            Type::Radix(_, _, _) => "spatial",
            Type::Trie(_, _, _) => "trie",
            _ => return false,
        };
        diagnostic!(
            self.lexer,
            Level::Error,
            "a `{kind}` cannot be a vector ELEMENT — a keyed collection has no element \
             form anything can write, so `vector<{kind}<…>>` could only ever be declared \
             and stay empty. Hold it in a struct and make a vector of THAT: the extra \
             record is what the element would have been anyway."
        );
        true
    }
}

/// Is a collection literal's element type DECLARED — the destination's own (`v: vector<τ>`, a
/// field, a parameter, a return), which the elements convert into — or still to be inferred
/// from the elements themselves?  `Unknown` says the latter; so does a type carrying an
/// unresolved member (loft#944), which is the parser's placeholder for a name declared below
/// and not a commitment the author wrote.
pub(crate) fn declared_element(tp: &Type) -> bool {
    !tp.is_unknown() && !crate::data::Data::type_has_unresolved(tp)
}

/// Is this a keyed collection, however it is REACHED — the SHAPE question, `&` link peeled.
///
/// Reach for this wherever the answer decides what the collection IS: which kind's insert to
/// emit, which type id `OpNewRecord` is given, whether a `[…]` source is a bulk fill.
/// `(B-Ref-Uniform)` says a `&τ` variable is used exactly like a `τ` variable, so every one of
/// those has to answer the same for `&hash<E[k]>` as for `hash<E[k]>`.
///
/// The counterpart is [`owns_keyed_store`], and the two exist as NAMES rather than as a
/// documented choice between `base()` and `peel_link()` at each site.  `is_keyed` was asked
/// both questions across 76 call sites; widening it for the shape silently changed every
/// ownership answer with it, and the cost was an ICE at one site and a silent wrong answer in
/// a caller two frames down at another.  A new site now picks a name that says
/// which question it is asking.
pub(crate) fn keyed_kind(tp: &Type) -> bool {
    is_keyed(tp.peel_link())
}

/// Is this a keyed collection whose store this VARIABLE ITSELF owns — the OWNERSHIP question.
///
/// Reach for this wherever the answer decides what may be ALLOCATED, MINTED or REPLACED in
/// place.  `(B-Ref-Alias)` makes a `&hash<E[k]>` a live link to a collection the caller owns,
/// so none of those are this frame's to do: `gen_keyed_null` would allocate a store the
/// variable has no room for, and the `op == "="` keyed replace would write this frame's
/// records into a collection two frames down.
pub(crate) fn owns_keyed_store(tp: &Type) -> bool {
    is_keyed(tp) && !matches!(tp.base(), Type::RefVar(_))
}

/// What a `c += e` source IS, relative to the collection it is being appended to.
///
/// @FR-Col-Insert is stated over `c += [ rec, … ]` — a record joins the collection — and the
/// routes that implement it each serve ONE spelling of that source: the whole collection
/// (concatenation), a single element, or a vector of elements aimed at a keyed kind.  Naming
/// the three in one place is what makes the FOURTH answer expressible: a source the
/// destination cannot hold at all.
///
/// Without that answer the routes are a partial list with no `else`, and each of the two
/// failure directions has shipped.  A source matching no route reached whichever route tests
/// LEAST — the vector single-element push, which compares nothing — and was written raw into
/// an element slot: a `float` read back as its IEEE-754 bits, a `text` panicking the
/// allocator, `--native` refusing to compile the Rust it emitted.  A keyed
/// destination has no such catch-all, so the same source fell past every route to a statement
/// that emitted no write, and the append vanished with `len` reading 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppendSource {
    /// The source IS the collection — `v += other_v`, concatenation.
    Whole,
    /// The source is ONE element.  A keyed kind places it by key; a vector requires the
    /// `+= [elem]` brackets, so for a vector this is a diagnosis, not a route.
    Element,
    /// A vector OF elements aimed at a KEYED destination — loft#1159's bulk fill.
    ElementVector,
    /// Nothing the destination can hold.
    Unrelated,
}

/// P216: walk a captured variable's `Type` and call `tuple_def` for
/// every `Type::Tuple` (including nested) so the synthetic
/// `__tuple<…>` struct exists by the time `fill_database` walks the
/// closure record's attributes.  Without this, a tuple-typed capture
/// surfaces `u32::MAX` from `type_elm` and the attribute is silently
/// skipped — closure record allocates with size 0 → `OpDatabase`
/// panics "Incomplete record" / native dispatches with field offsets
/// at `u16::MAX` → silent corruption.
fn ensure_tuple_defs_for_capture(
    data: &mut crate::data::Data,
    lexer: &mut crate::lexer::Lexer,
    tp: &Type,
) {
    data.ensure_tuple_defs(lexer, tp);
}

/// Plan-22 phase 02d-ii — canonical cell-struct name for a scalar
/// type.
///
/// Returns the conventional name `__cell_<T>` used to box a scalar
/// capture into a 1-field record so closure mutations propagate
/// back through the auto-Reference path (phase 02b/02c encoding).
///
/// Returns `None` for a type that takes no cell at all — a reference, a collection, a
/// function.  Every SCALAR gets one, at every integer width: `@FR-L-CapWrite` shares a
/// captured scalar in the write direction whatever its type, so a scalar the namer
/// declined would keep an un-boxed stack slot and lose the closure's write on any call
/// that is not direct.
///
/// Naming table (one cell per storage identity, deduped across all
/// captures):
///
/// | Loft type | Cell name |
/// |---|---|
/// | `integer` (canonical 8-byte) | `__cell_integer` |
/// | `long` / wide integer (8-byte) | `__cell_long` |
/// | `float` | `__cell_float` |
/// | `single` | `__cell_single` |
/// | `boolean` | `__cell_boolean` |
/// | `character` | `__cell_character` |
/// | `text` | `__cell_text` |
/// | a narrow width (`u8`, `i16`, `integer limit(0, 100)`) | `__cell_int<width>_<min>_<max>` |
/// | plain enum `E` | `__cell_enum_<E>` |
///
/// A nullable capture takes `__cell_opt_<stem>` instead (see below).
pub(crate) fn cell_struct_name(tp: &Type, data: &crate::data::Data) -> Option<String> {
    // A NULLABLE capture takes a cell of its own.  `Optional(Ï)` shares `Ï`'s storage
    // in-band (@C90), so the cell reads and writes with the same ops — but the `value`
    // field has to DECLARE the nullability, because a `Ï` field may not hold the
    // sentinel (`@FR-N-Store`).  One field cannot be spelled both ways, so the answer is
    // a second cell rather than a widened one, and the dense path is left untouched.
    let (base, nullable) = tp.peel_optional();
    let stem = if nullable_record(tp, data) {
        format!("rec_{}", stem_of(data, base))
    } else {
        cell_stem(base, data)?
    };
    Some(if nullable {
        format!("__cell_opt_{stem}")
    } else {
        format!("__cell_{stem}")
    })
}

/// The canonical cell name for a NON-nullable scalar, without the `__cell_` prefix —
/// the naming table above, and the one place the boxable set is spelled.
///
/// `None` means "this type gets no cell": a reference, a collection, a function.  A
/// capture the namer declines keeps an un-boxed stack slot, which only carries a
/// closure's write on a DIRECT call — so declining a scalar breaks `@FR-L-CapWrite`.
fn cell_stem(tp: &Type, data: &crate::data::Data) -> Option<String> {
    // Name the STORAGE the cell takes, not the capture's spelling.  `cell_value_type`
    // is the one decision about what the `value` field holds, so deriving the name from
    // its answer keeps the two halves of a cell's identity — what it is called and what
    // it stores — from drifting apart.  They are required to agree: the name is what
    // dedupes cells, so two captures share storage exactly when they share a name.
    match cell_value_type(tp) {
        Type::Integer(spec) => Some(int_cell_stem(&spec)),
        Type::Float => Some("float".to_string()),
        Type::Single => Some("single".to_string()),
        Type::Boolean => Some("boolean".to_string()),
        Type::Character => Some("character".to_string()),
        Type::Text(_) => Some("text".to_string()),
        Type::Enum(d_nr, false, _) => {
            let enum_name = data.def(d_nr).name();
            Some(format!("enum_{enum_name}"))
        }
        // P17-R1 stage 1 — a stack value a closure writes is a cell as a scalar is; the cell's
        // `value` is read and written as an ordinary field.
        Type::Tuple(_) if stack_kind_cells() => Some(format!("tuple_{}", stem_of(data, tp))),
        // `@FR-N-Shape` — a nullable value type (`cell_value_type` keeps the wrapper) gets no
        // cell of its own: its stem would name the non-null cell's storage.
        Type::Optional(_) => None,
        _ => None,
    }
}

/// `@FR-L-CapWrite`, P17-R1 — is `tp` an `S?` or an `E?` over an enum with fields: a record
/// whose binding may hold none?  Written whole inside a closure it takes a cell, because the
/// write changes WHETHER there is a record, which a copy into the shared one cannot say.
/// `LOFT_NO_NULLABLE_RECORD_CELLS` restores that copy.
pub(crate) fn nullable_record(tp: &Type, data: &crate::data::Data) -> bool {
    let (base, true) = tp.peel_optional() else {
        return false;
    };
    let record = match base {
        Type::Enum(_, fields, _) => *fields,
        Type::Reference(d, _) => {
            // (A type variable has no layout a cell could hold: its instances are read again.)
            *d != u32::MAX
                && !data.is_type_var_placeholder(*d)
                && data.def(*d).def_type() == DefType::Struct
                && !data.def(*d).name().starts_with("__")
        }
        _ => false,
    };
    record && !crate::env_once!(std::env::var_os("LOFT_NO_NULLABLE_RECORD_CELLS").is_some())
}

/// Is `value`, the type of a cell's field, a record that may be absent — in the author's
/// spelling, or in the tagged one the field rewrite gives an `S?` slot (`__nullable<S>`)?
pub(crate) fn record_cell_value(value: &Type, data: &crate::data::Data) -> bool {
    nullable_record(value, data) || data.is_nullable_wrapper(value)
}

/// P17-R1 stage 1 — the stack kinds a closure writes take a cell.  `LOFT_NO_STACK_KIND_CELLS`
/// restores the closure's own copy.
pub(crate) fn stack_kind_cells() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_STACK_KIND_CELLS").is_some())
}

/// A cell name's stem for a value spelled by its type's name: every character a name may not
/// hold becomes `_`.
fn stem_of(data: &crate::data::Data, tp: &Type) -> String {
    data.type_name_str(&cell_value_type(tp))
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// The stem naming an integer cell, carrying the spec's whole storage identity.
///
/// Two captures may share one cell only when their `value` field stores AND decodes
/// identically, so the width, the bounds and the null-flag all reach the name.  Naming a
/// narrow capture after its alias instead would give `integer limit(0, 100) size(1)` and
/// `u8` a single cell, and the first one's declared range would silently widen to the
/// second's — `@FR-L-CapBox`: boxing moves where a captured scalar lives and changes
/// nothing its type promises.
///
/// The two canonical 8-byte templates keep the plain `integer` / `long` names every cell
/// has always carried; only a narrow width needs the encoded form.
fn int_cell_stem(spec: &crate::data::IntegerSpec) -> String {
    if spec.forced_size.is_none() && spec.byte_width(true) == 8 {
        return if spec.max == i64::from(u32::MAX) {
            "long"
        } else {
            "integer"
        }
        .to_string();
    }
    // `m` for a negative bound: the stem is a definition NAME, so it may not carry `-`.
    let lo = if spec.min < 0 {
        format!("m{}", spec.min.unsigned_abs())
    } else {
        spec.min.to_string()
    };
    let nn = if spec.not_null { "_nn" } else { "" };
    format!("int{}_{lo}_{}{nn}", spec.byte_width(true), spec.max)
}

/// The `__cell_<T>` definition a type points at, or `None` when the type is not a
/// boxed scalar — the inverse of [`cell_struct_name`], and the ONE home for the
/// question *"is this a boxed scalar?"*.
///
/// A capture a closure MUTATES is boxed: the local's type becomes
/// `Reference(__cell_<T>)`, every read of it is rewritten into `OpGet<T>(Var, 0)`
/// (`auto_deref_boxed_scalar`) and every write into the matching `OpSet<T>`.  A
/// site that must tell such a local from an ordinary one asks here, so the sites
/// cannot drift apart on what the box looks like.
pub(crate) fn boxed_cell_def(tp: &Type, data: &crate::data::Data) -> Option<u32> {
    let Type::Reference(d_nr, _) = tp else {
        return None;
    };
    if data.def(*d_nr).label().starts_with("__cell_") {
        Some(*d_nr)
    } else {
        None
    }
}

/// Plan-22 phase 02d-ii — canonical type for the cell's `value`
/// field.
///
/// Strips bound/dep details so multiple captures of "the same
/// underlying type" with slightly different annotations
/// (e.g. `text` with different lifetime deps, or
/// `integer not null` vs `integer`) share a single cell struct.
fn cell_value_type(tp: &Type) -> Type {
    // Through `Type::optional`, so the wrap stays idempotent (`@FR-N-Idem`, its one home).
    if let (inner, true) = tp.peel_optional() {
        return Type::optional(cell_value_type(inner));
    }
    match tp {
        Type::Integer(spec) => {
            // A canonical 8-byte template drops its bounds + null-flag, so `integer` and
            // `integer not null` share one cell.  A NARROW width keeps its spec whole:
            // the width, the bounds and the reserved null sentinel are what the declared
            // type promises, and a box that widened any of them would answer a value the
            // author's type excludes (`@FR-L-CapBox`).
            if spec.forced_size.is_none() && spec.byte_width(true) == 8 {
                if spec.max == i64::from(u32::MAX) {
                    crate::data::I64.clone()
                } else {
                    crate::data::I32.clone()
                }
            } else {
                tp.clone()
            }
        }
        Type::Text(_) => Type::Text(Deps::none()),
        Type::Enum(d_nr, fields, _) => Type::Enum(*d_nr, *fields, Deps::none()),
        Type::Reference(d_nr, _) => Type::Reference(*d_nr, Deps::none()),
        other => other.clone(),
    }
}

/// Plan-22 phase 02d-i — accumulate the names of scalar-typed
/// captures that this lambda mutates onto the PARENT function's
/// `scalars_to_box` field.
///
/// Per-call: one lambda's mutations contribute to the parent
/// function's union.  Names are deduped; types decide
/// scalar-vs-non-scalar.
///
/// "Scalar" set (per phase 02d design):
///   - `Type::Integer(_)`
///   - `Type::Float`
///   - `Type::Single`
///   - `Type::Boolean`
///   - `Type::Character`
///   - `Type::Text(_)`
///   - `Type::Enum(_, false, _)` (plain enum)
///
/// Reference / Function / Vector / Hash / Sorted / Index /
/// Radix / Tuple captures are NOT scalars — they're handled by
/// other paths (Reference: phase 02c; Function: phase 02c via
/// existing fn-ref machinery; Vector + keyed: rejected by P257).
///
/// `parent_d_nr` is the enclosing function's def_nr; if the
/// lambda is at top-level (no enclosing function — e.g. a lambda
/// in a struct field default value), `parent_d_nr == u32::MAX`
/// and the accumulator is a no-op (top-level binds aren't
/// mutated-captured by their own scope).
/// Replaces `captured_names` entries
/// for names in the parent function's `scalars_to_box` with
/// their boxed `Reference(__cell_<T>, [])` form.
///
/// Called from the lambda parsing site BETWEEN
/// `synthesize_cell_structs` (which needs the original scalar
/// type to compute the cell name) and `synthesize_closure_record`
/// (which uses `captured_names` types directly to set the
/// closure record's attribute types).  In pass 1, this is what
/// makes the closure record's attribute carry
/// `Reference(__cell_int, _)` from creation, so phase 02c's
/// auto-Reference encoding fires (12B share-by-DbRef storage)
/// and the closure body's reads/writes route through the
/// shared cell.
///
/// In pass 2, `captured_names` is typically empty (the lambda's
/// resolve_name takes the closure-redirect arm before the
/// capture arm fires), so this helper is a no-op there.
fn box_captured_names_for_outer_scalars(
    captured_names: &mut [(String, Type)],
    data: &crate::data::Data,
    outer_context: u32,
    owner: &std::collections::HashMap<String, u32>,
    own: &std::collections::HashMap<String, String>,
) {
    if outer_context == u32::MAX || (outer_context as usize) >= data.definitions.len() {
        return;
    }
    // Per NAME, because a lambda nested in a lambda captures from further out than its
    // enclosing scope: the cell is minted in the frame that HOLDS the variable, so that is
    // also the definition whose `scalars_to_box` answers for it (loft#1236).
    let scalars_of = |name: &str| -> Vec<String> {
        let d = owner.get(name).copied().unwrap_or(outer_context);
        if d == u32::MAX || (d as usize) >= data.definitions.len() {
            return Vec::new();
        }
        data.def(d).scalars_to_box().to_vec()
    };
    // #687 — this is PROVISIONAL.  Whether the binding really takes a cell depends on
    // whether it ends up with its own indirection (a hidden `&T` out-parameter), and at
    // the lambda's epilogue that is not settled yet: a text local the function RETURNS is
    // still a plain `Text` here and only becomes `RefVar(Text)` later in the body.  The
    // parent's pass-1 body end knows, and `Parser::finalize_capture_storage` corrects the
    // attribute there — still before `fill_all` lays the record out.  Boxing is the right
    // default because it is the common case, and because the attribute has to say
    // something now: pass 1 freezes the record's storage, so leaving the un-flipped
    // scalar here would lay the field out as 8B inline instead of a 12B shared DbRef.
    for (name, tp) in captured_names {
        let variable = own.get(name).unwrap_or(name);
        if !scalars_of(name).iter().any(|s| s == variable) {
            continue;
        }
        if let Some(cell_name) = cell_struct_name(tp, data) {
            let cell_d_nr = data.made_nr(&cell_name);
            if cell_d_nr != u32::MAX {
                *tp = Type::Reference(cell_d_nr, Deps::none());
            }
        }
    }
}

fn accumulate_scalars_to_box(
    data: &mut crate::data::Data,
    parent_d_nr: u32,
    lambda_d_nr: u32,
    captured_names: &[(String, Type)],
    owner: &std::collections::HashMap<String, u32>,
    own: &std::collections::HashMap<String, String>,
    rebound: &[String],
) {
    if parent_d_nr == u32::MAX || (parent_d_nr as usize) >= data.definitions.len() {
        return;
    }
    let mutated = data.def(lambda_d_nr).mutated_captures().to_vec();
    for name in &mutated {
        // The cell belongs to the frame that HOLDS the variable.  For a lambda nested in a
        // lambda that is further out than the enclosing scope, and boxing it in the enclosing
        // closure instead leaves the owner's local an unboxed scalar while every capture of it
        // is a cell handle — the two halves of one binding disagreeing (loft#1236).
        let parent_d_nr = owner.get(name).copied().unwrap_or(parent_d_nr);
        if parent_d_nr == u32::MAX || (parent_d_nr as usize) >= data.definitions.len() {
            continue;
        }
        let Some((_, tp)) = captured_names.iter().find(|(n, _)| n == name) else {
            continue;
        };
        // `@FR-L-CapWrite` — the set of captures whose write reaches the outer variable.
        // `.base()`, because nullability does not change whether a capture is a SCALAR one.
        // This list drives the three refusals that read `scalars_to_box` — shared between two
        // closures, written through a `const` parameter, written through a `&` one — so a
        // capture that falls out of it is not merely un-boxed, it is unguarded (loft#1408).
        let is_scalar = matches!(
            tp.base(),
            Type::Integer(_)
                | Type::Float
                | Type::Single
                | Type::Boolean
                | Type::Character
                | Type::Text(_)
                | Type::Enum(_, false, _)
        ) || (matches!(tp.base(), Type::Tuple(_)) && stack_kind_cells())
            // P17-R1 — a nullable record the closure replaces whole: neither a null nor a first
            // record can be copied into the shared one.  A write INTO it stays a share.
            || (nullable_record(tp, data) && rebound.iter().any(|n| n == name));
        if !is_scalar {
            continue;
        }
        let parent = &mut data.definitions[parent_d_nr as usize];
        // By the variable's own name: a spelling two variables share would box the first of them
        // (`@FR-B-Scope`, loft#3017).
        let variable = own.get(name).unwrap_or(name);
        if !parent.scalars_to_box.iter().any(|s| s == variable) {
            parent.scalars_to_box.push(variable.clone());
        }
    }
}

/// Plan-22 phase 01 — walk the lambda body's IR and identify
/// captured bindings whose value is mutated.
///
/// Detection rules:
///   - `Value::Set(slot, _)` where slot's variable name appears
///     in the closure record → whole-binding reassignment.
///   - `Value::Call(d, args)` where `d`'s op name is in the
///     mutating-op set (OpSet* / OpAppend* / OpClear* /
///     OpInsertVector / OpRemoveVector) AND `args[0]` is a
///     `Value::Var(slot)` whose name appears in the closure
///     record → field write through the captured value.
///
/// The closure record's attribute names are the canonical list
/// of captured bindings (populated by `synthesize_closure_record`
/// from `captured_names`).  A name in `mutated_captures` means
/// some write opcode targets that name's underlying slot.
///
/// Stores result on `data.def(lambda_d_nr).mutated_captures`.
/// Phases 02-05 consume this for case classification.
///
/// Detection-only: no IR rewrite, no codegen change, no behavior
/// difference between this commit and the prior state.  The
/// stored result is consulted by later phases.
/// `@FR-L-CapScalar` — does the lambda's body write its capture `name`: a field write, a
/// whole write, a hand-off to a `&` parameter, or a callee that writes the parameter it is
/// handed (`find_written_vars`, the parser's one write finder)?  Asked in pass 1, where the
/// body reads a capture through a placeholder local of the capture's name.
fn capture_written(data: &crate::data::Data, lambda_d_nr: u32, name: &str) -> bool {
    let def_body = data.body(lambda_d_nr);
    let vars = def_body.variables();
    let mut written = crate::fxhash::FxHashSet::default();
    let mut cache = crate::fxhash::FxHashMap::default();
    let body = through_the_links(def_body.code(), vars, data);
    crate::parser::find_written_vars(&body, data, vars, &mut written, &mut cache);
    written
        .iter()
        .any(|&v| v < vars.count() && vars.name(v) == name)
}

/// `@FR-B-Ref-Alias` — `body` with every link local (`l = &o`, `q = &o.p`) spelled as the place it
/// names, so a walk that asks what the body writes finds a write through a link as a write of
/// `o`.  A link bound more than once stands for each of its places in turn.
fn through_the_links(
    body: &Value,
    vars: &crate::variables::Function,
    data: &crate::data::Data,
) -> Value {
    // The place a bind of `l` links: `&x` of a variable is its slot (`OpCreateStack(x)`).
    let linked = |l: u16, value: &Value| -> Option<Value> {
        let slot = match value.unspan() {
            Value::Call(d, args) if data.def(*d).name() == "OpCreateStack" => args.first(),
            _ => None,
        };
        let place = slot.unwrap_or(value);
        ((slot.is_some() || vars.is_amp_link(l))
            && place.is_place_read(data)
            && !place.reads_var(l))
        .then(|| place.clone())
    };
    let mut places: std::collections::HashMap<u16, Vec<Value>> = std::collections::HashMap::new();
    body.walk(&mut |n| {
        if let Value::Set(l, value) = n
            && let Some(place) = linked(*l, value)
        {
            places.entry(*l).or_default().push(place);
        }
    });
    let turns = places.values().map(Vec::len).max().unwrap_or(0);
    if turns == 0 {
        return body.clone();
    }
    let mut out = Vec::new();
    for turn in 0..turns {
        let mut one = body.clone();
        one.map_nodes(&mut |n| {
            // The bind itself writes nothing; any other value is written through the link.
            let whole = match n {
                Value::Set(l, value) => Some((*l, (**value).clone())),
                Value::Call(d, args) if data.def(*d).name() == "OpCopyRecord" => {
                    match args.get(1).map(Value::unspan) {
                        Some(Value::Var(l)) => Some((*l, args[0].clone())),
                        _ => None,
                    }
                }
                _ => None,
            };
            if let Some((l, value)) = whole
                && let Some(p) = places.get(&l)
            {
                *n = match p[turn % p.len()].base_var() {
                    Some(root) if matches!(n, Value::Call(..)) || linked(l, &value).is_none() => {
                        Value::Set(root, Box::new(value))
                    }
                    _ => Value::Null,
                };
            }
            // A link of a link names what that one names: at most one step for each link.
            for _ in 0..places.len() {
                let Value::Var(l) = n else { break };
                let Some(p) = places.get(l) else { break };
                *n = p[turn % p.len()].clone();
            }
        });
        out.push(one);
    }
    Value::Insert(out)
}

fn collect_mutated_captures(
    data: &mut crate::data::Data,
    lambda_d_nr: u32,
    captures: &[(String, Type)],
    rebound: &[String],
) {
    // The candidates are the lambda's CAPTURES: the closure record's attributes once
    // `synthesize_closure_record` has built it, else the parser's capture list for this lambda
    // (`captured_names`), which is what that record is built from.  Never the lambda's whole
    // variable table: its own locals and temporaries (`i`, `_ncr_1`, `__ncc_1`, `_elm_1`) are
    // no captures, and listed as mutated they read as written to a caller matching names
    // (`lambda_mutated_captures`) and differ from the self-hosted front end (@PLN91 R2).
    let closure_d_nr = data.def(lambda_d_nr).closure_record();
    let variables = data.body(lambda_d_nr).variables().clone();
    let captured_names: Vec<String> = if closure_d_nr == u32::MAX {
        captures.iter().map(|(n, _)| n.clone()).collect()
    } else {
        data.def(closure_d_nr)
            .attributes
            .iter()
            .map(|a| a.name.clone())
            .collect()
    };
    if captured_names.is_empty() {
        return;
    }
    let body = through_the_links(data.body(lambda_d_nr).code(), &variables, data);
    // Resolve the closure-param's var slot — it's the `__closure`
    // argument added at lambda parse time (vectors.rs:417-421).
    // In the body's IR, captured-name reads are
    // `Call(OpGet*, [Var(closure_param), Int(fld_idx)])` and
    // writes are `Call(OpSet*, [Var(closure_param), Int(fld_idx),
    // value])`.  Field indices map to attribute positions in the
    // closure record (`captured_names[fld_idx]`).
    let mut closure_param: Option<u16> = None;
    for v in 0..variables.count() {
        if variables.label(v) == "__closure" {
            closure_param = Some(v);
            break;
        }
    }
    let mut mutated: Vec<String> = Vec::new();
    walk_for_mutations(
        &body,
        &captured_names,
        closure_param,
        &variables,
        data,
        &mut mutated,
    );
    // A link to a capture that may be null counts as a write of it, and the body holds none.
    for name in rebound {
        if captured_names.contains(name) && !mutated.contains(name) {
            mutated.push(name.clone());
        }
    }
    data.definitions[lambda_d_nr as usize].mutated_captures = mutated;
}

/// Mark the capture each `&` argument names: `params[i]` says argument `i` meets a `&`
/// parameter.  The argument names the capture as its placeholder variable on pass 1, as a read
/// of the closure record's slot on pass 2, or through `OpCreateStack` or an accessor chain over
/// either.  An argument rooted elsewhere names no capture, so it marks nothing.
fn mark_ref_arguments(
    args: &[Value],
    params: &[bool],
    captured_names: &[String],
    closure_param: Option<u16>,
    variables: &crate::variables::Function,
    data: &crate::data::Data,
    out: &mut Vec<String>,
) {
    for (arg, _) in args.iter().zip(params).filter(|(_, r)| **r) {
        let mut a = arg.unspan();
        while let Value::Call(c, inner) = a
            && (*c as usize) < data.definitions.len()
            && data.def(*c).name() == "OpCreateStack"
            && let Some(x) = inner.first()
        {
            a = x.unspan();
        }
        let name = if let Some(fld) = capture_field_of(a, closure_param, data) {
            captured_names.get(fld as usize).cloned()
        } else {
            accessor_root_var(a, data)
                .filter(|v| *v < variables.count())
                .map(|v| variables.name(v).to_string())
        };
        if let Some(name) = name
            && captured_names.contains(&name)
            && !out.contains(&name)
        {
            out.push(name);
        }
    }
}

/// The variable an accessor chain is ROOTED at — `v` for `Var(v)`, `GetVector(Var(v), i)`,
/// `GetField(GetVector(Var(v), i), f)` and so on; `None` when the chain does not bottom out
/// in a variable.
///
/// A write names its target through however many accessors the shape needs, and the DEPTH is
/// not part of the question *"which binding does this write reach?"*.  Asked one level down,
/// the walk saw `s.x = 7` on a captured struct and missed `p[0] = 42` on a captured
/// collection, whose target is `SetInt(GetVector(Var(p), i), …)` — so a `&` parameter written
/// only that way read as never modified (loft#1276).
fn accessor_root_var(v: &Value, data: &crate::data::Data) -> Option<u16> {
    match v.unspan() {
        Value::Var(var) => Some(*var),
        Value::Call(d, args)
            if (*d as usize) < data.definitions.len()
                && data.def(*d).original_name().starts_with("Get") =>
        {
            accessor_root_var(args.first()?, data)
        }
        _ => None,
    }
}

/// The closure-record attribute index an accessor chain reads, when the chain is rooted at
/// the CLOSURE PARAMETER — `None` for anything else.
///
/// This is the pass-2 spelling of a capture, and the recursion generalises a check that used
/// to look exactly one level down.  ⚠ Measured 2026-09-01: at the current call ordering
/// `collect_mutated_captures` always runs with `closure_param == None` (the pre-synthesize
/// path), so nothing in the shipped suite reaches this — it was already unreached in its
/// one-level form.  It is kept because the shape is real whenever the threading order puts a
/// closure parameter here, and losing it would silently drop mutation detection rather than
/// fail; [`accessor_root_var`] is the sibling that actually fires today.
fn capture_field_of(
    v: &Value,
    closure_param: Option<u16>,
    data: &crate::data::Data,
) -> Option<i32> {
    let Value::Call(d, args) = v.unspan() else {
        return None;
    };
    if (*d as usize) >= data.definitions.len() || !data.def(*d).original_name().starts_with("Get") {
        return None;
    }
    let first = args.first()?;
    if let Value::Var(var) = first.unspan()
        && Some(*var) == closure_param
        && let Some(Value::Int(fld)) = args.get(1).map(Value::unspan)
    {
        return Some(*fld);
    }
    capture_field_of(first, closure_param, data)
}

#[expect(
    clippy::too_many_lines,
    reason = "one match over the IR nodes a closure body can write a capture through"
)]
fn walk_for_mutations(
    code: &Value,
    captured_names: &[String],
    closure_param: Option<u16>,
    variables: &crate::variables::Function,
    data: &crate::data::Data,
    out: &mut Vec<String>,
) {
    let mark = |name: &str, out: &mut Vec<String>| {
        if captured_names.iter().any(|c| c == name) && !out.iter().any(|s| s == name) {
            out.push(name.to_string());
        }
    };
    match code {
        Value::Span(boxed) => walk_for_mutations(
            &boxed.1,
            captured_names,
            closure_param,
            variables,
            data,
            out,
        ),
        Value::Set(slot, expr) => {
            if *slot < variables.count() {
                mark(variables.name(*slot), out);
            }
            walk_for_mutations(expr, captured_names, closure_param, variables, data, out);
        }
        // A tuple member write, `x.0 = v`, is the tuple's other spelling of a write: a
        // `TuplePut` carrying the tuple's var number, no `OpSet*` call (P17-D1).
        Value::TuplePut(slot, _, expr) => {
            if *slot < variables.count() {
                mark(variables.name(*slot), out);
            }
            walk_for_mutations(expr, captured_names, closure_param, variables, data, out);
        }
        Value::Call(d, args) => {
            if (*d as usize) < data.definitions.len() {
                // One home with `find_written_vars` — see `op_writes_first_arg`.  Asked from
                // its own list, this walker did not know `OpNewRecord`, which is how a
                // captured collection's append lowers, so the append was not recorded as a
                // mutation of the capture (loft#1276).
                if crate::parser::op_writes_first_arg(data.def(*d).name())
                    && let Some(first) = args.first()
                {
                    // Three write shapes:
                    //   (a) `OpSet*(Var(captured_local), …)` — pass-1
                    //       form, before closure-param threading.
                    //       Direct local-slot write to the captured
                    //       binding's placeholder var.
                    //   (b) `OpSet*(Var(closure_param), Int(fld_idx),
                    //       …)` — pass-2 direct write to a captured
                    //       primitive's slot in the closure record.
                    //       Map fld_idx → captured_names[fld_idx].
                    //   (c) `OpSet*(Call(GetField, [Var(closure_param),
                    //       Int(fld_idx)]), …)` — pass-2 nested write
                    //       through a captured Reference's loaded
                    //       value.  E.g. `s.x = 7` for captured
                    //       struct `s`.  The mutation targets `s`
                    //       (via its content), so flag s as mutated.
                    match first.unspan() {
                        Value::Var(v) => {
                            if Some(*v) == closure_param
                                && let Some(Value::Int(fld)) = args.get(1).map(Value::unspan)
                                && (*fld as usize) < captured_names.len()
                            {
                                mark(&captured_names[*fld as usize].clone(), out);
                            } else if *v < variables.count() {
                                mark(variables.name(*v), out);
                            }
                        }
                        Value::Call(_, _) => {
                            // Pass-1 form: the chain is rooted at the captured binding's own
                            // placeholder VAR rather than at the closure parameter (which does
                            // not exist yet).  `p[0] = 42` is `SetInt(GetVector(Var(p), 0), …)`,
                            // so the root var is the capture — one level deeper than the
                            // `Var(p)` shape an append presents, which is why an element write
                            // went unrecorded while an append did not (loft#1276).
                            if let Some(root) = accessor_root_var(first, data)
                                && root < variables.count()
                            {
                                mark(variables.name(root), out);
                            }
                            // A nested accessor chain rooted at the closure record, of ANY
                            // depth — `Call(Get*, [Var(closure_param), Int(fld)])` and every
                            // longer chain over it.  One level was enough for `s.x = 7` on a
                            // captured struct and NOT for `p[0] = 42` on a captured
                            // collection, whose target is `SetInt(GetVector(GetDbRef(closure,
                            // fld), i), …)` — two levels, so the write went unrecorded and a
                            // `&` parameter written only that way read as never modified
                            // (loft#1276).
                            if let Some(fld) = capture_field_of(first, closure_param, data)
                                && (fld as usize) < captured_names.len()
                            {
                                mark(&captured_names[fld as usize].clone(), out);
                            }
                        }
                        _ => {}
                    }
                }
            }
            // `@FR-F-ParamRef` — a capture handed to a `&` parameter is a write the closure
            // makes, as `n += 1` in its body is (P17-G7).
            let params = if (*d as usize) < data.definitions.len() {
                data.def(*d)
                    .attributes()
                    .iter()
                    .map(|a| matches!(a.typedef.base(), Type::RefVar(_)))
                    .collect()
            } else {
                Vec::new()
            };
            mark_ref_arguments(
                args,
                &params,
                captured_names,
                closure_param,
                variables,
                data,
                out,
            );
            for arg in args {
                walk_for_mutations(arg, captured_names, closure_param, variables, data, out);
            }
        }
        Value::CallRef(f, args) => {
            let params: Vec<bool> = match (*f < variables.count()).then(|| variables.tp(*f).base())
            {
                Some(Type::Function(params, ..)) => params
                    .iter()
                    .map(|p| matches!(p.base(), Type::RefVar(_)))
                    .collect(),
                _ => Vec::new(),
            };
            mark_ref_arguments(
                args,
                &params,
                captured_names,
                closure_param,
                variables,
                data,
                out,
            );
            for arg in args {
                walk_for_mutations(arg, captured_names, closure_param, variables, data, out);
            }
        }
        Value::Insert(args) | Value::Tuple(args) => {
            for arg in args {
                walk_for_mutations(arg, captured_names, closure_param, variables, data, out);
            }
        }
        Value::Block(b) | Value::Loop(b) => {
            for child in &b.operators {
                walk_for_mutations(child, captured_names, closure_param, variables, data, out);
            }
        }
        Value::If(c, t, f) => {
            walk_for_mutations(c, captured_names, closure_param, variables, data, out);
            walk_for_mutations(t, captured_names, closure_param, variables, data, out);
            walk_for_mutations(f, captured_names, closure_param, variables, data, out);
        }
        Value::Iter(_, init, step, body) => {
            walk_for_mutations(init, captured_names, closure_param, variables, data, out);
            walk_for_mutations(step, captured_names, closure_param, variables, data, out);
            walk_for_mutations(body, captured_names, closure_param, variables, data, out);
        }
        Value::Return(expr) | Value::Drop(expr) | Value::Yield(expr) => {
            walk_for_mutations(expr, captured_names, closure_param, variables, data, out);
        }
        _ => {}
    }
}

/// Whether storing a `have` where a `want` is declared is a NUMERIC narrowing — the one case the
/// element refusal's "would lose precision … cast with `as`" describes.  Any other pair (a text,
/// a vector or a record where a number is declared) is a different type, not a lossy one.
fn numeric_narrowing(have: &Type, want: &Type) -> bool {
    let numeric = |t: &Type| matches!(t.base(), Type::Integer(_) | Type::Float | Type::Single);
    numeric(have) && numeric(want)
}

#[cfg(test)]
mod plan22_phase01_mutation_detection_tests {
    //! Plan-22 phase 01 — verify `collect_mutated_captures` populates
    //! `data.def(d_nr).mutated_captures` correctly across the
    //! representative shapes phase 02 will consume.

    use crate::parser::Parser;

    /// Helper: parse a snippet and find the first capturing lambda
    /// definition.  Returns its `mutated_captures` clone.
    fn first_capturing_lambda_mutations(source: &str) -> Vec<String> {
        let mut p = Parser::new();
        // Load defaults so primitive types and operators resolve.
        let _ = p.parse_dir("default", true, false);
        p.parse_str(source, "phase01_test", false);
        for d_nr in 0..p.data.definitions() {
            let def = p.data.def(d_nr);
            if def.closure_record() != u32::MAX && !def.mutated_captures().is_empty() {
                return def.mutated_captures().to_vec();
            }
        }
        // Fall back to the first capturing lambda even when nothing
        // was detected — lets `assert_eq` show the actual empty vec.
        for d_nr in 0..p.data.definitions() {
            let def = p.data.def(d_nr);
            if def.closure_record() != u32::MAX {
                return def.mutated_captures().to_vec();
            }
        }
        Vec::new()
    }

    #[test]
    fn read_only_capture_yields_empty_set() {
        // Case A baseline — capture `n`, read it, never write.
        // mutated_captures should stay empty (the regression-net
        // signal that phases 02-05 must not flip).
        let mutated = first_capturing_lambda_mutations(
            r"
            fn test() {
                n = 5;
                f = fn(x: integer) -> integer { x + n };
                _ = f(10);
            }
            ",
        );
        assert!(
            mutated.is_empty(),
            "expected no mutations for read-only capture; got {mutated:?}"
        );
    }

    #[test]
    fn whole_binding_reassign_detected() {
        // Case B (basic) — `n = n + 1` rewrites the captured slot.
        // The Set arm of the walker catches this.
        let mutated = first_capturing_lambda_mutations(
            r"
            fn test() {
                n = 0;
                f = fn() { n = n + 1; };
                f();
            }
            ",
        );
        assert!(
            mutated.iter().any(|s| s == "n"),
            "expected `n` mutation detected; got {mutated:?}"
        );
    }

    #[test]
    fn struct_field_write_detected() {
        // Case B (Reference) — `s.x = ...` desugars to OpSetInt
        // on the captured Reference.  The MUTATING_OP_NAMES arm
        // catches it via `args[0] = Var(captured)`.
        let mutated = first_capturing_lambda_mutations(
            r"
            struct S { x: integer, y: integer }
            fn test() {
                s = S { x: 0, y: 0 };
                f = fn() { s.x = 7; };
                f();
            }
            ",
        );
        assert!(
            mutated.iter().any(|s| s == "s"),
            "expected `s` mutation detected; got {mutated:?}"
        );
    }

    #[test]
    fn text_append_detected() {
        // Case B (text capture) — `s += "x"` desugars to
        // OpAppendText on the captured text slot.
        let mutated = first_capturing_lambda_mutations(
            r#"
            fn test() {
                s = "";
                f = fn() { s += "x"; };
                f();
            }
            "#,
        );
        assert!(
            mutated.iter().any(|s| s == "s"),
            "expected `s` mutation detected; got {mutated:?}"
        );
    }

    #[test]
    fn multiple_captures_only_mutated_one_flagged() {
        // Read `r`, write `w`.  Only `w` should appear in mutated.
        let mutated = first_capturing_lambda_mutations(
            r"
            fn test() {
                r = 100;
                w = 0;
                f = fn() { w = w + r; };
                f();
            }
            ",
        );
        assert!(
            mutated.iter().any(|s| s == "w"),
            "expected `w` mutation detected; got {mutated:?}"
        );
        assert!(
            !mutated.iter().any(|s| s == "r"),
            "did not expect `r` (read-only) in mutated set; got {mutated:?}"
        );
    }
}

#[cfg(test)]
mod plan22_phase02d_i_scalars_to_box_tests {
    //! Plan-22 phase 02d-i — verify the parent-function
    //! `scalars_to_box` field is populated correctly across the
    //! representative shapes phase 02d-iii will consume.  No
    //! behavior change at this phase: the field is detection-only.

    use crate::parser::Parser;

    /// Helper: parse a snippet with a `fn test() { … }` and return
    /// `test`'s `scalars_to_box` field (sorted for stable assertion).
    fn test_fn_scalars_to_box(source: &str) -> Vec<String> {
        let mut p = Parser::new();
        let _ = p.parse_dir("default", true, false);
        p.parse_str(source, "phase02d_i_test", false);
        let test_d_nr = p.data.def_nr("n_test");
        if test_d_nr == u32::MAX {
            return Vec::new();
        }
        let mut names = p.data.def(test_d_nr).scalars_to_box().to_vec();
        names.sort();
        names
    }

    #[test]
    fn read_only_capture_yields_empty_box_set() {
        // Case A — capture `n`, read it, never write.
        // No name should be queued for boxing.
        let names = test_fn_scalars_to_box(
            r"
            fn test() {
                n = 5;
                f = fn(x: integer) -> integer { x + n };
                _ = f(10);
            }
            ",
        );
        assert!(
            names.is_empty(),
            "expected empty scalars_to_box for read-only capture; got {names:?}"
        );
    }

    #[test]
    fn integer_mutated_capture_pushed() {
        // The canonical 02d-iii target: `n = 0; f = fn() { n = n + 1; }`.
        let names = test_fn_scalars_to_box(
            r"
            fn test() {
                n = 0;
                f = fn() { n = n + 1; };
                f();
            }
            ",
        );
        assert_eq!(
            names,
            vec!["n".to_string()],
            "expected `n` queued for boxing; got {names:?}"
        );
    }

    #[test]
    fn text_mutated_capture_pushed() {
        // `s` is text — boxable per the 02d design (Text is in
        // the scalar set even though it has internal heap storage).
        let names = test_fn_scalars_to_box(
            r#"
            fn test() {
                s = "";
                f = fn() { s += "x"; };
                f();
            }
            "#,
        );
        assert_eq!(
            names,
            vec!["s".to_string()],
            "expected `s` queued for boxing; got {names:?}"
        );
    }

    #[test]
    fn struct_capture_not_pushed() {
        // `s` is a struct (Reference type) — handled by phase 02c
        // (auto-Reference), NOT by 02d-iii's boxing.  The
        // scalars_to_box field must EXCLUDE Reference captures.
        let names = test_fn_scalars_to_box(
            r"
            struct S { x: integer }
            fn test() {
                s = S { x: 0 };
                f = fn() { s.x = 7; };
                f();
            }
            ",
        );
        assert!(
            names.is_empty(),
            "Reference captures must NOT be queued for boxing; got {names:?}"
        );
    }

    #[test]
    fn multiple_captures_only_mutated_scalars_pushed() {
        // Read `r`, write `w`.  Only `w` (the mutated scalar) is
        // queued.  `r` (read-only) is excluded by phase 01's
        // mutated_captures filter.
        let names = test_fn_scalars_to_box(
            r"
            fn test() {
                r = 100;
                w = 0;
                f = fn() { w = w + r; };
                f();
            }
            ",
        );
        assert_eq!(
            names,
            vec!["w".to_string()],
            "expected `w` queued (not `r`); got {names:?}"
        );
    }

    #[test]
    fn multi_scalar_capture_all_pushed() {
        // Two scalars, both mutated.  Both should be queued.
        // (Sorted by the helper for stable assertion.)
        let names = test_fn_scalars_to_box(
            r"
            fn test() {
                a = 0;
                b = 0;
                f = fn() {
                    a = a + 1;
                    b = b + 2;
                };
                f();
            }
            ",
        );
        assert_eq!(
            names,
            vec!["a".to_string(), "b".to_string()],
            "expected both `a` and `b` queued; got {names:?}"
        );
    }

    #[test]
    fn dedup_when_two_lambdas_mutate_same_capture() {
        // Two separate lambdas in `test` both mutate `n`.  The
        // accumulator must dedup — `n` appears once, not twice.
        let names = test_fn_scalars_to_box(
            r"
            fn test() {
                n = 0;
                f1 = fn() { n = n + 1; };
                f2 = fn() { n = n + 2; };
                f1();
                f2();
            }
            ",
        );
        assert_eq!(
            names,
            vec!["n".to_string()],
            "expected `n` queued exactly once (deduped); got {names:?}"
        );
    }
}

#[cfg(test)]
mod plan22_phase02d_ii_cell_struct_synthesis_tests {
    //! Plan-22 phase 02d-ii — verify `synthesize_cell_structs`
    //! creates the canonical `__cell_<T>` structs in `Data` after
    //! parsing snippets that mutate scalar captures.  The structs
    //! are foundation infrastructure for 02d-iii's outer-binding
    //! rewrite; at this phase they exist but are never allocated
    //! or referenced (no behavior change).

    use crate::data::DefType;
    use crate::parser::Parser;

    /// Helper: parse a snippet and return the `(name, def_type)`
    /// of every `__cell_*` definition that exists in `Data`.
    fn cells_after(source: &str) -> Vec<(String, DefType)> {
        let mut p = Parser::new();
        let _ = p.parse_dir("default", true, false);
        p.parse_str(source, "phase02d_ii_test", false);
        let mut cells = Vec::new();
        for d_nr in 0..p.data.definitions() {
            let def = p.data.def(d_nr);
            if def.label().starts_with("__cell_") {
                cells.push((def.name().to_string(), def.def_type().clone()));
            }
        }
        cells.sort_by(|a, b| a.0.cmp(&b.0));
        cells
    }

    /// Helper: parse a snippet and return `value` field's type
    /// signature for the named cell struct.  Panics if the cell or
    /// its `value` attribute is missing — those failures should
    /// surface as test failures, not silent `None`s.
    fn cell_value_signature(source: &str, cell_name: &str) -> String {
        let mut p = Parser::new();
        let _ = p.parse_dir("default", true, false);
        p.parse_str(source, "phase02d_ii_test", false);
        let d_nr = p.data.made_nr(cell_name);
        assert_ne!(d_nr, u32::MAX, "cell `{cell_name}` not found");
        let def = p.data.def(d_nr);
        let attr = def
            .attributes
            .iter()
            .find(|a| a.name == "value")
            .unwrap_or_else(|| panic!("`value` attribute missing on `{cell_name}`"));
        format!("{:?}", attr.typedef)
    }

    #[test]
    fn integer_capture_creates_cell_integer() {
        let cells = cells_after(
            r"
            fn test() {
                n = 0;
                f = fn() { n = n + 1; };
                f();
            }
            ",
        );
        assert!(
            cells
                .iter()
                .any(|(n, t)| n == "__cell_integer" && *t == DefType::Struct),
            "expected `__cell_integer` Struct in Data; got {cells:?}"
        );
    }

    #[test]
    fn text_capture_creates_cell_text() {
        let cells = cells_after(
            r#"
            fn test() {
                s = "";
                f = fn() { s += "x"; };
                f();
            }
            "#,
        );
        assert!(
            cells
                .iter()
                .any(|(n, t)| n == "__cell_text" && *t == DefType::Struct),
            "expected `__cell_text` Struct in Data; got {cells:?}"
        );
    }

    #[test]
    fn read_only_capture_creates_no_cell() {
        let cells = cells_after(
            r"
            fn test() {
                n = 5;
                f = fn(x: integer) -> integer { x + n };
                _ = f(10);
            }
            ",
        );
        assert!(
            cells.is_empty(),
            "no cell should be synthesised for read-only capture; got {cells:?}"
        );
    }

    #[test]
    fn struct_capture_creates_no_cell() {
        // Struct (Reference) captures are handled by phase 02c's
        // auto-Reference path, NOT by 02d's boxing.  No `__cell_*`
        // should appear.
        let cells = cells_after(
            r"
            struct S { x: integer }
            fn test() {
                s = S { x: 0 };
                f = fn() { s.x = 7; };
                f();
            }
            ",
        );
        assert!(
            cells.is_empty(),
            "no cell should be synthesised for struct capture; got {cells:?}"
        );
    }

    #[test]
    fn dedup_two_integer_captures_share_one_cell() {
        // Two separate scalar bindings, both integer, both
        // mutated.  Exactly one `__cell_integer` should appear.
        let cells = cells_after(
            r"
            fn test() {
                a = 0;
                b = 0;
                f = fn() {
                    a = a + 1;
                    b = b + 2;
                };
                f();
            }
            ",
        );
        let count = cells.iter().filter(|(n, _)| n == "__cell_integer").count();
        assert_eq!(
            count, 1,
            "expected exactly one `__cell_integer`; got {count} (cells={cells:?})"
        );
    }

    #[test]
    fn distinct_types_create_distinct_cells() {
        // Mix of scalar types — each should get its own cell.
        let cells = cells_after(
            r#"
            fn test() {
                n = 0;
                s = "";
                b = false;
                f = fn() {
                    n = n + 1;
                    s += "x";
                    b = !b;
                };
                f();
            }
            "#,
        );
        let names: Vec<String> = cells.iter().map(|(n, _)| n.clone()).collect();
        assert!(
            names.contains(&"__cell_integer".to_string()),
            "expected __cell_integer; got {names:?}"
        );
        assert!(
            names.contains(&"__cell_text".to_string()),
            "expected __cell_text; got {names:?}"
        );
        assert!(
            names.contains(&"__cell_boolean".to_string()),
            "expected __cell_boolean; got {names:?}"
        );
    }

    #[test]
    fn cell_value_field_carries_canonical_type() {
        // Sanity check: the cell's `value` field exists and the
        // type signature renders as `Integer(...)` (the canonical
        // I32 template).  Phase 02d-iii will read/write through
        // this field.
        let sig = cell_value_signature(
            r"
            fn test() {
                n = 0;
                f = fn() { n = n + 1; };
                f();
            }
            ",
            "__cell_integer",
        );
        assert!(
            sig.starts_with("Integer("),
            "cell `value` field should be Integer-typed; got `{sig}`"
        );
    }

    #[test]
    fn dedup_across_two_lambdas() {
        // Two lambdas, each mutating its own integer capture.
        // Both reuse the single `__cell_integer` struct (the cell
        // is keyed by type, not by binding).
        let cells = cells_after(
            r"
            fn test() {
                a = 0;
                b = 0;
                f1 = fn() { a = a + 1; };
                f2 = fn() { b = b + 1; };
                f1();
                f2();
            }
            ",
        );
        let count = cells.iter().filter(|(n, _)| n == "__cell_integer").count();
        assert_eq!(
            count, 1,
            "expected single shared `__cell_integer` across two lambdas; got {count} (cells={cells:?})"
        );
    }
}

#[cfg(test)]
mod plan22_phase02d_iii_a_type_flip_tests {
    //! Plan-22 phase 02d-iii.a — verify
    //! `flip_scalars_to_box_types` replaces each boxed scalar
    //! local's type in the variables table with its
    //! `Reference(__cell_<T>, [])` form when invoked.
    //!
    //! Foundation step: the helper is shipped but
    //! INTENTIONALLY NOT WIRED into the parse_function pass-2
    //! entry yet.  The existing void-return-closure write-back
    //! mechanism in `parse_call_ref` (control.rs lines
    //! 3729-3755) handles today's `p86_lambda_capture_*`
    //! cases by copying the closure-record's scalar attribute
    //! back to the outer slot after each call.  Activating the
    //! flip in this commit would break that path
    //! (the outer slot's shape changes from 8B Integer to 12B
    //! DbRef, segfaulting the write-back's `v_set`).
    //!
    //! 02d-iii.e activates the flip from `parse_function`
    //! AFTER 02d-iii.b-d have wired cell-based propagation
    //! (auto-Reference closure-record attribute + shared-DbRef
    //! reads/writes), at which point the write-back path can
    //! be removed without a regression.
    //!
    //! These tests invoke the helper EXPLICITLY on a parsed
    //! parser state — they verify the helper's logic in
    //! isolation, independent of the integration path.

    use crate::data::Type;
    use crate::parser::Parser;

    /// Helper: parse a snippet, restore pass-2 entry state for
    /// `n_test` (set context, restore vars), invoke the flip
    /// helper, and return the type of `var_name` after the
    /// flip.  Panics if the function or variable is missing.
    fn flipped_type_of_var(source: &str, var_name: &str) -> Type {
        let mut p = Parser::new();
        let _ = p.parse_dir("default", true, false);
        p.parse_str(source, "phase02d_iii_a_test", false);
        let test_d_nr = p.data.def_nr("n_test");
        assert_ne!(test_d_nr, u32::MAX, "function `n_test` not found");
        // Restore parse_function pass-2 entry state for the
        // test fn: set context + drain the def's saved vars
        // back into self.vars (the inverse of the save at the
        // end of parse_function).
        p.context = test_d_nr;
        // Reset p.vars to a fresh Function and drain the saved
        // pass-2 variables back into it (mirrors parse_function's
        // line-547 `Function::new` + line-853 `vars.append`).
        p.vars = crate::variables::Function::new("phase02d_iii_a_test", "test.loft");
        p.vars
            .append(&mut p.data.bodies[test_d_nr as usize].variables);
        // Invoke the flip helper under test.
        p.flip_scalars_to_box_types();
        let v_nr = p.vars.var(crate::variables::VarName::written(var_name));
        assert_ne!(v_nr, u16::MAX, "variable `{var_name}` not found");
        p.vars.tp(v_nr).clone()
    }

    #[test]
    fn integer_mutated_capture_flipped_to_reference_cell_integer() {
        // The canonical 02d-iii target.  After explicit flip,
        // `n`'s type becomes `Reference(__cell_integer, [])`.
        let tp = flipped_type_of_var(
            r"
            fn test() {
                n = 0;
                f = fn() { n = n + 1; };
                f();
            }
            ",
            "n",
        );
        match tp {
            Type::Reference(_, ref deps) => {
                assert!(
                    deps.is_empty(),
                    "boxed-scalar Reference should be heap-owned (empty deps); got {deps:?}"
                );
            }
            other => panic!("expected Reference(__cell_integer, []); got {other:?}"),
        }
    }

    #[test]
    fn read_only_capture_keeps_integer_type() {
        // Case A — capture `n` for reading only.  Type stays as
        // Integer; `flip_scalars_to_box_types` must NOT touch it.
        let tp = flipped_type_of_var(
            r"
            fn test() {
                n = 5;
                f = fn(x: integer) -> integer { x + n };
                _ = f(10);
            }
            ",
            "n",
        );
        assert!(
            matches!(tp, Type::Integer(_)),
            "read-only capture must NOT be flipped; got {tp:?}"
        );
    }

    #[test]
    fn struct_capture_keeps_struct_reference_type() {
        // Case B (Reference) — `s` is a struct; phase 02c handles
        // the auto-Reference encoding, NOT 02d-iii's boxing.
        let tp = flipped_type_of_var(
            r"
            struct S { x: integer }
            fn test() {
                s = S { x: 0 };
                f = fn() { s.x = 7; };
                f();
            }
            ",
            "s",
        );
        match tp {
            Type::Reference(_, _) => {
                // d_nr should NOT be a __cell_* struct; it's S.
                // (The flip helper doesn't touch struct
                // captures because `cell_struct_name` returns
                // `None` for `Type::Reference`.)
            }
            other => panic!("expected Reference(S, _); got {other:?}"),
        }
    }

    #[test]
    fn no_mutation_no_flip() {
        // Local `n` exists but is never captured by any closure —
        // scalars_to_box is empty for `n_test`, so the helper
        // is a no-op and `n` stays as Integer.
        let tp = flipped_type_of_var(
            r"
            fn test() {
                n = 5;
                _ = n + 1;
            }
            ",
            "n",
        );
        assert!(
            matches!(tp, Type::Integer(_)),
            "uncaptured local must NOT be flipped; got {tp:?}"
        );
    }

    #[test]
    fn multi_scalar_capture_flips_each() {
        // Two distinct scalar captures, both mutated.  Both
        // should be flipped to their respective cell References
        // when the helper is invoked.
        let mut p = Parser::new();
        let _ = p.parse_dir("default", true, false);
        p.parse_str(
            r#"
            fn test() {
                n = 0;
                s = "";
                f = fn() {
                    n = n + 1;
                    s += "x";
                };
                f();
            }
            "#,
            "phase02d_iii_a_test",
            false,
        );
        let test_d_nr = p.data.def_nr("n_test");
        let cell_int = p.data.made_nr("__cell_integer");
        let cell_text = p.data.made_nr("__cell_text");
        assert_ne!(cell_int, u32::MAX, "__cell_integer missing");
        assert_ne!(cell_text, u32::MAX, "__cell_text missing");
        // Restore pass-2 entry state and invoke the flip helper.
        p.context = test_d_nr;
        // Reset p.vars to a fresh Function and drain the saved
        // pass-2 variables back into it (mirrors parse_function's
        // line-547 `Function::new` + line-853 `vars.append`).
        p.vars = crate::variables::Function::new("phase02d_iii_a_test", "test.loft");
        p.vars
            .append(&mut p.data.bodies[test_d_nr as usize].variables);
        p.flip_scalars_to_box_types();
        let n_nr = p.vars.var(crate::variables::VarName::written("n"));
        let s_nr = p.vars.var(crate::variables::VarName::written("s"));
        assert_ne!(n_nr, u16::MAX, "`n` not found in vars");
        assert_ne!(s_nr, u16::MAX, "`s` not found in vars");
        match p.vars.tp(n_nr) {
            Type::Reference(d, deps) => {
                assert_eq!(*d, cell_int, "`n` should point at __cell_integer");
                assert!(deps.is_empty());
            }
            other => panic!("`n` not flipped: {other:?}"),
        }
        // Plan-22 phase 02d-vi — text is now flipped via the
        // bypass guard added in `parse_assign_op` for boxed-text
        // LHS shape.  `s` should be Reference(__cell_text, []).
        match p.vars.tp(s_nr) {
            Type::Reference(d, deps) => {
                assert_eq!(*d, cell_text, "`s` should point at __cell_text");
                assert!(deps.is_empty());
            }
            other => panic!("`s` not flipped to __cell_text: {other:?}"),
        }
    }
}

#[cfg(test)]
mod plan22_phase02d_iii_b_read_auto_deref_tests {
    //! Plan-22 phase 02d-iii.b — verify
    //! `auto_deref_boxed_scalar` wraps reads of
    //! `Reference(__cell_<T>, _)` variables in
    //! `Call(OpGet<T>, [code, Int(0)])` and returns the
    //! cell's value-field type.
    //!
    //! Foundation step: the helper IS hooked into `parse_var`'s
    //! natural-return path, but it's a no-op in production
    //! because no variable carries the trigger type yet (phase
    //! 02d-iii.a's flip is dormant — see its test module).
    //! Phase 02d-iii.e activates the flip + this hook fires for
    //! real on every captured-scalar read in the parent body
    //! and the closure body.
    //!
    //! These tests invoke the helper directly with constructed
    //! inputs — they verify the wrapping logic in isolation,
    //! independent of the integration path.

    use crate::data::{Deps, Type, Value};
    use crate::parser::Parser;

    /// Helper: build a parser with defaults loaded so the OpGet*
    /// definitions exist in `Data`, then synthesise the named
    /// cell struct via the same machinery phase 02d-ii uses.
    fn parser_with_cell(value_tp: &Type, cell_name: &str) -> (Parser, u32) {
        let mut p = Parser::new();
        let _ = p.parse_dir("default", true, false);
        // Build the cell struct directly (mirrors
        // `synthesize_cell_structs`).
        let cell_d_nr = p
            .data
            .add_made_def(cell_name, p.lexer.pos(), crate::data::DefType::Struct);
        p.data
            .add_attribute(&mut p.lexer, cell_d_nr, "value", value_tp.clone());
        (p, cell_d_nr)
    }

    #[test]
    fn integer_cell_wraps_with_op_get_int() {
        let (mut p, cell_d_nr) = parser_with_cell(
            &Type::Integer(crate::data::IntegerSpec::signed32()),
            "__cell_integer",
        );
        let mut code = Value::Var(7);
        let new_t = p.auto_deref_boxed_scalar(&mut code, Type::Reference(cell_d_nr, Deps::none()));
        // Expect: Call(OpGetInt, [Var(7), Int(0)])
        let op_d_nr = p.data.def_nr("OpGetInt");
        match &code {
            Value::Call(d, args) => {
                assert_eq!(*d, op_d_nr, "expected OpGetInt; got d_nr={d}");
                assert_eq!(args.len(), 2);
                assert!(matches!(args[0], Value::Var(7)));
                assert!(matches!(args[1], Value::Int(0)));
            }
            other => panic!("expected Call(OpGetInt, …); got {other:?}"),
        }
        assert!(
            matches!(new_t, Type::Integer(_)),
            "expected Integer return type; got {new_t:?}"
        );
    }

    #[test]
    fn text_cell_wraps_with_op_get_text() {
        let (mut p, cell_d_nr) = parser_with_cell(&Type::Text(Deps::none()), "__cell_text");
        let mut code = Value::Var(3);
        let new_t = p.auto_deref_boxed_scalar(&mut code, Type::Reference(cell_d_nr, Deps::none()));
        let op_d_nr = p.data.def_nr("OpGetText");
        match &code {
            Value::Call(d, args) => {
                assert_eq!(*d, op_d_nr);
                assert_eq!(args.len(), 2);
            }
            other => panic!("expected Call(OpGetText, …); got {other:?}"),
        }
        assert!(matches!(new_t, Type::Text(_)));
    }

    #[test]
    fn boolean_cell_wraps_byte_then_eq() {
        let (mut p, cell_d_nr) = parser_with_cell(&Type::Boolean, "__cell_boolean");
        let mut code = Value::Var(5);
        let new_t = p.auto_deref_boxed_scalar(&mut code, Type::Reference(cell_d_nr, Deps::none()));
        // @PLN17: boolean now reads its byte directly (0/1/255), like a plain enum —
        // Call(OpGetBoolean, [Var(5), Int(0)]) — not the old OpEqInt(OpGetByte, 1).
        let get_bool_d_nr = p.data.def_nr("OpGetBoolean");
        match &code {
            Value::Call(d, args) => {
                assert_eq!(
                    *d, get_bool_d_nr,
                    "boolean cell read should be OpGetBoolean"
                );
                assert_eq!(args.len(), 2);
            }
            other => panic!("expected Call(OpGetBoolean, …); got {other:?}"),
        }
        assert_eq!(new_t, Type::Boolean);
    }

    #[test]
    fn float_cell_wraps_with_op_get_float() {
        let (mut p, cell_d_nr) = parser_with_cell(&Type::Float, "__cell_float");
        let mut code = Value::Var(2);
        let new_t = p.auto_deref_boxed_scalar(&mut code, Type::Reference(cell_d_nr, Deps::none()));
        let op_d_nr = p.data.def_nr("OpGetFloat");
        if let Value::Call(d, _) = &code {
            assert_eq!(*d, op_d_nr);
        } else {
            panic!("expected Call(OpGetFloat, …); got {code:?}");
        }
        assert_eq!(new_t, Type::Float);
    }

    #[test]
    fn character_cell_wraps_with_op_get_character() {
        let (mut p, cell_d_nr) = parser_with_cell(&Type::Character, "__cell_character");
        let mut code = Value::Var(4);
        let new_t = p.auto_deref_boxed_scalar(&mut code, Type::Reference(cell_d_nr, Deps::none()));
        let op_d_nr = p.data.def_nr("OpGetCharacter");
        if let Value::Call(d, _) = &code {
            assert_eq!(*d, op_d_nr);
        } else {
            panic!("expected Call(OpGetCharacter, …); got {code:?}");
        }
        assert_eq!(new_t, Type::Character);
    }

    #[test]
    fn non_cell_reference_returns_unchanged() {
        // A regular struct Reference (not a __cell_*) must NOT
        // be auto-dereffed.  This is the dormancy guarantee for
        // production code with no boxed scalars.
        let mut p = Parser::new();
        let _ = p.parse_dir("default", true, false);
        // Synthesise a non-cell struct directly so the test
        // doesn't depend on which structs the defaults provide.
        let s_d_nr = p
            .data
            .add_def("MyStruct", p.lexer.pos(), crate::data::DefType::Struct);
        let mut code = Value::Var(1);
        let original_code = code.clone();
        let new_t = p.auto_deref_boxed_scalar(&mut code, Type::Reference(s_d_nr, Deps::none()));
        assert_eq!(
            code, original_code,
            "non-cell Reference must not be wrapped"
        );
        assert!(
            matches!(new_t, Type::Reference(_, _)),
            "non-cell Reference type must pass through unchanged; got {new_t:?}"
        );
    }

    #[test]
    fn non_reference_type_returns_unchanged() {
        // Passing a bare Integer through the helper must be a
        // no-op (no Reference, nothing to deref).
        let mut p = Parser::new();
        let _ = p.parse_dir("default", true, false);
        let mut code = Value::Int(42);
        let original_code = code.clone();
        let new_t = p.auto_deref_boxed_scalar(
            &mut code,
            Type::Integer(crate::data::IntegerSpec::signed32()),
        );
        assert_eq!(code, original_code, "Integer input must not be wrapped");
        assert!(matches!(new_t, Type::Integer(_)));
    }

    #[test]
    fn parse_var_path_no_op_for_non_cell_locals() {
        // Smoke test through the parse_var integration path: a
        // normal local Integer goes through `parse_var` ->
        // `auto_deref_boxed_scalar` -> returns unchanged.
        // Verifies the production hook is dormant for non-boxed
        // variables.
        let mut p = Parser::new();
        let _ = p.parse_dir("default", true, false);
        p.parse_str(
            r"
            fn test() {
                n = 42;
                _ = n + 1;
            }
            ",
            "phase02d_iii_b_test",
            false,
        );
        let test_d_nr = p.data.def_nr("n_test");
        let vars = p.data.body(test_d_nr).variables();
        let mut found_n = false;
        for v_nr in 0..vars.next_var() {
            if vars.name(v_nr) == "n" {
                assert!(
                    matches!(vars.tp(v_nr), Type::Integer(_)),
                    "non-boxed `n` must stay Integer; got {:?}",
                    vars.tp(v_nr)
                );
                found_n = true;
            }
        }
        assert!(found_n, "`n` not found in vars table");
    }
}

#[cfg(test)]
mod plan22_phase02d_iii_c_assign_rewrite_tests {
    //! Plan-22 phase 02d-iii.c — verify
    //! `boxed_scalar_assign_rewrite` builds the correct IR for
    //! first vs subsequent assignments to a boxed-scalar local,
    //! plus `change_var_type` guard preserves the flipped type.
    //!
    //! Foundation step: helpers are shipped as infrastructure; a
    //! `parse_assign_op` hook activates them with 02d-iii.e
    //! (after 02d-iii.d wires the closure-body write rewrite).
    //! With the flip dormant in production, no variable carries
    //! the trigger type and the helpers return None / no-op for
    //! every assignment in real code.

    use crate::data::{Type, Value};
    use crate::parser::Parser;

    /// Helper: build a parser with defaults loaded, synthesise a
    /// `__cell_<T>` struct with the given value-field type, and
    /// add a fresh variable named `name` with type
    /// `Reference(cell_d_nr, [])`.
    fn parser_with_boxed_local(
        value_tp: &Type,
        cell_name: &str,
        var_name: &str,
    ) -> (Parser, u32, u16) {
        let mut p = Parser::new();
        let _ = p.parse_dir("default", true, false);
        let cell_d_nr = p
            .data
            .add_made_def(cell_name, p.lexer.pos(), crate::data::DefType::Struct);
        p.data
            .add_attribute(&mut p.lexer, cell_d_nr, "value", value_tp.clone());
        let v_nr = p.vars.add_variable(
            crate::variables::VarName::written(var_name),
            &Type::Reference(cell_d_nr, crate::data::Deps::none()),
            &mut p.lexer,
        );
        (p, cell_d_nr, v_nr)
    }

    #[test]
    fn first_set_integer_emits_alloc_and_fill() {
        let (p, cell_d_nr, v_nr) = parser_with_boxed_local(
            &Type::Integer(crate::data::IntegerSpec::signed32()),
            "__cell_integer",
            "n",
        );
        let ir = p
            .boxed_scalar_assign_rewrite(v_nr, "=", Value::Int(42))
            .expect("expected rewrite IR");
        let op_db = p.data.def_nr("OpDatabase");
        let op_set = p.data.def_nr("OpSetInt");
        let cell_kt = i32::from(p.data.def(cell_d_nr).known_type());
        let Value::Insert(ops) = ir else {
            panic!("expected Insert");
        };
        assert_eq!(ops.len(), 3);
        match &ops[0] {
            Value::Set(set_v, val) => {
                assert_eq!(*set_v, v_nr);
                assert!(matches!(**val, Value::Null));
            }
            other => panic!("op[0] should be Set(n, Null); got {other:?}"),
        }
        match &ops[1] {
            Value::Call(d, args) => {
                assert_eq!(*d, op_db);
                assert_eq!(args.len(), 2);
                assert!(matches!(args[0], Value::Var(x) if x == v_nr));
                assert!(matches!(args[1], Value::Int(kt) if kt == cell_kt));
            }
            other => panic!("op[1] should be OpDatabase(n, kt); got {other:?}"),
        }
        match &ops[2] {
            Value::Call(d, args) => {
                assert_eq!(*d, op_set);
                assert_eq!(args.len(), 3);
                assert!(matches!(args[0], Value::Var(x) if x == v_nr));
                assert!(matches!(args[1], Value::Int(0)));
                assert!(matches!(args[2], Value::Int(42)));
            }
            other => panic!("op[2] should be OpSetInt(n, 0, 42); got {other:?}"),
        }
    }

    #[test]
    fn subsequent_set_integer_emits_field_write_only() {
        let (mut p, _cell_d_nr, v_nr) = parser_with_boxed_local(
            &Type::Integer(crate::data::IntegerSpec::signed32()),
            "__cell_integer",
            "n",
        );
        p.vars.defined(v_nr);
        let ir = p
            .boxed_scalar_assign_rewrite(v_nr, "=", Value::Int(7))
            .expect("expected rewrite IR");
        let op_set = p.data.def_nr("OpSetInt");
        match ir {
            Value::Call(d, args) => {
                assert_eq!(d, op_set);
                assert_eq!(args.len(), 3);
                assert!(matches!(args[0], Value::Var(x) if x == v_nr));
                assert!(matches!(args[1], Value::Int(0)));
                assert!(matches!(args[2], Value::Int(7)));
            }
            other => panic!("expected Call(OpSetInt, ...); got {other:?}"),
        }
    }

    #[test]
    fn text_first_set_uses_op_set_text() {
        let (p, _cell_d_nr, v_nr) =
            parser_with_boxed_local(&Type::Text(crate::data::Deps::none()), "__cell_text", "s");
        let op_set = p.data.def_nr("OpSetText");
        let ir = p
            .boxed_scalar_assign_rewrite(v_nr, "=", Value::Text("hi".to_string()))
            .expect("expected rewrite IR");
        let Value::Insert(ops) = ir else {
            panic!("expected Insert");
        };
        if let Value::Call(d, _) = &ops[2] {
            assert_eq!(*d, op_set);
        } else {
            panic!("op[2] not a Call");
        }
    }

    #[test]
    fn float_first_set_uses_op_set_float() {
        let (p, _cell_d_nr, v_nr) = parser_with_boxed_local(&Type::Float, "__cell_float", "f");
        let op_set = p.data.def_nr("OpSetFloat");
        let ir = p
            .boxed_scalar_assign_rewrite(v_nr, "=", Value::Float(2.5))
            .expect("expected rewrite IR");
        if let Value::Insert(ops) = &ir
            && let Value::Call(d, _) = &ops[2]
        {
            assert_eq!(*d, op_set);
        } else {
            panic!("expected Insert([_, _, Call(OpSetFloat, _)]); got {ir:?}");
        }
    }

    #[test]
    fn non_boxed_var_returns_none() {
        let mut p = Parser::new();
        let _ = p.parse_dir("default", true, false);
        let v_nr = p.vars.add_variable(
            crate::variables::VarName::written("n"),
            &Type::Integer(crate::data::IntegerSpec::signed32()),
            &mut p.lexer,
        );
        let result = p.boxed_scalar_assign_rewrite(v_nr, "=", Value::Int(0));
        assert!(
            result.is_none(),
            "non-boxed Integer must not be rewritten; got {result:?}"
        );
    }

    #[test]
    fn non_cell_reference_returns_none() {
        let mut p = Parser::new();
        let _ = p.parse_dir("default", true, false);
        let s_d_nr = p
            .data
            .add_def("MyStruct", p.lexer.pos(), crate::data::DefType::Struct);
        let v_nr = p.vars.add_variable(
            crate::variables::VarName::written("s"),
            &Type::Reference(s_d_nr, crate::data::Deps::none()),
            &mut p.lexer,
        );
        let result = p.boxed_scalar_assign_rewrite(v_nr, "=", Value::Null);
        assert!(
            result.is_none(),
            "non-cell Reference must not be rewritten; got {result:?}"
        );
    }

    #[test]
    fn compound_op_returns_none() {
        let (p, _cell_d_nr, v_nr) = parser_with_boxed_local(
            &Type::Integer(crate::data::IntegerSpec::signed32()),
            "__cell_integer",
            "n",
        );
        for op in &["+=", "-=", "*=", "/=", "%="] {
            let result = p.boxed_scalar_assign_rewrite(v_nr, op, Value::Int(1));
            assert!(
                result.is_none(),
                "op `{op}` must not be rewritten by 02d-iii.c; got {result:?}"
            );
        }
    }

    #[test]
    fn boolean_first_set_uses_op_set_boolean() {
        // This case used to fall through, deferred on the premise that a boolean cell
        // needs the 4-arg `OpSetByte(ref, fld, min, val)`.  The premise was wrong: the
        // working boxed-boolean lowering emits the 3-arg `OpSetBoolean`, the same shape
        // as every other cell write.  #685 needed it for a boxed boolean PARAMETER's
        // entry seed, which has no assignment of its own to route through.
        let (p, _cell_d_nr, v_nr) = parser_with_boxed_local(&Type::Boolean, "__cell_boolean", "b");
        let op_set = p.data.def_nr("OpSetBoolean");
        let ir = p
            .boxed_scalar_assign_rewrite(v_nr, "=", Value::Boolean(true))
            .expect("expected rewrite IR");
        if let Value::Insert(ops) = &ir
            && let Value::Call(d, args) = &ops[2]
        {
            assert_eq!(*d, op_set);
            assert_eq!(args.len(), 3, "OpSetBoolean is a 3-arg write");
        } else {
            panic!("expected Insert([_, _, Call(OpSetBoolean, _)]); got {ir:?}");
        }
    }

    #[test]
    fn change_var_type_guard_preserves_flipped_type() {
        // The `change_var_type` guard added in 02d-iii.c: if the
        // variable's current type is `Reference(__cell_integer, _)`,
        // calling `change_var_type` with an Integer arg must NOT
        // revert it.  Without this guard, parse_assign_op's
        // `change_var(to, &s_type)` would undo the flip on every
        // `n = expr`.
        let (mut p, cell_d_nr, v_nr) = parser_with_boxed_local(
            &Type::Integer(crate::data::IntegerSpec::signed32()),
            "__cell_integer",
            "n",
        );
        // The guard only fires when !first_pass.
        p.first_pass = false;
        crate::diagnostics::set_first_pass(false);
        p.change_var_type(v_nr, &Type::Integer(crate::data::IntegerSpec::signed32()));
        match p.vars.tp(v_nr) {
            Type::Reference(d, _) => {
                assert_eq!(*d, cell_d_nr, "type was reverted; flip not preserved");
            }
            other => panic!("type was reverted to {other:?}"),
        }
    }
}

#[cfg(test)]
mod plan22_phase02d_iii_d_alloc_prepend_tests {
    //! Plan-22 phase 02d-iii.d — verify
    //! `maybe_prepend_cell_alloc` wraps a first-set
    //! `Call(OpSet<T>, [Var(n), 0, rhs])` with the cell
    //! allocation preamble, and is a no-op for subsequent sets,
    //! closure-body writes (where LHS inner is non-Var), and
    //! non-boxed locals.
    //!
    //! The closure-body write rewrite is delivered FOR FREE by
    //! 02d-iii.b's auto-deref + `call_to_set_op` in
    //! `parser/operators.rs:283` — the existing machinery
    //! already maps `OpGetInt` → `OpSetInt` when the LHS shape
    //! is `Call(OpGetInt, [<inner>, Int(pos)])`.  This helper
    //! delivers the OUTER-binding alloc that the auto-deref +
    //! `call_to_set_op` path doesn't provide.
    //!
    //! Foundation step: helper is shipped as infrastructure;
    //! a `parse_assign_op` hook activates it with 02d-iii.e.

    use crate::data::{Type, Value};
    use crate::parser::Parser;

    /// Helper: build a parser with defaults loaded, synthesise a
    /// `__cell_<T>` struct, and add a fresh boxed-scalar local.
    fn parser_with_boxed_local(
        value_tp: &Type,
        cell_name: &str,
        var_name: &str,
    ) -> (Parser, u32, u16) {
        let mut p = Parser::new();
        let _ = p.parse_dir("default", true, false);
        let cell_d_nr = p
            .data
            .add_made_def(cell_name, p.lexer.pos(), crate::data::DefType::Struct);
        p.data
            .add_attribute(&mut p.lexer, cell_d_nr, "value", value_tp.clone());
        let v_nr = p.vars.add_variable(
            crate::variables::VarName::written(var_name),
            &Type::Reference(cell_d_nr, crate::data::Deps::none()),
            &mut p.lexer,
        );
        (p, cell_d_nr, v_nr)
    }

    #[test]
    fn first_set_wraps_with_alloc() {
        let (mut p, cell_d_nr, v_nr) = parser_with_boxed_local(
            &Type::Integer(crate::data::IntegerSpec::signed32()),
            "__cell_integer",
            "n",
        );
        let op_get = p.data.def_nr("OpGetInt");
        let op_set = p.data.def_nr("OpSetInt");
        let op_db = p.data.def_nr("OpDatabase");
        let lhs = Value::Call(op_get, vec![Value::Var(v_nr), Value::Int(0)]);
        let result = Value::Call(
            op_set,
            vec![Value::Var(v_nr), Value::Int(0), Value::Int(42)],
        );
        let wrapped = p.maybe_prepend_cell_alloc(result.clone(), &lhs);
        let cell_kt = i32::from(p.data.def(cell_d_nr).known_type());
        let Value::Insert(ops) = wrapped else {
            panic!("expected Insert wrap; got non-Insert");
        };
        assert_eq!(ops.len(), 3);
        match &ops[0] {
            Value::Set(set_v, val) => {
                assert_eq!(*set_v, v_nr);
                assert!(matches!(**val, Value::Null));
            }
            other => panic!("op[0] should be Set(n, Null); got {other:?}"),
        }
        match &ops[1] {
            Value::Call(d, args) => {
                assert_eq!(*d, op_db);
                assert!(matches!(args[0], Value::Var(x) if x == v_nr));
                assert!(matches!(args[1], Value::Int(kt) if kt == cell_kt));
            }
            other => panic!("op[1] should be OpDatabase(n, kt); got {other:?}"),
        }
        assert_eq!(ops[2], result, "op[2] should be the original OpSetInt call");
        assert!(
            p.vars.is_defined(v_nr),
            "variable should be marked defined after first-set alloc"
        );
    }

    #[test]
    fn subsequent_set_unchanged() {
        let (mut p, _cell_d_nr, v_nr) = parser_with_boxed_local(
            &Type::Integer(crate::data::IntegerSpec::signed32()),
            "__cell_integer",
            "n",
        );
        p.vars.defined(v_nr);
        let op_get = p.data.def_nr("OpGetInt");
        let op_set = p.data.def_nr("OpSetInt");
        let lhs = Value::Call(op_get, vec![Value::Var(v_nr), Value::Int(0)]);
        let result = Value::Call(op_set, vec![Value::Var(v_nr), Value::Int(0), Value::Int(7)]);
        let wrapped = p.maybe_prepend_cell_alloc(result.clone(), &lhs);
        assert_eq!(wrapped, result, "subsequent set should not be wrapped");
    }

    #[test]
    fn closure_body_lhs_is_no_op() {
        // When the LHS auto-deref's inner is a Call (e.g.
        // get_field(closure, n_field)) instead of Var(n), the
        // helper is a no-op — the cell was already allocated by
        // the parent.
        let mut p = Parser::new();
        let _ = p.parse_dir("default", true, false);
        let op_get = p.data.def_nr("OpGetInt");
        let op_set = p.data.def_nr("OpSetInt");
        let fake_get_field = Value::Call(op_get, vec![Value::Var(99), Value::Int(8)]);
        let lhs = Value::Call(op_get, vec![fake_get_field.clone(), Value::Int(0)]);
        let result = Value::Call(op_set, vec![fake_get_field, Value::Int(0), Value::Int(11)]);
        let wrapped = p.maybe_prepend_cell_alloc(result.clone(), &lhs);
        assert_eq!(
            wrapped, result,
            "closure-body LHS (non-Var inner) should not be wrapped"
        );
    }

    #[test]
    fn non_boxed_lhs_is_no_op() {
        let mut p = Parser::new();
        let _ = p.parse_dir("default", true, false);
        let s_d_nr = p
            .data
            .add_def("MyStruct", p.lexer.pos(), crate::data::DefType::Struct);
        let v_nr = p.vars.add_variable(
            crate::variables::VarName::written("s"),
            &Type::Reference(s_d_nr, crate::data::Deps::none()),
            &mut p.lexer,
        );
        let op_get = p.data.def_nr("OpGetInt");
        let op_set = p.data.def_nr("OpSetInt");
        let lhs = Value::Call(op_get, vec![Value::Var(v_nr), Value::Int(0)]);
        let result = Value::Call(
            op_set,
            vec![Value::Var(v_nr), Value::Int(0), Value::Int(99)],
        );
        let wrapped = p.maybe_prepend_cell_alloc(result.clone(), &lhs);
        assert_eq!(
            wrapped, result,
            "non-cell Reference LHS should not be wrapped"
        );
    }

    #[test]
    fn non_call_lhs_is_no_op() {
        let (mut p, _cell_d_nr, v_nr) = parser_with_boxed_local(
            &Type::Integer(crate::data::IntegerSpec::signed32()),
            "__cell_integer",
            "n",
        );
        let lhs = Value::Var(v_nr);
        let result = Value::Set(v_nr, Box::new(Value::Int(5)));
        let wrapped = p.maybe_prepend_cell_alloc(result.clone(), &lhs);
        assert_eq!(
            wrapped, result,
            "non-Call LHS (no auto-deref pattern) should not be wrapped"
        );
    }

    #[test]
    fn lhs_with_non_zero_offset_is_no_op() {
        // Non-zero offset means struct field read, not cell
        // value read.  Helper returns unchanged.
        let (mut p, _cell_d_nr, v_nr) = parser_with_boxed_local(
            &Type::Integer(crate::data::IntegerSpec::signed32()),
            "__cell_integer",
            "n",
        );
        let op_get = p.data.def_nr("OpGetInt");
        let op_set = p.data.def_nr("OpSetInt");
        let lhs = Value::Call(op_get, vec![Value::Var(v_nr), Value::Int(8)]);
        let result = Value::Call(op_set, vec![Value::Var(v_nr), Value::Int(8), Value::Int(3)]);
        let wrapped = p.maybe_prepend_cell_alloc(result.clone(), &lhs);
        assert_eq!(wrapped, result, "non-zero-offset LHS should not be wrapped");
    }

    #[test]
    fn text_cell_first_set_uses_correct_kt() {
        let (mut p, cell_d_nr, v_nr) =
            parser_with_boxed_local(&Type::Text(crate::data::Deps::none()), "__cell_text", "s");
        let op_get = p.data.def_nr("OpGetText");
        let op_set = p.data.def_nr("OpSetText");
        let lhs = Value::Call(op_get, vec![Value::Var(v_nr), Value::Int(0)]);
        let result = Value::Call(
            op_set,
            vec![Value::Var(v_nr), Value::Int(0), Value::Text("hi".into())],
        );
        let wrapped = p.maybe_prepend_cell_alloc(result, &lhs);
        let cell_kt = i32::from(p.data.def(cell_d_nr).known_type());
        if let Value::Insert(ops) = wrapped
            && let Value::Call(_, args) = &ops[1]
        {
            assert!(matches!(args[1], Value::Int(kt) if kt == cell_kt));
        } else {
            panic!("expected Insert with OpDatabase op[1]");
        }
    }
}

/// @PLN157 § V-d — is this vector-literal element a call whose hidden RECORD buffer may be
/// the element itself?  Answers the callee, the buffer's argument index and the call's
/// arguments; `None` keeps today's copy.
///
/// The set is Route R's: a loft-defined callee with a hidden buffer whose record is
/// non-nullable and written whole by a literal (the synthetic-nullable exclusion is
/// `record_is_fully_written_by_a_literal`'s), whose fields are scalars, texts, plain
/// vectors or inline records (a keyed collection or a struct-enum field keeps the copy),
/// and the argument in the buffer's position is the buffer the caller minted for this
/// call (`caller_hidden_buf`), so substituting it changes only where the answer is built.
/// A projection of a call, a nullable return and a call through a fn-ref answer `None`.
impl Parser {
    pub(crate) fn element_call_takes_record_buffer(
        &self,
        p: &Value,
    ) -> Option<(u32, usize, Vec<Value>)> {
        let Value::Call(fn_nr, args) = p.unspan() else {
            return None;
        };
        let def = self.data.def(*fn_nr);
        if !def.name().starts_with("n_") || self.data.is_native_callee(*fn_nr) {
            return None;
        }
        // `@FR-N-Shape` — a nullable return keeps the copy, said so rather than left to a
        // bare match that cannot see the wrapper.
        if def.returned().peel_optional().1 {
            return None;
        }
        let Type::Reference(td, _) = def.returned().base() else {
            return None;
        };
        // The caller must ADOPT the answer raw: a return that names its hidden buffer
        // (`S["t"]`, the NRVO shape) takes the copy dispatch at the temp's `Set`, which
        // `OpDatabase`s into the temp's previous store — the one the copy's free bit
        // released a turn earlier — and the recycled number corrupts the vector.  Only a
        // dep-free return (Route R's own shape) reaches the element.
        if !def.return_adopts_fresh_store() {
            return None;
        }
        let buf_idx = def.hidden_return_buffer_attr()?;
        if def.attributes()[buf_idx].typedef.heap_def_nr() != Some(*td) {
            return None;
        }
        let Some(Value::Var(buf)) = args.get(buf_idx).map(Value::unspan) else {
            return None;
        };
        if !self.vars.is_caller_hidden_buf(*buf) || !self.record_is_fully_written_by_a_literal(*buf)
        {
            return None;
        }
        // The element is FRESH — `OpNewRecord` claimed it a statement earlier with every
        // handle zeroed — so a literal's write of a heap field lands as it would in a store
        // of its own: a text claims in the element's store, an inline record is written
        // field by field.  A VECTOR field keeps the copy, at any inline depth: built in the
        // element it is pushed into a quantised block, where the copy claims it at its
        // LENGTH, and a persisted file is dense only because everything in it arrived by
        // copy (measured: the from-scratch file of `tests/scripts/store_rebuild_b1.loft`
        // grew 37 256 → 46 744 bytes with vectors placed; @PLN123 B1/B3 are the guards).
        // A keyed or linked collection field and a struct-enum field keep the copy too:
        // their writes run group maintenance and variant tagging the fresh-element
        // argument does not cover.
        let placeable = self.record_fields_placeable(*td, 0);
        placeable.then(|| (*fn_nr, buf_idx, args.clone()))
    }

    /// Every field of record definition `td` is one a literal may write straight into a
    /// fresh element: a scalar, a text, or an inline record whose fields are (recursively)
    /// the same.  `depth` bounds the walk; a shape past it keeps the copy.
    fn record_fields_placeable(&self, td: u32, depth: u32) -> bool {
        if depth > 8 {
            return false;
        }
        self.data.def(td).attributes().iter().all(|a| {
            // `@FR-N-Shape` — every shape test peels the nullable marker.
            a.constant
                || matches!(a.typedef.base(), Type::Routine(_))
                || crate::data::is_scalar(&a.typedef)
                || matches!(a.typedef.base(), Type::Text(_))
                || match a.typedef.base() {
                    Type::Reference(sub, _) => {
                        self.data.def_type(*sub) == crate::data::DefType::Struct
                            && self.record_fields_placeable(*sub, depth + 1)
                    }
                    _ => false,
                }
        })
    }
}

/// `LOFT_NO_APPEND_SOURCE_DISARM=1` (STORE_RECORDS.md § The checks): a construction's work-ref
/// keeps naming the store an append's source-freeing copy released — the re-free the store
/// records must then report.
fn append_source_disarm_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_APPEND_SOURCE_DISARM").is_some())
}

/// The work-ref an inline construction block builds in and hands back as its tail
/// (`{#Object __ref_p2_N = …; …; __ref_p2_N}`), or `None` for any other value.
fn object_work_ref(v: &Value, vars: &crate::variables::Function) -> Option<u16> {
    let Value::Block(bl) = v.unspan() else {
        return None;
    };
    let Value::Var(w) = bl.operators.last()?.unspan() else {
        return None;
    };
    let n = vars.label(*w);
    (n.starts_with("__ref_") || n.starts_with("__rref_")).then_some(*w)
}
