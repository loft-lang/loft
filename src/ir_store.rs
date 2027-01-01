// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I63 — Store-resident IR (reader / handle / materializer)

//! @PLN11 arc B — native IR → store materializer (the write path).
//!
//! Walks a native [`crate::data::Value`] tree and writes it into store `Node`
//! records through the [`crate::data_store`] handle layer.  This is the
//! `ir_schema::data_to_json` walk with its JSON sink swapped for a
//! store-writer sink — exactly the convergence the plan describes
//! (`plans/11-data-as-store` § arc B).
//!
//! Coverage: every `Node` variant whose fields are scalars + `vector<Node>`
//! children + the inlined `Block` (30 of 32 variants).  The two that reach
//! into another struct or the `TypeT` half — `Span` (`Position`), `Keys`
//! (`vector<Key>`), `FnRef` (`vector<TypeT>`) — are
//! the next increment (they need the `TypeT`/sub-struct accessors).  A
//! `Box<Value>` single child maps to a one-element `vector<Node>` field
//! (finding 2's box-of-one); a `Vec<Value>` maps to the same field with N
//! elements — both materialize identically.

use crate::data::{
    Attribute, Block, Body, Data, DefType, Definition, ImpureCategory, LinkedFieldGroup,
    LinkedFieldKind, Purity, Type, Value,
};
use crate::data_store::{self as ds, RecVector, Record, Value as Node, ValuesVector};
use crate::database::{Field as SchemaField, Parts, Stores, Type as SchemaType};
use crate::keys::{Content, DbRef};
use crate::variables::{Function, VarSnapshot};

/// Materialize one native `Value` into a freshly-appended slot of `dst`
/// (a `vector<Node>`), recursing into any child vectors.
pub fn materialize_node(stores: &mut Stores, dst: ValuesVector, v: &Value) {
    let slot = dst.push(stores);
    write_into(stores, &slot, v);
}

/// Materialize one native `Type` into a freshly-appended slot of `dst`
/// (a `vector<TypeT>`), recursing into any child type vectors.
pub fn materialize_type(stores: &mut Stores, dst: RecVector, ty: &Type) {
    let slot = dst.push(stores);
    write_type(stores, &slot, ty);
}

/// Materialize every element of `items` into the `vector<Node>` `dst`.
fn push_all(stores: &mut Stores, dst: ValuesVector, items: &[Value]) {
    for it in items {
        materialize_node(stores, dst, it);
    }
}

/// Write a `Box<Type>` single child as a one-element `vector<TypeT>` at `off`
/// (box-of-one).
fn type_child(stores: &mut Stores, slot: &Record, off: u32, ty: &Type) {
    materialize_type(stores, slot.field_recvec(off, ds::TYPET_STRIDE), ty);
}

/// Write a `Box<Type>` that is a `TypeT`'s own child into the out-of-line field at `off`
/// (`@FR-L-OutOfLine`): a child record in the slot's store.
fn type_child_rec(stores: &mut Stores, slot: &Record, off: u32, ty: &Type) {
    let child = slot.new_child(stores, off, ds::TYPET_STRIDE);
    write_type(stores, &child, ty);
}

/// Write a `Box<Value>` that is a `Node`'s own child into the out-of-line field at `off`
/// (`@FR-L-OutOfLine`): a child record in the node's store.
fn node_child_rec(stores: &mut Stores, slot: &Node, off: u32, v: &Value) {
    let child = slot.new_child(stores, off);
    write_into(stores, &child, v);
}

/// Write a `Vec<Type>` as N elements of the `vector<TypeT>` at `off`.
fn type_list(stores: &mut Stores, slot: &Record, off: u32, tys: &[Type]) {
    let v = slot.field_recvec(off, ds::TYPET_STRIDE);
    for t in tys {
        materialize_type(stores, v, t);
    }
}

/// Write a `Vec<u16>` dep list as a `vector<integer>` at `off`.
fn dep_list(stores: &mut Stores, slot: &Record, off: u32, dep: &[u16]) {
    let v = slot.field_recvec(off, ds::INT_STRIDE);
    for d in dep {
        v.push(stores).set_field_int(stores, 0, i64::from(*d));
    }
}

/// Write a `Vec<(String, bool)>` key list as a `vector<SortKey>` at `off`.
fn sort_key_list(stores: &mut Stores, slot: &Record, off: u32, keys: &[(String, bool)]) {
    let v = slot.field_recvec(off, ds::SORTKEY_STRIDE);
    for (name, asc) in keys {
        let e = v.push(stores);
        e.set_field_str(stores, ds::SORTKEY_NAME, name);
        e.set_field_bool(stores, ds::SORTKEY_ASC, *asc);
    }
}

/// Write a `Vec<String>` name list as a `vector<NameRef>` at `off`.
fn name_list(stores: &mut Stores, slot: &Record, off: u32, names: &[String]) {
    let v = slot.field_recvec(off, ds::NAMEREF_STRIDE);
    for name in names {
        v.push(stores).set_field_str(stores, ds::NAMEREF_NAME, name);
    }
}

/// Write `ty` into the already-allocated `TypeT` record `slot` (zeroed).
#[expect(clippy::too_many_lines, reason = "inherited")]
fn write_type(stores: &mut Stores, slot: &Record, ty: &Type) {
    match ty {
        // @PLN25 — the `τ?` nullability marker persists as its own variant (a
        // box-of-one child, like RefVar) so a nullable type survives the store
        // round-trip and keeps its N-Store contract. The runtime LAYOUT is still
        // the base's sentinel storage (peeled at every layout site); only the codec
        // keeps the marker.
        Type::Optional(inner) => {
            slot.set_discriminant(stores, ds::TY_OPTIONAL);
            type_child_rec(stores, slot, ds::TYOPTIONAL_INNER, inner);
        }
        Type::Unknown(n) => {
            slot.set_discriminant(stores, ds::TY_UNKNOWN);
            slot.set_field_int(stores, ds::TYUNKNOWN_N, i64::from(*n));
        }
        Type::Null => slot.set_discriminant(stores, ds::TY_NULL),
        Type::Void => slot.set_discriminant(stores, ds::TY_VOID),
        Type::Never => slot.set_discriminant(stores, ds::TY_NEVER),
        Type::Integer(spec) => {
            slot.set_discriminant(stores, ds::TY_INTEGER);
            slot.set_field_int(stores, ds::TYINTEGER_MIN, i64::from(spec.min));
            slot.set_field_int(stores, ds::TYINTEGER_MAX, spec.max);
            slot.set_field_bool(stores, ds::TYINTEGER_NOT_NULL, spec.not_null);
            // Option<NonZeroU8> -> sentinel 0 = None.
            let fs = spec.forced_size.map_or(0, |n| i64::from(n.get()));
            slot.set_field_int(stores, ds::TYINTEGER_FORCED, fs);
        }
        Type::Boolean => slot.set_discriminant(stores, ds::TY_BOOLEAN),
        Type::Float => slot.set_discriminant(stores, ds::TY_FLOAT),
        Type::Single => slot.set_discriminant(stores, ds::TY_SINGLE),
        Type::Character => slot.set_discriminant(stores, ds::TY_CHARACTER),
        Type::Text(dep) => {
            slot.set_discriminant(stores, ds::TY_TEXT);
            dep_list(stores, slot, ds::TYTEXT_DEP, dep);
        }
        Type::Keys => slot.set_discriminant(stores, ds::TY_KEYS),
        Type::Enum(n, is_ref, dep) => {
            slot.set_discriminant(stores, ds::TY_ENUM);
            slot.set_field_int(stores, ds::TYENUM_N, i64::from(*n));
            slot.set_field_bool(stores, ds::TYENUM_IS_REF, *is_ref);
            dep_list(stores, slot, ds::TYENUM_DEP, dep);
        }
        Type::Reference(n, dep) => {
            slot.set_discriminant(stores, ds::TY_REFERENCE);
            slot.set_field_int(stores, ds::TYREF_N, i64::from(*n));
            dep_list(stores, slot, ds::TYREF_DEP, dep);
        }
        Type::RefVar(inner) => {
            slot.set_discriminant(stores, ds::TY_REF_VAR);
            type_child_rec(stores, slot, ds::TYREFVAR_INNER, inner);
        }
        Type::Vector(inner, dep) => {
            slot.set_discriminant(stores, ds::TY_VECTOR);
            type_child_rec(stores, slot, ds::TYVECTOR_INNER, inner);
            dep_list(stores, slot, ds::TYVECTOR_DEP, dep);
        }
        Type::Routine(n) => {
            slot.set_discriminant(stores, ds::TY_ROUTINE);
            slot.set_field_int(stores, ds::TYROUTINE_N, i64::from(*n));
        }
        Type::Iterator(step, inner, keeps) => {
            slot.set_discriminant(stores, ds::TY_ITERATOR);
            type_child_rec(stores, slot, ds::TYITER_STEP, step);
            type_child_rec(stores, slot, ds::TYITER_INNER, inner);
            slot.set_field_int(stores, ds::TYITER_KEEPS, i64::from(keeps.0));
        }
        Type::Sorted(n, keys, dep) => {
            slot.set_discriminant(stores, ds::TY_SORTED);
            slot.set_field_int(stores, ds::TYSORTED_N, i64::from(*n));
            sort_key_list(stores, slot, ds::TYSORTED_KEYS, keys);
            dep_list(stores, slot, ds::TYSORTED_DEP, dep);
        }
        Type::Index(n, keys, dep) => {
            slot.set_discriminant(stores, ds::TY_INDEX);
            slot.set_field_int(stores, ds::TYINDEX_N, i64::from(*n));
            sort_key_list(stores, slot, ds::TYINDEX_KEYS, keys);
            dep_list(stores, slot, ds::TYINDEX_DEP, dep);
        }
        Type::Trie(n, key, dep) => {
            slot.set_discriminant(stores, ds::TY_TRIE);
            slot.set_field_int(stores, ds::TYTRIE_N, i64::from(*n));
            slot.set_field_str(stores, ds::TYTRIE_KEY, key);
            dep_list(stores, slot, ds::TYTRIE_DEP, dep);
        }
        Type::Radix(n, names, dep) => {
            slot.set_discriminant(stores, ds::TY_RADIX);
            slot.set_field_int(stores, ds::TYRADIX_N, i64::from(*n));
            name_list(stores, slot, ds::TYRADIX_NAMES, names);
            dep_list(stores, slot, ds::TYRADIX_DEP, dep);
        }
        Type::Hash(n, names, dep) => {
            slot.set_discriminant(stores, ds::TY_HASH);
            slot.set_field_int(stores, ds::TYHASH_N, i64::from(*n));
            name_list(stores, slot, ds::TYHASH_NAMES, names);
            dep_list(stores, slot, ds::TYHASH_DEP, dep);
        }
        Type::Function(args, result, dep, consts) => {
            slot.set_discriminant(stores, ds::TY_FUNCTION);
            type_list(stores, slot, ds::TYFUNC_ARGS, args);
            type_child_rec(stores, slot, ds::TYFUNC_RESULT, result);
            dep_list(stores, slot, ds::TYFUNC_DEP, dep);
            slot.set_field_int(stores, ds::TYFUNC_CONSTS, consts.encode_i64());
        }
        Type::Rewritten(inner) => {
            slot.set_discriminant(stores, ds::TY_REWRITTEN);
            type_child_rec(stores, slot, ds::TYREWRITTEN_INNER, inner);
        }
        Type::Tuple(elems) => {
            slot.set_discriminant(stores, ds::TY_TUPLE);
            type_list(stores, slot, ds::TYTUPLE_ELEMS, elems);
        }
    }
}

/// Write a `Box<Value>`/`Value` single child as a one-element `vector<Node>` at
/// `off` of a non-`Node` `slot` (box-of-one).
fn node_child(stores: &mut Stores, slot: &Record, off: u32, v: &Value) {
    materialize_node(stores, slot.field_vec(off), v);
}

/// Write a native `Block` into `slot` under discriminant `disc` (`NdBlock` or
/// `NdLoop` — identical inlined-`Block` layout).  Fields are at the `Block`
/// base (`NDBLOCK_BLOCK`) plus their relative offsets.
fn write_block(stores: &mut Stores, slot: &Node, disc: u8, b: &Block) {
    // The block is a box-of-one sub-record now, so the write pushes it once and
    // fills it directly — the fields are its own, not the Node's plus a base.
    let rec = if disc == ds::DISC_LOOP {
        slot.write_loop(stores, b.name)
    } else {
        slot.write_block(stores, b.name)
    };
    push_all(stores, rec.field_vec(ds::BLOCK_OPERATORS), &b.operators);
    rec.set_field_int(stores, ds::BLOCK_SCOPE, i64::from(b.scope));
    rec.set_field_int(stores, ds::BLOCK_VAR_SIZE, i64::from(b.var_size));
    // result: single Type -> one-element vector<TypeT> (box-of-one).
    materialize_type(
        stores,
        rec.field_recvec(ds::BLOCK_RESULT, ds::TYPET_STRIDE),
        &b.result,
    );
}

/// Write one native `Attribute` into the already-allocated record `r`.
fn write_attribute(stores: &mut Stores, r: &Record, a: &Attribute) {
    r.set_field_str(stores, ds::ATTR_NAME, &a.name);
    type_child(stores, r, ds::ATTR_TYPEDEF, &a.typedef);
    r.set_field_bool(stores, ds::ATTR_MUTABLE, a.mutable);
    r.set_field_bool(stores, ds::ATTR_CONSTANT, a.constant);
    r.set_field_bool(stores, ds::ATTR_INIT, a.init);
    r.set_field_bool(stores, ds::ATTR_NULLABLE, a.nullable);
    r.set_field_bool(stores, ds::ATTR_PRIMARY, a.primary);
    r.set_field_bool(stores, ds::ATTR_HIDDEN, a.hidden);
    r.set_field_bool(stores, ds::ATTR_CONST_FIELD, a.const_field);
    r.set_field_bool(stores, ds::ATTR_VALUE_CONST, a.value_const);
    r.set_field_bool(stores, ds::ATTR_WORK_BUFFER, a.work_buffer);
    r.set_field_bool(stores, ds::ATTR_PUB_FIELD, a.pub_field);
    r.set_field_bool(stores, ds::ATTR_NAME_MADE, a.name_made);
    r.set_field_bool(stores, ds::ATTR_LEXEME, a.lexeme);
    node_child(stores, r, ds::ATTR_VALUE, &a.value);
    node_child(stores, r, ds::ATTR_CHECK, &a.check);
    node_child(stores, r, ds::ATTR_CHECK_MESSAGE, &a.check_message);
    r.set_field_int(stores, ds::ATTR_ALIAS_D_NR, i64::from(a.alias_d_nr));
    r.set_field_int(
        stores,
        ds::ATTR_ASSIGNED_LAMBDA_D_NR,
        i64::from(a.assigned_lambda_d_nr),
    );
    // @PLN86 F8b — the group#right member links, joined by spaces (tokens contain no
    // whitespace), so a warm-cached host type keeps its capability links.
    r.set_field_str(stores, ds::ATTR_LINKS, &a.links.join(" "));
    r.set_field_str(stores, ds::ATTR_FACT, &a.fact.encode()); // @PLN187
}

/// Materialize a `Vec<Attribute>` into the `vector<Attribute>` field at `off`
/// of the (non-`Node`) record `parent`.
pub fn materialize_attributes(stores: &mut Stores, parent: &Record, off: u32, attrs: &[Attribute]) {
    let v = parent.field_recvec(off, ds::ATTRIBUTE_STRIDE);
    for a in attrs {
        let r = v.push(stores);
        write_attribute(stores, &r, a);
    }
}

/// Write one native `LinkedFieldGroup` into the already-allocated record `r`.
/// `kind` stores the native `LinkedFieldKind` discriminant (`Tuple` 0).
fn write_field_group(stores: &mut Stores, r: &Record, g: &LinkedFieldGroup) {
    let kind = match g.kind {
        LinkedFieldKind::Tuple => 0,
    };
    r.set_field_int(stores, ds::LFG_KIND, kind);
    r.set_field_int(stores, ds::LFG_INSTANCE, i64::from(g.instance));
    dep_list(stores, r, ds::LFG_FIELD_INDICES, &g.field_indices);
    r.set_field_int(stores, ds::LFG_ALIGNMENT, i64::from(g.alignment));
    r.set_field_int(stores, ds::LFG_SIZE, i64::from(g.size));
}

/// Materialize a `Vec<LinkedFieldGroup>` into the `vector<LinkedFieldGroup>`
/// field at `off` of the (non-`Node`) record `parent`.
pub fn materialize_field_groups(
    stores: &mut Stores,
    parent: &Record,
    off: u32,
    groups: &[LinkedFieldGroup],
) {
    let v = parent.field_recvec(off, ds::LFG_STRIDE);
    for g in groups {
        let r = v.push(stores);
        write_field_group(stores, &r, g);
    }
}

/// Write a `Vec<u32>` int list as a `vector<integer>` at `off`.
fn int_list_u32(stores: &mut Stores, slot: &Record, off: u32, vals: &[u32]) {
    let v = slot.field_recvec(off, ds::INT_STRIDE);
    for n in vals {
        v.push(stores).set_field_int(stores, 0, i64::from(*n));
    }
}

/// `DefType` → its stored integer code (the native discriminant order).
fn def_type_code(t: &DefType) -> i64 {
    match t {
        DefType::Unknown => 0,
        DefType::Function => 1,
        DefType::Dynamic => 2,
        DefType::Enum => 3,
        DefType::EnumValue => 4,
        DefType::Struct => 5,
        DefType::Vector => 6,
        DefType::Type => 7,
        DefType::Constant => 8,
        DefType::Generic => 9,
        DefType::Interface => 10,
        DefType::TypeTemplate => 11,
    }
}

/// `Purity` → a lossless integer code: `Unknown` 0, `Pure` 1, `Impure(cat)`
/// `2 + cat` where `cat` is the `ImpureCategory` discriminant.
fn purity_code(p: Purity) -> i64 {
    match p {
        Purity::Unknown => 0,
        Purity::Pure => 1,
        Purity::Impure(c) => {
            2 + match c {
                ImpureCategory::HostIo => 0,
                ImpureCategory::Prng => 1,
                ImpureCategory::Io => 2,
                ImpureCategory::ParentWrite => 3,
                ImpureCategory::ParCall => 4,
            }
        }
    }
}

/// Write the eleven codegen-read fields of one `Variable` (a `VarSnapshot`) into
/// the already-allocated record `r`.
fn write_var_snapshot(stores: &mut Stores, r: &Record, v: &VarSnapshot) {
    r.set_field_str(stores, ds::VAR_NAME, v.name);
    type_child(stores, r, ds::VAR_TYPE_DEF, v.type_def);
    r.set_field_int(stores, ds::VAR_STACK_POS, i64::from(v.stack_pos));
    r.set_field_int(stores, ds::VAR_USES, i64::from(v.uses));
    r.set_field_bool(stores, ds::VAR_ARGUMENT, v.argument);
    r.set_field_bool(stores, ds::VAR_STACK_ALLOCATED, v.stack_allocated);
    r.set_field_bool(stores, ds::VAR_SKIP_FREE, v.skip_free);
    r.set_field_bool(stores, ds::VAR_CAPTURED, v.captured);
    r.set_field_bool(stores, ds::VAR_CALLER_HIDDEN_BUF, v.caller_hidden_buf);
    r.set_field_bool(stores, ds::VAR_VIEW_ELIDED, v.view_elided);
    r.set_field_bool(stores, ds::VAR_LAZY_BUFFER, v.lazy_buffer);
    r.set_field_bool(stores, ds::VAR_DEFERRED_FIRST_BIND, v.deferred_first_bind);
    r.set_field_bool(stores, ds::VAR_LINKED_NARROW, v.linked_narrow);
    r.set_field_bool(stores, ds::VAR_STORE_TEXT_LINK, v.store_text_link);
    r.set_field_bool(stores, ds::VAR_USER_NAMED, v.user_named);
    r.set_field_bool(stores, ds::VAR_USER_APPENDED, v.user_appended);
    r.set_field_bool(stores, ds::VAR_COPY_BOUND, v.copy_bound);
    r.set_field_bool(stores, ds::VAR_BUFFER_WITNESSED, v.buffer_witnessed);
    r.set_field_bool(stores, ds::VAR_VALUE_CONST, v.value_const);
    r.set_field_int(stores, ds::VAR_OWNER_WITNESS, i64::from(v.owner_witness));
    r.set_field_int(stores, ds::VAR_REBIND_ORIG, i64::from(v.rebind_orig));
    r.set_field_int(stores, ds::VAR_SCOPE, i64::from(v.scope));
}

/// Write a native `Function` inline into `parent` at `base`: `name` / `file`,
/// the `vector<Variable>` debug-symbol table, the `names` map (name → var_nr),
/// and the `inline_ref_vars` set — all via the `variables/mod.rs` snapshot seam.
/// `names` and `inline_refs` are stored (not reconstructible from the variable
/// list: `names` is pruned on scope exit, `inline_ref_vars` is compile-derived)
/// and are read back by codegen on the load path.
fn write_function(stores: &mut Stores, parent: &Record, base: u32, f: &Function) {
    parent.set_field_str(stores, base + ds::FN_NAME, &f.name);
    parent.set_field_str(stores, base + ds::FN_FILE, &f.file);
    let vars = parent.field_recvec(base + ds::FN_VARIABLES, ds::VARIABLE_STRIDE);
    for i in 0..f.snapshot_len() {
        let v = f.snapshot_var(i);
        let r = vars.push(stores);
        write_var_snapshot(stores, &r, &v);
        r.set_field_bool(stores, ds::VAR_ARM_CONSUMED, f.is_arm_consumed(i as u16));
        r.set_field_bool(stores, ds::VAR_WAS_LOOP_VAR, f.was_loop_var(i as u16));
        r.set_field_bool(stores, ds::VAR_PLACE_BUFFER, f.is_place_buffer(i as u16));
        r.set_field_bool(stores, ds::VAR_REF_HOME, f.is_ref_home(i as u16));
        r.set_field_bool(
            stores,
            ds::VAR_ITERATION_SOURCE,
            f.is_iteration_source(i as u16),
        );
        r.set_field_bool(stores, ds::VAR_WALK_SCRATCH, f.is_walk_scratch(i as u16));
        r.set_field_bool(stores, ds::VAR_AMP_LINK, f.is_amp_link(i as u16));
        r.set_field_bool(stores, ds::VAR_MATERIALISED, f.is_materialised(i as u16));
        r.set_field_bool(
            stores,
            ds::VAR_PLACE_ARGUMENT_LINK,
            f.is_place_argument_link(i as u16),
        );
        r.set_field_bool(
            stores,
            ds::VAR_PATTERN_CAPTURE,
            f.pattern_captures.contains(&(i as u16)),
        );
        r.set_field_bool(
            stores,
            ds::VAR_CONST_VIEW,
            f.const_views.contains(&(i as u16)),
        );
        r.set_field_bool(stores, ds::VAR_MADE, f.made(i as u16));
        r.set_field_bool(stores, ds::VAR_JOIN_MOVED, f.is_join_moved(i as u16));
        r.set_field_bool(
            stores,
            ds::VAR_AMP_CONTAINER_LINK,
            f.is_amp_container_link(i as u16),
        );
        r.set_field_bool(
            stores,
            ds::VAR_NULLABLE_BUFFER,
            f.is_nullable_text_buffer(i as u16),
        );
        let viewed = r.field_recvec(ds::VAR_VIEWED, ds::INT_STRIDE);
        for d in f.viewed_of(i as u16) {
            viewed.push(stores).set_field_int(stores, 0, i64::from(*d));
        }
        let owners = r.field_recvec(ds::VAR_JOIN_OWNERS, ds::INT_STRIDE);
        for d in f.join_owners(i as u16) {
            owners.push(stores).set_field_int(stores, 0, i64::from(*d));
        }
        let literals = r.field_recvec(ds::VAR_PLACE_LITERALS, ds::INT_STRIDE);
        for p in f.place_literals.get(&(i as u16)).into_iter().flatten() {
            let field = if p.field == crate::use_analysis::ANY_FIELD {
                -1
            } else {
                i64::from(p.field)
            };
            for n in [field, i64::from(p.depth), i64::from(p.row)] {
                literals.push(stores).set_field_int(stores, 0, n);
            }
        }
    }
    // names: name -> var_nr.  Store order is irrelevant — the reader collects
    // into a HashMap and the JSON oracle re-sorts on emit.
    let names = parent.field_recvec(base + ds::FN_NAMES, ds::NAMENR_STRIDE);
    for (name, nr, made) in f.snapshot_names() {
        let e = names.push(stores);
        e.set_field_int(stores, ds::NAMENR_NR, i64::from(nr));
        e.set_field_str(stores, ds::NAMENR_NAME, name);
        e.set_field_bool(stores, ds::NAMENR_MADE, made);
    }
    // inline_ref_vars: the compile-derived set, as a vector<integer>.
    let refs = parent.field_recvec(base + ds::FN_INLINE_REFS, ds::INT_STRIDE);
    for v in f.snapshot_inline_refs() {
        refs.push(stores).set_field_int(stores, 0, i64::from(v));
    }
}

/// Write one native `Definition` into the already-allocated record `r` (the
/// 23-field store subset — the same set the IR's JSON codec serialises).
fn write_definition(
    stores: &mut Stores,
    r: &Record,
    body: &Record,
    d: &Definition,
    d_body: &Body,
    width32: bool,
    value_struct: bool,
) {
    r.set_field_bool(stores, ds::DEF_WIDTH32, width32); // @PLN204
    r.set_field_bool(stores, ds::DEF_VALUE_STRUCT, value_struct); // @PLN91
    r.set_field_bool(stores, ds::DEF_CONST_LINKED, d.literal_const != u32::MAX); // @PLN91
    // @PLN91 `Function::ref_evacuations`, four integers each.
    let evs = r.field_recvec(ds::DEF_REF_EVACUATIONS, ds::INT_STRIDE);
    for e in d_body.variables.ref_evacuations() {
        for x in e {
            evs.push(stores).set_field_int(stores, 0, i64::from(*x));
        }
    }
    r.set_field_str(stores, ds::DEF_NAME, &d.name);
    r.set_field_int(stores, ds::DEF_SOURCE, i64::from(d.source));
    r.set_field_int(stores, ds::DEF_DEF_TYPE, def_type_code(&d.def_type));
    r.set_field_int(stores, ds::DEF_PARENT, i64::from(d.parent));
    // position (inlined): line / pos / file at DEF_POSITION + relative.
    r.set_field_int(
        stores,
        ds::DEF_POSITION + ds::POS_LINE,
        i64::from(d.position.line),
    );
    r.set_field_int(
        stores,
        ds::DEF_POSITION + ds::POS_POS,
        i64::from(d.position.pos),
    );
    r.set_field_str(
        stores,
        ds::DEF_POSITION + ds::POS_FILE,
        d.position.file.as_str(),
    );
    materialize_attributes(stores, r, ds::DEF_ATTRIBUTES, &d.attributes);
    node_child(stores, body, ds::BODY_CODE, &d_body.code);
    type_child(stores, r, ds::DEF_RETURNED, &d.returned);
    r.set_field_bool(stores, ds::DEF_RETURNED_NOT_NULL, d.returned_not_null);
    r.set_field_str(stores, ds::DEF_RUST, &d.rust);
    r.set_field_str(stores, ds::DEF_NATIVE, &d.native);
    r.set_field_str(stores, ds::DEF_CAP, &d.cap); // @PLN86
    r.set_field_str(stores, ds::DEF_C_SYMBOL, &d.c_symbol); // @PLN24
    r.set_field_str(stores, ds::DEF_C_SIG, &d.c_sig); // @PLN24
    r.set_field_str(stores, ds::DEF_SUPERSEDED, &d.superseded); // @PLN102 arc C
    r.set_field_int(stores, ds::DEF_OP_CODE, i64::from(d.op_code));
    r.set_field_int(stores, ds::DEF_KNOWN_TYPE, i64::from(d.known_type));
    r.set_field_int(
        stores,
        ds::DEF_NATIVE_ANSWER_TP,
        i64::from(d.native_answer_tp),
    ); // loft#2227
    write_function(stores, body, ds::BODY_VARIABLES, &d_body.variables);
    r.set_field_bool(stores, ds::DEF_PUB_VISIBLE, d.pub_visible);
    r.set_field_bool(stores, ds::DEF_NULL_SAFE, d.null_safe); // @PLN46 W2
    r.set_field_bool(stores, ds::DEF_BUILTIN, d.builtin); // @PLN165 arc E
    r.set_field_bool(stores, ds::DEF_OPERATOR_FORM, d.operator_form); // @PLN182
    r.set_field_bool(stores, ds::DEF_OP_HOT, d.op_priority == crate::data::OP_HOT);
    r.set_field_bool(
        stores,
        ds::DEF_OP_COLD,
        d.op_priority == crate::data::OP_COLD,
    );
    r.set_field_str(stores, ds::DEF_RETURNED_FACT, &d.returned_fact.encode()); // @PLN187
    r.set_field_str(stores, ds::DEF_NO_PREFILL, &d.no_prefill.encode()); // @FR-R-CompleteWrite
    r.set_field_bool(stores, ds::DEF_RETURNED_CONST, d.returned_const); // @FR-Const-Foreign
    r.set_field_bool(stores, ds::DEF_RETURNED_REF, d.returned_ref); // @FR-B-RefType-Return
    r.set_field_int(
        stores,
        ds::DEF_RETURNED_REF_PARAM,
        i64::from(d.returned_ref_param),
    );
    r.set_field_bool(stores, ds::DEF_TEST_MARK, d.test_mark); // @FR-F-Test
    r.set_field_bool(stores, ds::DEF_MADE, d.made); // C23-R7
    r.set_field_str(stores, ds::DEF_STORE_FACTS, &d.store_facts); // @PLN237
    r.set_field_int(stores, ds::DEF_CLOSURE_RECORD, i64::from(d.closure_record));
    name_list(stores, r, ds::DEF_MUTATED_CAPTURES, &d.mutated_captures);
    name_list(stores, r, ds::DEF_SCALARS_TO_BOX, &d.scalars_to_box);
    int_list_u32(stores, r, ds::DEF_BOUNDS, &d.bounds);
    // @PLN165 D2/D3 — a type template's variables; an instance's template (-1 = none) and
    // its arguments.
    int_list_u32(stores, r, ds::DEF_TYPE_PARAMS, &d.type_params);
    r.set_field_int(
        stores,
        ds::DEF_INSTANCE_OF,
        if d.instance_of == u32::MAX {
            -1
        } else {
            i64::from(d.instance_of)
        },
    );
    type_list(stores, r, ds::DEF_INSTANCE_ARGS, &d.instance_args);
    // forced_size: Option<u8> -> 0 = None.
    r.set_field_int(
        stores,
        ds::DEF_FORCED_SIZE,
        i64::from(d.forced_size.unwrap_or(0)),
    );
    r.set_field_int(stores, ds::DEF_PURITY, purity_code(d.purity));
    materialize_field_groups(stores, r, ds::DEF_FIELD_GROUPS, &d.field_groups);
    // synthetic: Option<&str> -> "" = None.
    r.set_field_str(stores, ds::DEF_SYNTHETIC, d.synthetic.unwrap_or(""));
}

/// Materialize a whole native `Data` into a fresh `Data` store record and
/// return its `DbRef` (the root).  Arc B's capstone entry point.
pub fn materialize_data(stores: &mut Stores, data: &Data) -> DbRef {
    let root = stores.database(ds::DATA_ROOT_WORDS);
    materialize_data_at(stores, root, data);
    root
}

/// Materialize a whole native `Data` into a caller-provided root `Data` record.
///
/// Same as [`materialize_data`] but writes into an already-claimed `root`
/// (16-word `Data` record) instead of allocating a fresh in-memory store —
/// e.g. a record claimed in a **file-backed** store (`Store::open`), so the
/// materialised IR lands directly on disk for the mmap load path (@PLN11 arc
/// D).  The whole IR (records, inline vectors, and interned strings) lives in
/// `root`'s store, so persisting/mmapping that one store captures everything.
///
/// `source`, `definitions` and the two import tables (`imports`, `use_names`)
/// are stored; every other index rebuilds from those on load.  Manifest-derived parse state (`native_lib_regs`,
/// the `wasm_bridge_*` tables) is NOT in the bundle — the whole-program cache
/// carries it on the side via the drift-manifest's `nlib`/`wbroute`/`wbpkg`/
/// `wbhostjs` lines and replays it in `startup_cache::warm_load_program` (#310,
/// #444).  Do not add it here: that would double-restore.
pub fn materialize_data_at(stores: &mut Stores, root: DbRef, data: &Data) {
    // Clear the root's Data fields (claim/database do not zero) so the
    // `definitions` vector header starts empty.
    stores
        .store_mut(&root)
        .zero_range(root.rec, root.pos, ds::DATA_STRIDE);
    let r = Record::new(root);
    r.set_field_int(stores, ds::DATA_SOURCE, i64::from(data.source));
    let defs = r.field_recvec(ds::DATA_DEFINITIONS, ds::DEFINITION_STRIDE);
    let bodies = r.field_recvec(ds::DATA_BODIES, ds::BODY_STRIDE);
    for (nr, d) in data.definitions.iter().enumerate() {
        let dr = defs.push(stores);
        let br = bodies.push(stores);
        write_definition(
            stores,
            &dr,
            &br,
            d,
            data.body(nr as u32),
            data.body_width32(nr as u32),
            data.is_value_struct(nr as u32),
        );
    }
    // The import tables: `rebuild_indices` reconstructs `def_names` under each
    // definition's OWN source and then REPLAYS these, so an image without them
    // loads with every `use lib::*` binding missing (loft#1359).
    let imports = r.field_recvec(ds::DATA_IMPORTS, ds::IMPORT_STRIDE);
    for imp in data.applied_imports() {
        let ir = imports.push(stores);
        ir.set_field_int(stores, ds::IMPORT_LIB_SOURCE, i64::from(imp.lib_source));
        ir.set_field_int(stores, ds::IMPORT_INTO_SOURCE, i64::from(imp.into_source));
        // A wildcard import stores an empty name; a selective one never has one.
        let (name, bind) = imp
            .name
            .as_ref()
            .map_or(("", ""), |(n, b)| (n.as_str(), b.as_str()));
        ir.set_field_str(stores, ds::IMPORT_NAME, name);
        ir.set_field_str(stores, ds::IMPORT_BIND, bind);
        ir.set_field_bool(stores, ds::IMPORT_PUBLIC, imp.public);
    }
    let uses = r.field_recvec(ds::DATA_USE_NAMES, ds::USENAME_STRIDE);
    for (name, source) in data.use_name_pairs() {
        let ur = uses.push(stores);
        ur.set_field_str(stores, ds::USENAME_NAME, &name);
        ur.set_field_int(stores, ds::USENAME_SOURCE, i64::from(source));
    }
    let labels = r.field_recvec(ds::DATA_SOURCE_LABELS, ds::USENAME_STRIDE);
    for (source, name) in data.source_label_pairs() {
        let lr = labels.push(stores);
        lr.set_field_str(stores, ds::USENAME_NAME, &name);
        lr.set_field_int(stores, ds::USENAME_SOURCE, i64::from(source));
    }
    // The type-variable placeholders and their bound keys: a parse that continues this
    // Data (the stdlib cache, a warm program) asks them which placeholder a `<T>` header
    // already names, and without them mints a second one.  Sorted, so the bundle's bytes
    // do not depend on a hash map's order.
    let tvbs = r.field_recvec(ds::DATA_TYPE_VAR_BOUNDS, ds::TVB_STRIDE);
    let mut pairs: Vec<(&u32, &String)> = data.type_var_bound_keys.iter().collect();
    pairs.sort();
    for (holder, bounds) in pairs {
        let tr = tvbs.push(stores);
        tr.set_field_int(stores, ds::TVB_HOLDER, i64::from(*holder));
        tr.set_field_str(stores, ds::TVB_BOUNDS, bounds);
    }
    let wrs = r.field_recvec(ds::DATA_WALK_REPLACED, ds::INT_STRIDE);
    let mut wr_entries: Vec<(u32, u16)> = data
        .walk_replaced
        .iter()
        .flat_map(|(d, ps)| ps.iter().map(move |p| (*d, *p)))
        .collect();
    wr_entries.sort_unstable();
    for (d, p) in wr_entries {
        wrs.push(stores).set_field_int(stores, 0, i64::from(d));
        wrs.push(stores).set_field_int(stores, 0, i64::from(p));
    }
    let answers = r.field_recvec(ds::DATA_ANSWERS_ELSEWHERE, ds::INT_STRIDE);
    let end = data.returns_elsewhere.keys().max().map_or(0, |d| d + 1);
    for d in 0..end {
        let packed = crate::headers::pack_answer(data, d);
        answers.push(stores).set_field_int(stores, 0, packed);
    }
    let params = r.field_recvec(ds::DATA_PARAMS_ELSEWHERE, ds::INT_STRIDE);
    for packed in crate::headers::pack_params(data) {
        params.push(stores).set_field_int(stores, 0, packed);
    }
    let facts = crate::headers::pack_facts(data);
    name_list(stores, &r, ds::DATA_FACTS_ELSEWHERE, &facts);
}

// ─── Database type schema materializer (D2a) ─────────────────────────────────

/// Materialize the database type schema (`Stores.types`) into the
/// `vector<DbType>` field at `off` of `parent` (@PLN11 arc D / D2a) so a
/// cache-loaded `Data`'s baked `known_type`s stay valid with no parse-time
/// `fill_all` rebuild.  `Type.parents` is a derived back-reference index
/// (rebuilt on load) and is **not** written.
pub fn materialize_schema(stores: &mut Stores, parent: &Record, off: u32, schema: &[SchemaType]) {
    let v = parent.field_recvec(off, ds::DBTYPE_STRIDE);
    for t in schema {
        let r = v.push(stores);
        write_db_type(stores, &r, t);
    }
}

/// Write one native `database::Type` into the already-allocated `DbType` record.
fn write_db_type(stores: &mut Stores, r: &Record, t: &SchemaType) {
    r.set_field_str(stores, ds::DBTYPE_NAME, &t.name);
    r.set_field_int(stores, ds::DBTYPE_SIZE, i64::from(t.size_bytes()));
    r.set_field_int(stores, ds::DBTYPE_ALIGN, i64::from(t.align_bytes()));
    r.set_field_bool(stores, ds::DBTYPE_COMPLEX, t.is_complex());
    r.set_field_bool(stores, ds::DBTYPE_LINKED, t.is_linked_flag());
    r.set_field_byte(stores, ds::DBTYPE_DEFAULT_TAG, t.default_tag);
    // parts: single Parts -> one-element vector<DbParts> (box-of-one).
    let pr = r
        .field_recvec(ds::DBTYPE_PARTS, ds::DBPARTS_STRIDE)
        .push(stores);
    write_db_parts(stores, &pr, &t.parts);
    // keys: vector<Key> (same record as the IR's NdKeys element).
    let kv = r.field_recvec(ds::DBTYPE_KEYS, ds::KEY_STRIDE);
    for k in &t.keys {
        let e = kv.push(stores);
        e.set_field_int(stores, ds::KEY_TYPE_NR, i64::from(k.type_nr));
        e.set_field_int(stores, ds::KEY_POSITION, i64::from(k.position));
        e.set_field_int(stores, ds::KEY_START, i64::from(k.start));
    }
    materialize_field_groups(stores, r, ds::DBTYPE_FIELD_GROUPS, &t.field_groups);
    let names: Vec<String> = t.functions.iter().map(|f| f.name.clone()).collect();
    name_list(stores, r, ds::DBTYPE_FUNCTION_NAMES, &names);
    let nrs = r.field_recvec(ds::DBTYPE_FUNCTION_NRS, ds::INT_STRIDE);
    for f in &t.functions {
        nrs.push(stores).set_field_int(stores, 0, i64::from(f.nr));
    }
}

/// Write one native `database::Parts` into the already-allocated `DbParts` record.
fn write_db_parts(stores: &mut Stores, r: &Record, parts: &Parts) {
    match parts {
        Parts::Base => r.set_discriminant(stores, ds::PT_BASE),
        Parts::Struct(fields) => {
            r.set_discriminant(stores, ds::PT_STRUCT);
            write_db_fields(stores, r, ds::PTSTRUCT_FIELDS, fields);
        }
        Parts::Enum(values) => {
            r.set_discriminant(stores, ds::PT_ENUM);
            let v = r.field_recvec(ds::PTENUM_VALUES, ds::ENUMPAIR_STRIDE);
            for (nr, name) in values {
                let e = v.push(stores);
                e.set_field_int(stores, ds::ENUMPAIR_NR, i64::from(*nr));
                e.set_field_str(stores, ds::ENUMPAIR_NAME, name);
            }
        }
        Parts::EnumValue(value, fields) => {
            r.set_discriminant(stores, ds::PT_ENUM_VALUE);
            r.set_field_int(stores, ds::PTENUMVALUE_VALUE, i64::from(*value));
            write_db_fields(stores, r, ds::PTENUMVALUE_FIELDS, fields);
        }
        Parts::Byte(start, nullable) => write_pt_num(stores, r, ds::PT_BYTE, *start, *nullable),
        Parts::Short(start, nullable) => write_pt_num(stores, r, ds::PT_SHORT, *start, *nullable),
        Parts::Int(start, nullable) => write_pt_num(stores, r, ds::PT_INT, *start, *nullable),
        Parts::IntRaw(start, nullable) => {
            write_pt_num(stores, r, ds::PT_INT_RAW, *start, *nullable);
        }
        Parts::ShortRaw(start, nullable) => {
            write_pt_num(stores, r, ds::PT_SHORT_RAW, *start, *nullable);
        }
        Parts::Vector(c) => write_pt_content(stores, r, ds::PT_VECTOR, *c),
        Parts::Array(c) => write_pt_content(stores, r, ds::PT_ARRAY, *c),
        Parts::Sorted(c, keys) => {
            r.set_discriminant(stores, ds::PT_SORTED);
            r.set_field_int(stores, ds::PTCONTENT, i64::from(*c));
            write_key_fields(stores, r, ds::PTKEYS, keys);
        }
        Parts::Ordered(c, keys) => {
            r.set_discriminant(stores, ds::PT_ORDERED);
            r.set_field_int(stores, ds::PTCONTENT, i64::from(*c));
            write_key_fields(stores, r, ds::PTKEYS, keys);
        }
        Parts::Hash(c, fields) => {
            r.set_discriminant(stores, ds::PT_HASH);
            r.set_field_int(stores, ds::PTCONTENT, i64::from(*c));
            dep_list(stores, r, ds::PTFIELDS, fields);
        }
        Parts::Index(c, keys) => {
            r.set_discriminant(stores, ds::PT_INDEX);
            r.set_field_int(stores, ds::PTCONTENT, i64::from(*c));
            write_key_fields(stores, r, ds::PTKEYS, keys);
        }
        // The IR codec needs its own `PT_TRIE` discriminant — a SCHEMA change
        // (`data_store.rs` pins each id and `ir_schema_roundtrip` guards the drift).
        // Deferred to step 3 for the same reason as the descriptor: it should land with
        // a test that can construct a trie.
        Parts::Trie(c, key) => {
            r.set_discriminant(stores, ds::PT_TRIE);
            r.set_field_int(stores, ds::PTCONTENT, i64::from(*c));
            r.set_field_int(stores, ds::PTTRIE_KEY, i64::from(*key));
        }
        Parts::Radix(c, fields) => {
            r.set_discriminant(stores, ds::PT_RADIX);
            r.set_field_int(stores, ds::PTCONTENT, i64::from(*c));
            dep_list(stores, r, ds::PTFIELDS, fields);
        }
        Parts::DbRef => r.set_discriminant(stores, ds::PT_DB_REF),
        Parts::ChildRec(c) => write_pt_content(stores, r, ds::PT_CHILD_REC, *c),
    }
}

/// A narrow-integer `Parts` variant (`Byte`/`Short`/`Int`/`ShortRaw`): `(i32, bool)`.
fn write_pt_num(stores: &mut Stores, r: &Record, disc: u8, start: i32, nullable: bool) {
    r.set_discriminant(stores, disc);
    r.set_field_int(stores, ds::PTNUM_START, i64::from(start));
    r.set_field_bool(stores, ds::PTNUM_NULLABLE, nullable);
}

/// A content-only `Parts` variant (`Vector`/`Array`/`ChildRec`): one `u16` type-nr.
fn write_pt_content(stores: &mut Stores, r: &Record, disc: u8, content: u16) {
    r.set_discriminant(stores, disc);
    r.set_field_int(stores, ds::PTCONTENT, i64::from(content));
}

/// Write a `Vec<Field>` into the `vector<DbField>` at `off` of record `parent`.
fn write_db_fields(stores: &mut Stores, parent: &Record, off: u32, fields: &[SchemaField]) {
    let v = parent.field_recvec(off, ds::DBFIELD_STRIDE);
    for f in fields {
        let r = v.push(stores);
        r.set_field_str(stores, ds::DBFIELD_NAME, &f.name);
        r.set_field_int(stores, ds::DBFIELD_CONTENT, i64::from(f.content));
        r.set_field_int(stores, ds::DBFIELD_POSITION, i64::from(f.position));
        // @PLN127 arc D — carried through the round trip, or a schema read back
        // from a store would answer "not nullable" for every field.
        r.set_field_bool(stores, ds::DBFIELD_NULLABLE, f.nullable);
        r.set_field_byte(stores, ds::DBFIELD_ELEM_NULL, f.elem_null);
        r.set_field_bool(stores, ds::DBFIELD_COMPUTED, f.computed);
        // @C91 — the known type a stored `reference<T>` field names (`u16::MAX` for none).
        r.set_field_int(stores, ds::DBFIELD_TARGET, i64::from(f.target));
        // default: single Content -> one-element vector<DbContent> (box-of-one).
        let dr = r
            .field_recvec(ds::DBFIELD_DEFAULT, ds::DBCONTENT_STRIDE)
            .push(stores);
        write_db_content(
            stores,
            &dr,
            &crate::database::Field::default_to_wire(f.default.as_ref()),
        );
        dep_list(stores, &r, ds::DBFIELD_OTHER_INDEXES, f.other_indexes());
        // Its three numbers, or an empty list: most fields have no range of their own.
        let range = r.field_recvec(ds::DBFIELD_RANGE, ds::INT_STRIDE);
        for n in f.range.iter().flat_map(|r| [r.low, r.high, r.absent]) {
            range.push(stores).set_field_int(stores, 0, n);
        }
    }
}

/// Write one native `keys::Content` into the already-allocated `DbContent` record.
fn write_db_content(stores: &mut Stores, r: &Record, c: &Content) {
    match c {
        Content::Long(n) => {
            r.set_discriminant(stores, ds::DC_LONG);
            r.set_field_int(stores, ds::DCLONG_V, *n);
        }
        Content::Float(f) => {
            r.set_discriminant(stores, ds::DC_FLOAT);
            r.set_field_float(stores, ds::DCFLOAT_V, *f);
        }
        Content::Single(f) => {
            r.set_discriminant(stores, ds::DC_SINGLE);
            r.set_field_single(stores, ds::DCSINGLE_V, *f);
        }
        Content::Str(s) => {
            r.set_discriminant(stores, ds::DC_STR);
            r.set_field_str(stores, ds::DCSTR_V, s.str());
        }
    }
}

/// Write a `Vec<(u16, bool)>` key list into the `vector<KeyField>` at `off`.
fn write_key_fields(stores: &mut Stores, parent: &Record, off: u32, keys: &[(u16, bool)]) {
    let v = parent.field_recvec(off, ds::KEYFIELD_STRIDE);
    for (nr, asc) in keys {
        let e = v.push(stores);
        e.set_field_int(stores, ds::KEYFIELD_NR, i64::from(*nr));
        e.set_field_bool(stores, ds::KEYFIELD_ASC, *asc);
    }
}

/// Serialize `data` to a file-backed IR store at `path` (@PLN11 arc D).
///
/// Materializes the whole `Data` into a fresh file-backed store (`Store::try_open`),
/// with the root claimed as record [`ds::IR_ROOT_REC`] so [`crate::ir_read::open_data`]
/// can find it with no sidecar.  Dropping the store unmaps + flushes it to disk.
/// The file is removed first so the root lands at the well-known first record.
///
/// # Errors
/// Propagates a file-remove error other than "not found", and the error for a path
/// that cannot be created, opened or sized.
///
/// # Panics
/// If the materialized root does not land at [`ds::IR_ROOT_REC`] (would mean the
/// store was not fresh) — a guard so `open_data` never reads from the wrong record.
#[cfg(feature = "mmap")]
pub fn save_data(data: &Data, path: &str) -> std::io::Result<()> {
    match crate::file_access::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let fstore = crate::store::Store::try_open(path)?;
    let mut stores = Stores::new();
    let nr = stores.adopt_store(fstore);
    let rec = stores.allocations[nr as usize].claim(ds::DATA_ROOT_WORDS);
    assert_eq!(
        rec,
        ds::IR_ROOT_REC,
        "IR store root must be the first record of a fresh store"
    );
    let root = DbRef {
        store_nr: nr,
        rec,
        pos: ds::IR_ROOT_POS,
    };
    materialize_data_at(&mut stores, root, data);
    // Drop `stores` → the file-backed Store is unmapped and flushed to `path`.
    drop(stores);
    Ok(())
}

/// Materialize a whole **bundle** — the IR `data` plus its database type
/// `schema` (`Stores.types`) — into a caller-provided `Bundle` root record
/// (@PLN11 D2a step 4).  `Data` is inlined at `BUNDLE_DATA` (offset 0, so the
/// `Data` writer's offsets land correctly); the schema vector goes at
/// `BUNDLE_TYPES`.  The whole root is zeroed HERE: `materialize_data_at` clears
/// only its own `DATA_STRIDE` bytes, and the schema vector's header sits past
/// them, so an uncleared header is a junk record id on the first push.
pub fn materialize_bundle(
    stores: &mut Stores,
    root: DbRef,
    data: &Data,
    schema: &[SchemaType],
    cwd: bool,
    facts: &BundleFacts,
) {
    stores
        .store_mut(&root)
        .zero_range(root.rec, root.pos, ds::BUNDLE_STRIDE);
    let data_root = DbRef {
        pos: root.pos + ds::BUNDLE_DATA,
        ..root
    };
    materialize_data_at(stores, data_root, data);
    materialize_schema(stores, &Record::new(root), ds::BUNDLE_TYPES, schema);
    Record::new(root).set_field_bool(stores, ds::BUNDLE_CWD, cwd);
    Record::new(root).set_field_bool(stores, ds::BUNDLE_OPEN_WORLD, data.open_world);
    Record::new(root).set_field_bool(stores, ds::BUNDLE_PER_FILE, data.per_file);
    Record::new(root).set_field_bool(stores, ds::BUNDLE_SCOPED, data.scoped);
    materialize_call_facts(stores, root, data);
    // @PLN91 strand 12 — the program's C libraries, which the loft-written C writer reads for
    // a `#c` binding; a shim's sources travel one path per line.
    let libs = Record::new(root).field_recvec(ds::BUNDLE_C_LIBRARIES, ds::IMAGECLIB_STRIDE);
    for (i, c) in data.c_libraries.iter().enumerate() {
        let r = libs.push(stores);
        r.set_field_str(stores, ds::IMAGECLIB_NAME, &c.name);
        r.set_field_str(stores, ds::IMAGECLIB_PKG_DIR, &c.pkg_dir);
        r.set_field_str(stores, ds::IMAGECLIB_SHIM, &c.shim.join("\n"));
        r.set_field_bool(stores, ds::IMAGECLIB_OPTIONAL, c.optional);
        if let Some(f) = facts.clibs.get(i) {
            for (off, v) in [
                (ds::IMAGECLIB_SHIPPED, &f.shipped),
                (ds::IMAGECLIB_LINKS, &f.links),
                (ds::IMAGECLIB_BOUND, &f.bound),
                (ds::IMAGECLIB_ARCHIVE, &f.archive),
                (ds::IMAGECLIB_VARIANTS, &f.variants),
                (ds::IMAGECLIB_PACKAGE, &f.package),
                (ds::IMAGECLIB_VERSION, &f.version),
                (ds::IMAGECLIB_EXPORT_DYNAMIC, &f.export_dynamic),
            ] {
                r.set_field_str(stores, off, v);
            }
        }
    }
    // The persisted roots' layout facts, their converters' descriptions and the release names
    // (the loft-written C writer's `sidecar_table` and `upgrade_table`).
    let slot = |field: u32| DbRef {
        store_nr: root.store_nr,
        rec: root.rec,
        pos: root.pos + field,
    };
    materialize_run_sidecars(
        stores,
        &Record::new(root),
        &slot(ds::BUNDLE_SIDECARS),
        ds::BUNDLE_SIDECARS,
        &facts.sidecars,
    );
    materialize_upgrades(stores, root, ds::BUNDLE_UPGRADES, &facts.upgrades);
    let uts = Record::new(root).field_recvec(ds::BUNDLE_UPGRADE_TYPES, 8);
    for &t in &facts.upgrade_types {
        uts.push(stores).set_field_int(stores, 0, i64::from(t));
    }
    let rec = Record::new(root);
    rec.set_field_str(stores, ds::BUNDLE_OLDEST, &facts.oldest);
    rec.set_field_str(stores, ds::BUNDLE_BRIDGE, &facts.bridge);
    rec.set_field_str(stores, ds::BUNDLE_VERSION, &facts.version);
    let host = &facts.host;
    rec.set_field_str(stores, ds::BUNDLE_REFLECT, &host.reflect);
    rec.set_field_str(stores, ds::BUNDLE_TLS_LINES, &host.tls_lines);
    rec.set_field_str(stores, ds::BUNDLE_LAZY_REFUSAL, &host.lazy_refusal);
    let plans = rec.field_recvec(ds::BUNDLE_SQL_PLANS, ds::IMAGESQLPLAN_STRIDE);
    for p in &host.sql_plans {
        let r = plans.push(stores);
        r.set_field_int(stores, ds::IMAGESQLPLAN_TP, i64::from(p.tp));
        r.set_field_str(stores, ds::IMAGESQLPLAN_TEXT, &p.text);
        r.set_field_int(stores, ds::IMAGESQLPLAN_PARAMS, p.params as i64);
        r.set_field_str(
            stores,
            ds::IMAGESQLPLAN_FILTER,
            p.filter.as_deref().unwrap_or(""),
        );
        let (range, range_params) = p.range.as_ref().map_or(("", 0), |(t, n)| (t.as_str(), *n));
        r.set_field_str(stores, ds::IMAGESQLPLAN_RANGE, range);
        r.set_field_int(stores, ds::IMAGESQLPLAN_RANGE_PARAMS, range_params as i64);
        let cols = r.field_recvec(ds::IMAGESQLPLAN_COLUMNS, ds::IMAGESQLCOL_STRIDE);
        for (column, field) in &p.columns {
            let c = cols.push(stores);
            c.set_field_str(stores, ds::IMAGESQLCOL_COLUMN, column);
            c.set_field_int(stores, ds::IMAGESQLCOL_FIELD, *field as i64);
        }
    }
    let drivers = rec.field_recvec(ds::BUNDLE_LAZY_DRIVERS, ds::IMAGELAZYDRIVER_STRIDE);
    for (element, d) in &host.lazy_drivers {
        let r = drivers.push(stores);
        r.set_field_str(stores, ds::IMAGELAZYDRIVER_ELEMENT, element);
        r.set_field_int(stores, ds::IMAGELAZYDRIVER_D, i64::from(*d));
    }
    let consts = rec.field_recvec(ds::BUNDLE_CONSTS, ds::IMAGECONST_STRIDE);
    for (d, n, words) in &host.consts {
        let r = consts.push(stores);
        r.set_field_int(stores, ds::IMAGECONST_D, i64::from(*d));
        r.set_field_int(stores, ds::IMAGECONST_N, i64::from(*n));
        r.set_field_str(stores, ds::IMAGECONST_WORDS, words);
    }
}

/// The facts a C unit of one file needs about functions it does not hold: which callees it copies,
/// what the functions placed from headers call,
/// the sources of its package, and the return class of each function.
fn materialize_call_facts(stores: &mut Stores, root: DbRef, data: &Data) {
    if data.per_file {
        let mut callees: Vec<u32> = data.copied_callees.iter().copied().collect();
        callees.sort_unstable();
        let sources: std::collections::BTreeSet<u16> = data
            .definitions
            .iter()
            .filter(|def| data.file_shares_package(def.position.file.as_str()))
            .map(|def| def.source)
            .collect();
        let mut placed: Vec<_> = crate::headers::placed_calls(data).into_iter().collect();
        placed.sort_by_key(|&(d, _)| d);
        let calls: Vec<i64> = placed
            .into_iter()
            .flat_map(|(d, to)| {
                to.into_iter()
                    .map(move |c| (i64::from(d) << 32) + i64::from(c))
            })
            .collect();
        let lists: [(u32, Vec<i64>); 3] = [
            (ds::BUNDLE_CALLS_ELSEWHERE, calls),
            (
                ds::BUNDLE_COPIED_CALLEES,
                callees.into_iter().map(i64::from).collect(),
            ),
            (
                ds::BUNDLE_PACKAGE_SOURCES,
                sources.into_iter().map(i64::from).collect(),
            ),
        ];
        for (at, values) in lists {
            let list = Record::new(root).field_recvec(at, ds::INT_STRIDE);
            for v in values {
                list.push(stores).set_field_int(stores, 0, v);
            }
        }
    }
    for (at, classes) in [
        (ds::BUNDLE_RETURN_CLASSES, &data.settled_classes),
        (ds::BUNDLE_PARSED_CLASSES, &data.pinned_classes),
    ] {
        let Some(&top) = classes.keys().max() else {
            continue;
        };
        let list = Record::new(root).field_recvec(at, ds::INT_STRIDE);
        for d in 0..=top {
            let held = classes
                .get(&d)
                .map_or(0, |&(kind, base)| 1 + i64::from(kind) + 4 * i64::from(base));
            list.push(stores).set_field_int(stores, 0, held);
        }
    }
    let admitted = Record::new(root).field_recvec(ds::BUNDLE_TAIL_SELF_ADMITTED, ds::INT_STRIDE);
    let mut admitted_defs: Vec<u32> = data.tail_self_admitted.iter().copied().collect();
    admitted_defs.sort_unstable();
    for d in admitted_defs {
        admitted.push(stores).set_field_int(stores, 0, i64::from(d));
    }
}

/// What the host resolved for the loft-written C writer beside the IR (@PLN91 strand 12): the
/// file system's and the toolchain's answers about the C libraries, and the layout facts of the
/// persisted roots that `schema_sidecar` and `Stores::release` answer for the Rust writer.
#[derive(Clone, Debug, Default)]
pub struct BundleFacts {
    /// One entry per `data.c_libraries`.
    pub clibs: Vec<CLibFacts>,
    /// Every root type a store is persisted, loaded or verified as ([`run_image_sidecars`]).
    pub sidecars: Vec<RunSidecarShape>,
    /// Each of those roots' converter description (`Cx::upgrade_table`).
    pub upgrades: Vec<UpgradeShape>,
    /// The `upgrade` routines' types, (item, old, version) triples.
    pub upgrade_types: Vec<u16>,
    pub oldest: String,
    pub bridge: String,
    pub version: String,
    /// What the host answers by running the interpreter or the toolchain (`c::host_facts`).
    pub host: HostFacts,
}

/// The answers [`BundleFacts::host`] carries: the reflection table, the TLS lines, the lazy
/// collections' SQL plans and the lazy drivers (each element's name and definition), or why
/// the drivers were refused.  Empty where the program does not reach what asks for it.
#[derive(Clone, Debug, Default)]
pub struct HostFacts {
    pub reflect: String,
    pub tls_lines: String,
    pub sql_plans: Vec<SqlPlanShape>,
    pub lazy_drivers: Vec<(String, u32)>,
    pub lazy_refusal: String,
    /// Each built constant's store (`c::const_facts`): definition, word count, words.
    pub consts: Vec<(u32, u32, String)>,
}

/// One keyed collection's SQL plan (`ImageSqlPlan`): the equality select, its parameter count
/// and columns (name, element field), the filter form, and the range form with its parameter
/// count.
#[derive(Clone, Debug, Default)]
pub struct SqlPlanShape {
    pub tp: u16,
    pub text: String,
    pub params: usize,
    pub columns: Vec<(String, usize)>,
    pub filter: Option<String>,
    pub range: Option<(String, usize)>,
}

/// A converting load's description of root `tp`: the layout of the root and every `upgrade`
/// routine's `old` as its dump and facts, and its type numbers by name.
#[derive(Clone, Debug, Default)]
pub struct UpgradeShape {
    pub tp: u16,
    pub desc: String,
    pub names: Vec<String>,
    pub ids: Vec<u16>,
}

/// Each of the persisted roots `sidecars` with the program's own description of it, which a load
/// of a store of another layout converts by; the `old` structs of its `upgrade` routines with it.
fn upgrade_shapes(
    data: &Data,
    program: &Stores,
    sidecars: &[RunSidecarShape],
) -> Vec<UpgradeShape> {
    let routines = crate::parser::Parser::upgrade_routines(data);
    sidecars
        .iter()
        .map(|c| {
            let mut roots = vec![c.tp];
            roots.extend(routines.values().map(|r| r.old));
            let desc = program.layout_descriptor(&roots);
            UpgradeShape {
                tp: c.tp,
                desc: format!("{}--facts--\n{}", desc.render_dump(), desc.render_facts()),
                names: desc.names.values().cloned().collect(),
                ids: desc.names.keys().copied().collect(),
            }
        })
        .collect()
}

/// [`BundleFacts`] for `data` laid out in `program`, with the C libraries' facts `clibs` and
/// the host's `host` — both resolved by the C layer above this one (`c::c_library_facts`,
/// `c::host_facts`), which the caller asks.
#[must_use]
pub fn bundle_facts(
    data: &Data,
    program: &Stores,
    clibs: Vec<CLibFacts>,
    host: HostFacts,
) -> BundleFacts {
    let sidecars = run_image_sidecars(data, program);
    let routines = crate::parser::Parser::upgrade_routines(data);
    let mut upgrade_types = Vec::new();
    for (item, r) in &routines {
        upgrade_types.extend([*item, r.old, r.version]);
    }
    let upgrades = upgrade_shapes(data, program, &sidecars);
    let release = program.release();
    BundleFacts {
        clibs,
        sidecars,
        upgrades,
        upgrade_types,
        oldest: release.oldest.clone(),
        bridge: release.bridge.clone(),
        version: release.version.clone(),
        host,
    }
}

/// What the host resolved about one of the program's C libraries for the loft-written C
/// writer (`ImageCLib`'s resolved fields, `c::c_library_facts`): the file system and the
/// toolchain answer these, not the IR.  Lists are one entry per line.
#[derive(Clone, Debug, Default)]
pub struct CLibFacts {
    pub shipped: String,
    pub links: String,
    pub bound: String,
    pub archive: String,
    pub variants: String,
    pub package: String,
    pub version: String,
    pub export_dynamic: String,
}

/// Serialize a bundle (`data` + database type `schema`) to a file-backed store
/// at `path` (@PLN11 D2a step 4) — the cacheable artifact a warm startup loads
/// via [`crate::ir_read::open_bundle`].  Same fresh-store / well-known-root
/// discipline as [`save_data`].
///
/// Written **atomically** (@PLN11 arc E): materialized into a `<path>.<pid>.tmp`
/// file-backed store, then `rename`d onto `path`, so a process killed mid-write
/// can never leave a half-written bundle at `path` for the next run to load.
///
/// Like every store image, the bundle carries a `.dschema` sidecar recording the
/// layout of its root type, the IR's `Bundle` (`@FR-L-Sound`).  So a loft program
/// can `store_load` it through the same types, declared in `selfhost/src/ir.loft`,
/// and is checked against the layout the records were written with.  The image and
/// its sidecar are one write (`@FR-S-Pair`): both are staged first, then both
/// renamed into place.
///
/// # Errors
/// Propagates a file-remove, sidecar-write or `rename` error, and the error for a temp
/// path that cannot be created, opened or sized (a read-only cache directory).
///
/// # Panics
/// If the materialized root does not land at [`ds::IR_ROOT_REC`].
#[cfg(feature = "mmap")]
pub fn save_bundle(data: &Data, program: &Stores, path: &str) -> std::io::Result<()> {
    save_bundle_with(data, program, path, &BundleFacts::default())
}

/// [`save_bundle`] with what the host resolved about the program's C libraries, one entry per
/// `data.c_libraries` (the image the loft-written C writer reads).
///
/// # Errors
/// As [`save_bundle`].
///
/// # Panics
/// As [`save_bundle`].
#[cfg(feature = "mmap")]
pub fn save_bundle_with(
    data: &Data,
    program: &Stores,
    path: &str,
    facts: &BundleFacts,
) -> std::io::Result<()> {
    save_bundle_identified(data, program, path, facts).map(|_| ())
}

/// [`save_bundle_with`], answering the IDENTITY of the image it published
/// ([`crate::cache::file_identity`]), read off its own temp file before the rename: a sibling
/// writer renaming its image into the same path between this rename and a later look would
/// otherwise lend this writer ITS identity.  The program cache's manifest records it, so it
/// validates only this image (`@FR-S-Pair`, loft#2532).
///
/// # Errors
/// As [`save_bundle`], and an image whose identity cannot be read.
///
/// # Panics
/// As [`save_bundle`].
#[cfg(feature = "mmap")]
pub fn save_bundle_identified(
    data: &Data,
    program: &Stores,
    path: &str,
    facts: &BundleFacts,
) -> std::io::Result<String> {
    let tmp = format!("{path}.{}.tmp", crate::file_access::scratch_tag());
    match crate::file_access::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let slot = {
        let fstore = crate::store::Store::try_open(&tmp)?;
        let mut stores = Stores::new();
        let nr = stores.adopt_store(fstore);
        let rec = stores.allocations[nr as usize].claim(ds::BUNDLE_ROOT_WORDS);
        assert_eq!(
            rec,
            ds::IR_ROOT_REC,
            "bundle root must be the first record of a fresh store"
        );
        let root = DbRef {
            store_nr: nr,
            rec,
            pos: ds::IR_ROOT_POS,
        };
        materialize_bundle(
            &mut stores,
            root,
            data,
            &program.types,
            !program.program_relative,
            facts,
        );
        // Leaving the block drops `stores`: the file-backed Store unmaps and flushes
        // `tmp` fully before the atomic rename publishes it at `path`.
        nr
    };
    // The identity comes from the IR schema alone, registered in a `Stores` of its own,
    // so computing it cannot change a byte of the image.  The slot is the writer's
    // (`@FR-L-Ref-Slot`); the bundle holds no reference that names it.
    let mut ir = Stores::new();
    let ids = crate::ir_schema_gen::register_ir_schema(&mut ir);
    let identity = crate::schema_sidecar::LayoutIdentity::of_store(&ir, slot, ids.bundle);
    let staged = match identity.stage_beside(std::path::Path::new(path)) {
        Ok(staged) => staged,
        Err(e) => {
            let _ = crate::file_access::remove_file(&tmp);
            return Err(e);
        }
    };
    let Some(identity_of_image) = crate::cache::file_identity(std::path::Path::new(&tmp)) else {
        let _ = crate::file_access::remove_file(&tmp);
        return Err(std::io::Error::other(
            "the written image cannot be read back",
        ));
    };
    crate::file_access::rename(&tmp, path)?;
    crate::file_access::rename(
        &staged,
        crate::schema_sidecar::dschema_path(std::path::Path::new(path)),
    )?;
    Ok(identity_of_image)
}

/// Each persisted root's description for a converting load, written into the field at `off`: a
/// bundle's for the C writer, a run image's for the runner.
fn materialize_upgrades(stores: &mut Stores, root: DbRef, off: u32, upgrades: &[UpgradeShape]) {
    let ups = Record::new(root).field_recvec(off, ds::IMAGEUPGRADE_STRIDE);
    for u in upgrades {
        let r = ups.push(stores);
        r.set_field_int(stores, ds::IMAGEUPGRADE_TP, i64::from(u.tp));
        r.set_field_str(stores, ds::IMAGEUPGRADE_DESC, &u.desc);
        let names = r.field_recvec(ds::IMAGEUPGRADE_NAMES, 4);
        for n in &u.names {
            names.push(stores).set_field_str(stores, 0, n);
        }
        let ids = r.field_recvec(ds::IMAGEUPGRADE_IDS, 8);
        for &id in &u.ids {
            ids.push(stores).set_field_int(stores, 0, i64::from(id));
        }
    }
}

/// The RUN image (the run-image handoff under doc/claude/plans/91-self-host/): the
/// bytecode the Rust writer produced (`compile::byte_code`), stored as it was written so the
/// loft runner executes it in place — no IR, no lowering on the run path.
///
/// Written into `root` (a zeroed `RunImage` record, `selfhost/src/ir.loft`): the program's and
/// the standard library's code as ONE byte vector (a call's operand is an absolute position in
/// it), each definition's start in it (`starts`, see [`run_image_starts`]), the natives by the
/// index `OpStaticCall` carries (`State::library_names`; an index nothing names stays an empty
/// text), the type schema of the program's stores, the entry definition and whether the
/// program declared `#cwd`.  Every vector is reserved at its exact length first
/// (`@FR-Col-Capacity`): grown by doubling, each would carry up to twice its content.
#[cfg(feature = "mmap")]
#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "the run image's parts, each from its own owner, written one after the other"
)]
fn materialize_run_image(
    stores: &mut Stores,
    root: DbRef,
    code: &[u8],
    starts: &[u32],
    ops: &(Vec<String>, Vec<String>),
    consts: &[RunConstBytes],
    fnrefs: &[RunFnRefShape],
    gens: &[RunGenShape],
    shared: &[i64],
    store_insts: &[i64],
    workers: &[RunWorkerShape],
    sidecars: &[RunSidecarShape],
    upgrades: &[UpgradeShape],
    release: (&str, &str, &str, &str),
    library_names: &crate::fxhash::FxHashMap<String, u16>,
    schema: &[SchemaType],
    main: i64,
    cwd: bool,
    debug: &RunDebug,
) {
    stores
        .store_mut(&root)
        .zero_range(root.rec, root.pos, ds::RUNIMG_STRIDE);
    let rec = Record::new(root);
    let slot = |off: u32| DbRef {
        pos: root.pos + off,
        ..root
    };
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    crate::vector::pre_alloc_vector(
        &slot(ds::RUNIMG_CODE),
        count(code.len()),
        1,
        &mut stores.allocations,
    );
    crate::vector::append_bytes(&slot(ds::RUNIMG_CODE), code, &mut stores.allocations);
    crate::vector::pre_alloc_vector(
        &slot(ds::RUNIMG_STARTS),
        count(starts.len()),
        4,
        &mut stores.allocations,
    );
    let sv = rec.field_recvec(ds::RUNIMG_STARTS, 4);
    for &at in starts {
        let e = sv.push(stores).db_ref();
        stores.store_mut(&e).set_u32_raw(e.rec, e.pos, at);
    }
    for (off, list) in [(ds::RUNIMG_OPS, &ops.0), (ds::RUNIMG_LAYOUTS, &ops.1)] {
        crate::vector::pre_alloc_vector(&slot(off), count(list.len()), 4, &mut stores.allocations);
        let v = rec.field_recvec(off, 4);
        for n in list {
            let e = v.push(stores);
            e.set_field_str(stores, 0, n);
        }
    }
    let mut natives: Vec<&str> = Vec::new();
    for (name, &idx) in library_names {
        let i = usize::from(idx);
        if natives.len() <= i {
            natives.resize(i + 1, "");
        }
        natives[i] = name;
    }
    crate::vector::pre_alloc_vector(
        &slot(ds::RUNIMG_NATIVES),
        count(natives.len()),
        4,
        &mut stores.allocations,
    );
    let nv = rec.field_recvec(ds::RUNIMG_NATIVES, 4);
    for n in natives {
        let e = nv.push(stores);
        e.set_field_str(stores, 0, n);
    }
    crate::vector::pre_alloc_vector(
        &slot(ds::RUNIMG_CONSTS),
        count(consts.len()),
        ds::RUNCONST_STRIDE,
        &mut stores.allocations,
    );
    let cv = rec.field_recvec(ds::RUNIMG_CONSTS, ds::RUNCONST_STRIDE);
    for c in consts {
        let e = cv.push(stores);
        // The long texts' entry belongs to no definition: -1.
        let def = if c.def == u32::MAX {
            -1
        } else {
            i64::from(c.def)
        };
        e.set_field_int(stores, ds::RUNCONST_DEF, def);
        e.set_field_int(stores, ds::RUNCONST_REC, i64::from(c.rec));
        e.set_field_int(stores, ds::RUNCONST_POS, i64::from(c.pos));
        let b = DbRef {
            pos: e.db_ref().pos + ds::RUNCONST_BYTES,
            ..e.db_ref()
        };
        crate::vector::pre_alloc_vector(&b, count(c.bytes.len()), 1, &mut stores.allocations);
        crate::vector::append_bytes(&b, &c.bytes, &mut stores.allocations);
    }
    materialize_run_fnrefs(stores, &rec, &slot(ds::RUNIMG_FNREFS), fnrefs);
    materialize_run_gens(stores, &rec, &slot(ds::RUNIMG_GENS), gens);
    materialize_run_tables(
        stores,
        &rec,
        &slot(ds::RUNIMG_SHARED),
        &slot(ds::RUNIMG_WORKERS),
        shared,
        workers,
    );
    crate::vector::pre_alloc_vector(
        &slot(ds::RUNIMG_STORE_INSTS),
        count(store_insts.len()),
        8,
        &mut stores.allocations,
    );
    let siv = rec.field_recvec(ds::RUNIMG_STORE_INSTS, 8);
    for &v in store_insts {
        let e = siv.push(stores);
        e.set_field_int(stores, 0, v);
    }
    materialize_run_sidecars(
        stores,
        &rec,
        &slot(ds::RUNIMG_SIDECARS),
        ds::RUNIMG_SIDECARS,
        sidecars,
    );
    rec.set_field_str(stores, ds::RUNIMG_OLDEST, release.0);
    rec.set_field_str(stores, ds::RUNIMG_BRIDGE, release.1);
    rec.set_field_str(stores, ds::RUNIMG_SOURCE, release.2);
    materialize_upgrades(stores, root, ds::RUNIMG_UPGRADES, upgrades);
    rec.set_field_str(stores, ds::RUNIMG_VERSION, release.3);
    crate::vector::pre_alloc_vector(
        &slot(ds::RUNIMG_TYPES),
        count(schema.len()),
        ds::DBTYPE_STRIDE,
        &mut stores.allocations,
    );
    materialize_schema(stores, &rec, ds::RUNIMG_TYPES, schema);
    rec.set_field_int(stores, ds::RUNIMG_FORMAT, RUN_IMAGE_FORMAT);
    rec.set_field_int(stores, ds::RUNIMG_MAIN, main);
    rec.set_field_bool(stores, ds::RUNIMG_CWD, cwd);
    for (off, list) in [
        (ds::RUNIMG_NAMES, &debug.names),
        (ds::RUNIMG_FILES, &debug.files),
        (ds::RUNIMG_CNATIVES, &debug.cnatives),
    ] {
        crate::vector::pre_alloc_vector(&slot(off), count(list.len()), 4, &mut stores.allocations);
        let v = rec.field_recvec(off, 4);
        for n in list {
            let e = v.push(stores);
            e.set_field_str(stores, 0, n);
        }
    }
    for (off, list) in [
        (ds::RUNIMG_DEF_FILES, &debug.def_files),
        (ds::RUNIMG_LINES, &debug.lines),
    ] {
        crate::vector::pre_alloc_vector(&slot(off), count(list.len()), 4, &mut stores.allocations);
        let v = rec.field_recvec(off, 4);
        for &at in list {
            let e = v.push(stores).db_ref();
            stores.store_mut(&e).set_u32_raw(e.rec, e.pos, at);
        }
    }
}

/// What a run image carries for `stack_trace()` and a program's own `#c` bindings: each
/// definition's trace name and file, the line table, and per native its C call.
pub struct RunDebug {
    pub names: Vec<String>,
    pub def_files: Vec<u32>,
    pub files: Vec<String>,
    pub lines: Vec<u32>,
    pub cnatives: Vec<String>,
}

/// [`RunDebug`] of a program: `lines` is the interpreter's line table (`State::line_table`).
#[must_use]
pub fn run_image_debug(
    data: &Data,
    library_names: &crate::fxhash::FxHashMap<String, u16>,
    lines: &[(u32, u32)],
) -> RunDebug {
    let mut files: Vec<String> = Vec::new();
    let mut file_of: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    let mut names = Vec::with_capacity(data.definitions.len());
    let mut def_files = Vec::with_capacity(data.definitions.len());
    for def in &data.definitions {
        let is_fn = matches!(def.def_type, crate::data::DefType::Function);
        names.push(if is_fn {
            def.trace_name()
        } else {
            String::new()
        });
        let file = def.position().file.to_string();
        let n = u32::try_from(file_of.len()).unwrap_or(u32::MAX);
        let at = *file_of.entry(file.clone()).or_insert_with(|| {
            files.push(file);
            n
        });
        def_files.push(at);
    }
    let mut cnatives: Vec<String> = Vec::new();
    for (name, &idx) in library_names {
        let i = usize::from(idx);
        if cnatives.len() <= i {
            cnatives.resize(i + 1, String::new());
        }
        cnatives[i] = run_image_c_call(data, name).unwrap_or_default();
    }
    RunDebug {
        names,
        def_files,
        files,
        lines: lines.iter().flat_map(|&(p, l)| [p, l]).collect(),
        cnatives,
    }
}

/// A program's own `#c` binding named `name` as the runner calls it: `symbol;args;ret;answer`,
/// each argument the width its stack slot holds (`b` a byte — a boolean or plain enum, `c` a
/// character's four, `i` an integer's eight), the return's C width and sign (`s8`…`u64`, `v`
/// for none) and the slot the answer is pushed at (the same letters, `v` for none).  `None` for a native that is no such binding, or one with an argument or
/// return this scalar caller does not carry (a text, a vector, a float).
fn run_image_c_call(data: &Data, name: &str) -> Option<String> {
    use crate::c_signature::CType;
    let d = data.def_nr(name);
    if d == u32::MAX {
        return None;
    }
    let def = data.def(d);
    let def_body = data.body(d);
    if def.c_sig.is_empty() || *def_body.code() != Value::Null {
        return None;
    }
    let sig = crate::c_signature::of(data, d, crate::c_signature::CTarget::host())?.ok()?;
    let mut args = String::new();
    for a in def
        .attributes()
        .iter()
        .filter(|a| !a.label().starts_with("__") && !a.name.starts_with('#'))
    {
        args.push(match a.typedef.base() {
            Type::Boolean | Type::Enum(_, false, _) => 'b',
            Type::Character => 'c',
            Type::Integer(..) => 'i',
            _ => return None,
        });
    }
    if args.len() != sig.params.len() || !sig.params.iter().all(|p| matches!(p, CType::Int { .. }))
    {
        return None;
    }
    let ret = match sig.ret {
        CType::Void => "v".to_string(),
        CType::Int { bits, signed } => format!("{}{bits}", if signed { 's' } else { 'u' }),
        _ => return None,
    };
    let answer = match def.returned().base() {
        Type::Void => 'v',
        Type::Boolean | Type::Enum(_, false, _) => 'b',
        Type::Character => 'c',
        Type::Integer(..) => 'i',
        _ => return None,
    };
    Some(format!("{};{args};{ret};{answer}", sig.symbol))
}

/// The run image's rows for calls through function references (`RunFnRef`), into the root's
/// `fnrefs` vector at `slot`.
#[cfg(feature = "mmap")]
fn materialize_run_fnrefs(
    stores: &mut Stores,
    rec: &Record,
    slot: &DbRef,
    fnrefs: &[RunFnRefShape],
) {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    crate::vector::pre_alloc_vector(
        slot,
        count(fnrefs.len()),
        ds::RUNFNREF_STRIDE,
        &mut stores.allocations,
    );
    let fv = rec.field_recvec(ds::RUNIMG_FNREFS, ds::RUNFNREF_STRIDE);
    for f in fnrefs {
        let e = fv.push(stores);
        e.set_field_int(stores, ds::RUNFNREF_DEF, i64::from(f.def));
        e.set_field_int(stores, ds::RUNFNREF_DROP, i64::from(f.drop));
        e.set_field_int(stores, ds::RUNFNREF_KIND, i64::from(f.kind));
        e.set_field_int(stores, ds::RUNFNREF_CASCADE, f.cascade);
        e.set_field_int(stores, ds::RUNFNREF_WORK, f.work);
        let hv = DbRef {
            pos: e.db_ref().pos + ds::RUNFNREF_HIDDEN,
            ..e.db_ref()
        };
        crate::vector::pre_alloc_vector(&hv, count(f.hidden.len()), 8, &mut stores.allocations);
        let hr = RecVector::new(hv, 8);
        for &h in &f.hidden {
            let x = hr.push(stores);
            x.set_field_int(stores, 0, h);
        }
    }
}

/// The run image's per-native table of compiled-stdlib bodies (`shared`) and its `par` workers
/// (`RunWorker`), into the root's vectors at the two slots.
#[cfg(feature = "mmap")]
fn materialize_run_tables(
    stores: &mut Stores,
    rec: &Record,
    shared_slot: &DbRef,
    workers_slot: &DbRef,
    shared: &[i64],
    workers: &[RunWorkerShape],
) {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    crate::vector::pre_alloc_vector(shared_slot, count(shared.len()), 8, &mut stores.allocations);
    let shv = rec.field_recvec(ds::RUNIMG_SHARED, 8);
    for &d in shared {
        let e = shv.push(stores);
        e.set_field_int(stores, 0, d);
    }
    crate::vector::pre_alloc_vector(
        workers_slot,
        count(workers.len()),
        ds::RUNWORKER_STRIDE,
        &mut stores.allocations,
    );
    let wv = rec.field_recvec(ds::RUNIMG_WORKERS, ds::RUNWORKER_STRIDE);
    for w in workers {
        let e = wv.push(stores);
        e.set_field_int(stores, ds::RUNWORKER_DEF, w.def);
        e.set_field_int(stores, ds::RUNWORKER_INPUT, w.input);
        e.set_field_int(stores, ds::RUNWORKER_RET, w.ret);
        e.set_field_int(stores, ds::RUNWORKER_TEXTS, w.texts);
        e.set_field_int(stores, ds::RUNWORKER_DESTS, w.dests);
        e.set_field_int(stores, ds::RUNWORKER_PACK, w.pack);
        e.set_field_int(stores, ds::RUNWORKER_PACK_SIZE, w.pack_size);
        let lv = DbRef {
            pos: e.db_ref().pos + ds::RUNWORKER_ROW,
            ..e.db_ref()
        };
        crate::vector::pre_alloc_vector(&lv, count(w.row.len()), 8, &mut stores.allocations);
        let lr = RecVector::new(lv, 8);
        for &x in &w.row {
            let y = lr.push(stores);
            y.set_field_int(stores, 0, x);
        }
    }
}

/// The persisted-type sidecars (`RunSidecar`) into the vector field `field` of `rec`: the run
/// image's, and the bundle's for the loft-written C writer.
fn materialize_run_sidecars(
    stores: &mut Stores,
    rec: &Record,
    slot: &DbRef,
    field: u32,
    sidecars: &[RunSidecarShape],
) {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    crate::vector::pre_alloc_vector(
        slot,
        count(sidecars.len()),
        ds::RUNSIDECAR_STRIDE,
        &mut stores.allocations,
    );
    let sv = rec.field_recvec(field, ds::RUNSIDECAR_STRIDE);
    for c in sidecars {
        let e = sv.push(stores);
        e.set_field_int(stores, ds::RUNSIDECAR_TP, i64::from(c.tp));
        e.set_field_int(stores, ds::RUNSIDECAR_HASH, c.hash.cast_signed());
        e.set_field_int(stores, ds::RUNSIDECAR_PCOLL, i64::from(c.pcoll));
        e.set_field_int(stores, ds::RUNSIDECAR_PCONTENT, c.pcontent);
        e.set_field_int(stores, ds::RUNSIDECAR_PKIND, c.pkind);
        e.set_field_str(stores, ds::RUNSIDECAR_PREFUSAL, &c.prefusal);
        e.set_field_str(stores, ds::RUNSIDECAR_PBOXREFUSAL, &c.pboxrefusal);
        e.set_field_int(stores, ds::RUNSIDECAR_PRANGECONTENT, c.prangecontent);
        e.set_field_str(stores, ds::RUNSIDECAR_PRANGEREFUSAL, &c.prangerefusal);
        e.set_field_bool(stores, ds::RUNSIDECAR_WALKS, c.walks);
        e.set_field_bool(stores, ds::RUNSIDECAR_REFS, c.refs);
        e.set_field_bool(stores, ds::RUNSIDECAR_REKEY, c.rekey);
        e.set_field_str(stores, ds::RUNSIDECAR_BEFORE, &c.before);
        e.set_field_str(stores, ds::RUNSIDECAR_AFTER, &c.after);
        e.set_field_str(stores, ds::RUNSIDECAR_DUMP, &c.dump);
    }
}

/// The run image's generator rows (`RunGen`, `gen_facts`): each generator's frame facts,
/// into the root's `gens` vector at `slot`.
#[cfg(feature = "mmap")]
fn materialize_run_gens(stores: &mut Stores, rec: &Record, slot: &DbRef, gens: &[RunGenShape]) {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    crate::vector::pre_alloc_vector(
        slot,
        count(gens.len()),
        ds::RUNGEN_STRIDE,
        &mut stores.allocations,
    );
    let gv = rec.field_recvec(ds::RUNIMG_GENS, ds::RUNGEN_STRIDE);
    for g in gens {
        let e = gv.push(stores);
        e.set_field_int(stores, ds::RUNGEN_DEF, i64::from(g.def));
        e.set_field_int(stores, ds::RUNGEN_ZONE2, i64::from(g.zone2));
        for (off, list) in [
            (ds::RUNGEN_TEXT_ARGS, &g.text_args),
            (ds::RUNGEN_REF_ARGS, &g.ref_args),
            (ds::RUNGEN_TEXT_LOCALS, &g.text_locals),
            (ds::RUNGEN_OWNED_LOCALS, &g.owned_locals),
            (ds::RUNGEN_TUPLE_REFS, &g.tuple_refs),
        ] {
            let lv = DbRef {
                pos: e.db_ref().pos + off,
                ..e.db_ref()
            };
            crate::vector::pre_alloc_vector(&lv, count(list.len()), 8, &mut stores.allocations);
            let lr = RecVector::new(lv, 8);
            for &x in list {
                let y = lr.push(stores);
                y.set_field_int(stores, 0, i64::from(x));
            }
        }
    }
}

/// How a constant operand of type `tp` sits in the bytecode, as one letter — the width the
/// Rust writer gives it (`state::codegen::add_const`, the two must agree): `b` u8, `c` i8, `h`
/// u16, `s` i16, `w` u32, `i` i32, `q` i64, `e` an enum's byte, `z` a boolean's byte, `t` a
/// text (a u8 length, then the bytes), `f` f64, `g` f32, `k` keys (a u8 count, then per key a
/// u16 type, an i16 position and an i32 start), `?` a type the writer gives no operand.
#[must_use]
pub fn operand_layout(tp: &Type) -> char {
    match tp {
        Type::Integer(s) if s.forced_size.map(std::num::NonZeroU8::get) == Some(4) => {
            if s.min >= 0 { 'w' } else { 'i' }
        }
        Type::Integer(s) if s.min == 0 && s.max == 255 => 'b',
        Type::Integer(s) if s.min == -128 && s.max == 127 => 'c',
        Type::Integer(s) if s.min == 0 && s.max == 65535 => 'h',
        Type::Integer(s) if s.min == -32768 && s.max == 32767 => 's',
        Type::Integer(_) => 'q',
        Type::Enum(_, _, _) => 'e',
        Type::Boolean => 'z',
        Type::Text(_) => 't',
        Type::Float => 'f',
        Type::Single => 'g',
        Type::Keys => 'k',
        _ => '?',
    }
}

/// The operators by opcode: each one's name and the layout of its constant operands
/// ([`operand_layout`], one letter per operand); an opcode no operator holds stays empty.
#[must_use]
pub fn run_image_ops(data: &Data) -> (Vec<String>, Vec<String>) {
    let mut names: Vec<String> = Vec::new();
    let mut layouts: Vec<String> = Vec::new();
    for d in 0..data.definitions() {
        let def = data.def(d);
        if !def.is_operator() || def.op_code() == u16::MAX {
            continue;
        }
        let code = usize::from(def.op_code());
        if names.len() <= code {
            names.resize(code + 1, String::new());
            layouts.resize(code + 1, String::new());
        }
        names[code] = def.name().to_string();
        layouts[code] = def
            .attributes()
            .iter()
            .filter(|a| !a.mutable)
            .map(|a| operand_layout(&a.typedef))
            .collect();
    }
    (names, layouts)
}

/// One constant's store as the run image carries it: its definition, its root, and the store's
/// bytes up to its last live record.  `def` `u32::MAX` is the constant store itself, for its
/// long texts.
pub struct RunConstBytes {
    pub def: u32,
    pub rec: u32,
    pub pos: u32,
    pub bytes: Vec<u8>,
}

/// The constants Rust built for the program (`Stores::const_refs`, by definition): each one's
/// store as bytes, the run image's copy of it.
#[must_use]
pub fn run_image_consts(program: &Stores) -> Vec<RunConstBytes> {
    let mut out = Vec::new();
    for (d, r) in program.const_refs.iter().enumerate() {
        if r.store_nr == u16::MAX || r.rec == 0 {
            continue;
        }
        let store = &program.allocations[r.store_nr as usize];
        let live = store.usage();
        let end = (live.live_end_words as usize * 8).min(store.raw_bytes().len());
        out.push(RunConstBytes {
            def: u32::try_from(d).unwrap_or(u32::MAX),
            rec: r.rec,
            pos: r.pos,
            bytes: store.raw_bytes()[..end].to_vec(),
        });
    }
    // The constant store's long texts, where `OpConstStoreText` reads one by its record
    // (`gen_text`: a text of 256 bytes or more): an entry of no definition (`u32::MAX`), the
    // store's layout with only those records' bytes in it — each one's length word and its
    // text — and zeroes everywhere else, so nothing unwritten leaves the process.
    if let Some(store) = program
        .allocations
        .get(crate::database::CONST_STORE as usize)
        && !program.const_texts.is_empty()
    {
        let mut bytes = Vec::new();
        for &rec in &program.const_texts {
            let text = store.get_str(rec).as_bytes();
            let at = rec as usize * 8;
            if bytes.len() < at + 8 + text.len() {
                bytes.resize(at + 8 + text.len(), 0);
            }
            bytes[at + 4..at + 8]
                .copy_from_slice(&u32::try_from(text.len()).unwrap_or(0).to_ne_bytes());
            bytes[at + 8..at + 8 + text.len()].copy_from_slice(text);
        }
        out.push(RunConstBytes {
            def: u32::MAX,
            rec: 0,
            pos: 0,
            bytes,
        });
    }
    out
}

/// A function's shape as a call through a function reference needs it (`State::fn_call_ref_to`),
/// written only where it differs from a plain call: the text-buffer bytes the call drops, the
/// hidden return buffers it allocates (-1 a record's — `Stores::null()`, a store with no root —
/// a type number a vector's of `main_vector<T>`), and its kind: 0 bytecode, 1 a native (no
/// code), 2 a generator, plus 4 where it takes its closure as an argument.  `work` has bit k set
/// where `hidden[k]` is a work buffer (`@FR-R-WorkBuffer`), which the call frees when the
/// callee returns.
pub struct RunFnRefShape {
    pub def: u32,
    pub drop: u32,
    pub kind: u8,
    pub cascade: i64,
    pub hidden: Vec<i64>,
    pub work: i64,
}

/// Per native index: the definition a `loft_shared_<…>` native (the compiled standard
/// library, @PLN181) was compiled from, whose bytecode body the loft runner runs in its place;
/// -1 for every other native, the `#dest` forms included (they pop a destination and push
/// nothing, which the body does not).  A plain call passes the body's own parameters, hidden
/// return and work buffers included, and leaves what the body's return leaves.
///
/// The definition is the one whose `native` IS the symbol (`native_adopt::mark_exports` writes
/// it): the symbol leads with the library's label (`loft_shared_std__t_4text_dir`), so it is no
/// definition's name.
#[must_use]
pub fn run_image_shared(
    data: &Data,
    library_names: &crate::fxhash::FxHashMap<String, u16>,
) -> Vec<i64> {
    let by_symbol: crate::fxhash::FxHashMap<&str, u32> = (0..data.definitions())
        .filter(|&d| data.def(d).native().starts_with("loft_shared_"))
        .map(|d| (data.def(d).native(), d))
        .collect();
    let mut out: Vec<i64> = Vec::new();
    for (name, &idx) in library_names {
        let i = usize::from(idx);
        if out.len() <= i {
            out.resize(i + 1, -1);
        }
        if name.starts_with("loft_shared_")
            && !name.contains('#')
            && let Some(&nr) = by_symbol.get(name.as_str())
        {
            out[i] = i64::from(nr);
        }
    }
    out
}

/// The store instances of the program (`parser/store_text.rs`), as triples of the function's
/// definition, the mask and the instance: what `OpCallRefStore` resolves at run time
/// (`Data::store_text_instance`), since a run image carries no definition names.
#[must_use]
pub fn run_image_store_insts(data: &Data) -> Vec<i64> {
    let mut out: Vec<i64> = Vec::new();
    for d in 0..data.definitions() {
        let def = data.def(d);
        if !def.is_store_text_instance() {
            continue;
        }
        let Some((base, mask)) = def.name.rsplit_once("@st") else {
            continue;
        };
        let Ok(mask) = mask.parse::<u64>() else {
            continue;
        };
        for b in 0..data.definitions() {
            if data.def(b).name == base && data.store_text_instance(b, mask) == d {
                out.extend([i64::from(b), mask.cast_signed(), i64::from(d)]);
            }
        }
    }
    out
}

/// Every `par` worker of the program, found where the IR names it — the `func` literal of a
/// `parallel_*` call — with how it takes its row and its answer's size (`RunWorker`).
#[must_use]
pub fn run_image_workers(data: &Data, program: &Stores) -> Vec<RunWorkerShape> {
    let mut defs: Vec<u32> = Vec::new();
    for d in 0..data.definitions() {
        data.body(d).code.walk(&mut |v| {
            if let Value::Call(c, args) = v {
                let at = match data.def(*c).name.as_str() {
                    "n_parallel_queue"
                    | "n_parallel_queue_text"
                    | "n_parallel_queue_ref"
                    | "n_parallel_queue_narrow"
                    | "n_parallel_queue_fn"
                    | "n_parallel_for"
                    | "n_parallel_for_light"
                    | "n_parallel_discard" => 4,
                    "n_parallel_fold" => 2,
                    _ => return,
                };
                if let Some(Value::Int(w)) = args.get(at).map(Value::unspan)
                    && let Ok(w) = u32::try_from(*w)
                    && w < data.definitions()
                    && !defs.contains(&w)
                {
                    defs.push(w);
                }
            }
        });
    }
    defs.into_iter()
        .map(|w| {
            let def = data.def(w);
            let (texts, dests) = crate::par_facts::worker_hidden_counts(def);
            // A tuple row's plan, as `read_tuple_at_wide` reads it.
            let row = crate::par_facts::tuple_first_arg_types(def)
                .filter(|_| crate::par_facts::worker_input_code(def) >= 1000)
                .map(|elems| {
                    crate::par_facts::tuple_row_plan(Some(data), program, &elems)
                        .iter()
                        .flat_map(|m| {
                            let kind = match m.kind {
                                crate::par_facts::TupleMove::Copy => 0,
                                crate::par_facts::TupleMove::Text => 1,
                                crate::par_facts::TupleMove::FnRef => 2,
                            };
                            [m.at as i64, m.stored as i64, m.arg as i64, kind]
                        })
                        .collect()
                })
                .unwrap_or_default();
            let pack = crate::variants::par_packed_type(data, program, w);
            RunWorkerShape {
                def: i64::from(w),
                input: crate::par_facts::worker_input_code(def),
                ret: i64::from(crate::variables::size(
                    &def.returned,
                    &crate::data::Context::Argument,
                )),
                texts: i64::try_from(texts).unwrap_or(0),
                dests: i64::try_from(dests).unwrap_or(0),
                row,
                pack: pack.map_or(-1, i64::from),
                pack_size: pack.map_or(0, |tp| i64::from(program.enum_parent_size(tp))),
            }
        })
        .collect()
}

/// A `par` worker's row of the run image (`RunWorker`).
pub struct RunWorkerShape {
    pub def: i64,
    pub input: i64,
    pub ret: i64,
    pub texts: i64,
    pub dests: i64,
    /// A tuple row's plan, four numbers per element (`parallel::tuple_row_plan`).
    pub row: Vec<i64>,
    /// The type its rows are packed as in one store (`variants::par_packed_type`), -1 for none,
    /// and the bytes of one.
    pub pack: i64,
    pub pack_size: i64,
}

/// A persisted root type's sidecar, as the C backend's `sidecar_table` writes it.
#[derive(Clone, Debug)]
pub struct RunSidecarShape {
    pub tp: u16,
    pub hash: u64,
    pub pcoll: u16,
    pub pcontent: i64,
    pub pkind: i64,
    pub prefusal: String,
    pub pboxrefusal: String,
    pub prangecontent: i64,
    pub prangerefusal: String,
    pub walks: bool,
    pub refs: bool,
    pub rekey: bool,
    pub before: String,
    pub after: String,
    pub dump: String,
}

/// The sidecars of every root type a store is persisted, loaded or verified as
/// ([`sidecar_roots`]), with the layout identity the C backend writes for it.
#[must_use]
pub fn run_image_sidecars(data: &Data, program: &Stores) -> Vec<RunSidecarShape> {
    sidecar_roots(data, program)
        .into_iter()
        .map(|tp| sidecar_shape(program, tp))
        .collect()
}

/// The root type a store holding a value of `tp` is minted as (`Cx::root_type`), or `u16::MAX`
/// for a type that names none — an untyped `reference`.
fn minted_as(
    data: &Data,
    program: &Stores,
    scratch: &mut Option<Stores>,
    source: u16,
    tp: &Type,
) -> u16 {
    match tp.base() {
        Type::Reference(r, _) | Type::Enum(r, true, _) => data.def(*r).known_type(),
        Type::Vector(elm, _) => data.owned_vector_type(elm, source),
        other => {
            let sc = scratch.get_or_insert_with(|| {
                let mut s = program.clone();
                s.max = 0;
                s
            });
            keyed_local_type_in(data, sc, program.types.len(), other).unwrap_or(u16::MAX)
        }
    }
}

/// Every root type a store of the program can be minted as, as far as its own functions show:
/// the type of each variable and each result outside the standard library.  What a store
/// named only by an untyped `reference` may be; the store's own type picks among them at run
/// time, and one that is not here is refused there.
fn minted_roots(data: &Data, program: &Stores, scratch: &mut Option<Stores>, tps: &mut Vec<u16>) {
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if def.def_type != DefType::Function || def.is_stdlib() {
            continue;
        }
        let vars = def_body.variables();
        let held = (0..vars.count()).map(|v| vars.tp(v));
        for t in held.chain(std::iter::once(def.returned())) {
            let tp = minted_as(data, program, scratch, def.source(), t);
            if (tp as usize) < program.types.len() && !tps.contains(&tp) {
                tps.push(tp);
            }
        }
    }
}

/// The root types [`minted_roots`] finds in the program's own functions.
#[must_use]
pub fn minted_types(data: &Data, program: &Stores) -> Vec<u16> {
    let mut tps = Vec::new();
    minted_roots(data, program, &mut None, &mut tps);
    tps
}

/// Every root type a store is persisted, loaded or verified as: the type the C backend reads
/// off each such call's value (`store_value_type`, then `root_type`), and for a value whose
/// type is an untyped `reference` every type a store of the program is minted as.
#[must_use]
pub fn sidecar_roots(data: &Data, program: &Stores) -> Vec<u16> {
    let mut tps: Vec<u16> = Vec::new();
    let mut open = false;
    let mut scratch: Option<Stores> = None;
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        let vars = def_body.variables();
        def_body.code.walk(&mut |v| {
            let Value::Call(c, args) = v else {
                return;
            };
            if !matches!(
                data.def(*c).name.as_str(),
                "n_store_persist_copy"
                    | "n_store_load"
                    | "n_store_load_url"
                    | "n_store_load_url_trusted"
                    | "n_store_verify"
                    | "n_store_load_key"
                    | "n_store_load_key_text"
                    | "n_store_load_keys"
                    | "n_store_load_keys_text"
                    | "n_store_load_prefix"
                    | "n_store_load_box"
                    | "n_store_load_range"
                    // A lazy binding fetches through the paged loader of its collection.
                    | "n_store_bind_lazy"
            ) {
                return;
            }
            let mut a = args.first().map(Value::unspan);
            while let Some(Value::Call(g, ga)) = a
                && data.def(*g).name() == "OpGetField"
            {
                a = ga.first().map(Value::unspan);
            }
            let Some(Value::Var(var)) = a else {
                return;
            };
            let tp = minted_as(data, program, &mut scratch, def.source(), vars.tp(*var));
            if tp == u16::MAX {
                open = true;
            } else if !tps.contains(&tp) {
                tps.push(tp);
            }
        });
    }
    if open {
        minted_roots(data, program, &mut scratch, &mut tps);
    }
    tps
}

/// One root type's sidecar row: the layout identity the C backend writes for it, and each paged
/// load's plan (`paged_plan`).
fn sidecar_shape(program: &Stores, tp: u16) -> RunSidecarShape {
    let marker = format!("slot={}\n", u16::MAX);
    let id = crate::schema_sidecar::LayoutIdentity::of_store(program, u16::MAX, tp);
    let text = id.to_sidecar();
    let (before, after) = text.split_once(&marker).unwrap_or((&text, ""));
    // `paged_plan`: the store's collection — a key load wants a hash or a trie, a box
    // load a spatial index, each of copyable entries.
    use crate::database::Parts;
    let pcoll = program.collection_type_of_store(tp);
    let parts = program.types.get(pcoll as usize).map(|t| &t.parts);
    let content = match parts {
        Some(Parts::Hash(c, _) | Parts::Trie(c, _) | Parts::Radix(c, _)) => Some(*c),
        _ => None,
    };
    let refusal = |served: bool, want: &str| match content {
        Some(c) if served && !program.is_copyable_entry(c) => program.not_copyable_reason(c),
        Some(_) if served => String::new(),
        _ => program.wrong_collection_reason(tp, want),
    };
    let prefusal = refusal(
        matches!(parts, Some(Parts::Hash(..) | Parts::Trie(..))),
        "a hash or a trie",
    );
    let pboxrefusal = refusal(matches!(parts, Some(Parts::Radix(..))), "a spatial index");
    // A range load reads the root type itself as the sorted collection.
    let rparts = program.types.get(tp as usize).map(|t| &t.parts);
    let rcontent = match rparts {
        Some(Parts::Sorted(c, _) | Parts::Ordered(c, _)) => Some(*c),
        _ => None,
    };
    let prangerefusal = match rcontent {
        Some(c) if !program.is_copyable_entry(c) => program.not_copyable_reason(c),
        Some(_) => String::new(),
        None => program.wrong_collection_reason(tp, "a sorted collection"),
    };
    let prangecontent = rcontent.map_or(-1, i64::from);
    let pcontent = content.map_or(-1, i64::from);
    let pkind = match parts {
        Some(Parts::Trie(..)) => 1,
        Some(Parts::Radix(..)) => 2,
        _ => 0,
    };
    RunSidecarShape {
        tp,
        hash: id.layout_hash,
        pcoll,
        pcontent,
        pkind,
        prefusal,
        pboxrefusal,
        prangecontent,
        prangerefusal,
        walks: crate::schema_sidecar::holds_stored_refs_in(program, tp)
            || crate::schema_sidecar::holds_trie_in(program, tp),
        refs: crate::schema_sidecar::holds_stored_refs_in(program, tp),
        rekey: crate::schema_sidecar::needs_rekey_in(program, tp),
        before: before.to_string(),
        after: after.to_string(),
        dump: id.dump.clone(),
    }
}

/// A generator's frame facts for the run image (`RunGen`), from `gen_facts` — the same
/// reads the interpreter's coroutine operators make.
pub struct RunGenShape {
    pub def: u32,
    pub zone2: u32,
    pub text_args: Vec<u32>,
    pub ref_args: Vec<u32>,
    pub text_locals: Vec<u32>,
    pub owned_locals: Vec<u32>,
    pub tuple_refs: Vec<u32>,
}

/// Every generator of the program: a function with a body whose result is an iterator.
#[must_use]
pub fn run_image_gens(data: &Data) -> Vec<RunGenShape> {
    use crate::gen_facts as gf;
    let mut out = Vec::new();
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if !matches!(def.def_type(), DefType::Function)
            || matches!(def_body.code, Value::Null)
            || !matches!(def.returned().base(), Type::Iterator(..))
        {
            continue;
        }
        out.push(RunGenShape {
            def: d,
            zone2: u32::try_from(gf::zone2_size(def_body)).unwrap_or(0),
            text_args: gf::text_arg_offsets(def),
            ref_args: gf::ref_arg_offsets(def),
            text_locals: gf::text_local_slots(def_body)
                .into_iter()
                .map(u32::from)
                .collect(),
            owned_locals: gf::owned_store_local_slots(data, def_body)
                .into_iter()
                .map(u32::from)
                .collect(),
            tuple_refs: gf::yield_tuple(def).map_or_else(Vec::new, |e| gf::tuple_ref_offsets(&e)),
        });
    }
    out
}

/// Every function's call-through-a-reference shape that is not a plain call.
#[must_use]
pub fn run_image_fnrefs(data: &Data, program: &Stores) -> Vec<RunFnRefShape> {
    let buf_span = crate::variables::aligned_stack_step(size_of::<DbRef>() as u32);
    let mut widest: crate::fxhash::FxHashMap<usize, usize> = crate::fxhash::FxHashMap::default();
    let mut out = Vec::new();
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if !matches!(def.def_type(), DefType::Function) {
            continue;
        }
        let params = def.fnref_visible_params();
        let pushed = if matches!(def.returned().base(), Type::Text(_)) {
            *widest
                .entry(params)
                .or_insert_with(|| data.fnref_text_buffers(params, def.returned()))
        } else {
            0
        };
        let extra = pushed.saturating_sub(def.text_work_buffers());
        let drop = u32::try_from(extra).unwrap_or(0) * buf_span;
        let mut hidden = Vec::new();
        let mut work = 0i64;
        for a in def.attributes() {
            if !a.hidden {
                continue;
            }
            match a.typedef.base() {
                Type::Reference(_, _) | Type::Enum(_, true, _) => hidden.push(-1),
                Type::Vector(elm, _) => {
                    if a.work_buffer && hidden.len() < 63 {
                        work |= 1 << hidden.len();
                    }
                    let tp = program.name(&data.vector_wrapper_name(elm));
                    hidden.push(if tp == u16::MAX { -1 } else { i64::from(tp) });
                }
                _ => {}
            }
        }
        let kind = if matches!(def_body.code, Value::Null) {
            1
        } else if matches!(def.returned().base(), Type::Iterator(..)) {
            2
        } else {
            0
        };
        // `drop_fn_ref`: the closure record's drop cascade, a generated function.
        let record = def.closure_record();
        // loft#2889 — bit 4: the function takes its closure as an argument.  A fn field can
        // hold a record beside a function that captures nothing (`exit_handover`), and the call
        // passes it only to a function that declares one.
        let kind = if record == u32::MAX { kind } else { kind | 4 };
        let cascade = if record == u32::MAX {
            -1
        } else {
            match data.drop_cascade_nr(record) {
                u32::MAX => -1,
                c => i64::from(c),
            }
        };
        if drop == 0 && hidden.is_empty() && kind == 0 && cascade < 0 {
            continue;
        }
        out.push(RunFnRefShape {
            def: d,
            drop,
            kind,
            cascade,
            hidden,
            work,
        });
    }
    out
}

/// Each definition's first byte in the code stream, and one more entry for the stream's end, so
/// definition `d`'s code is `starts[d]..starts[d + 1]`: a definition with no bytecode starts
/// where the one before it ended.  `None` when the code is not laid out in definition order —
/// the one shape this table cannot hold.
#[must_use]
pub fn run_image_starts(data: &Data, code_len: usize) -> Option<Vec<u32>> {
    let mut starts = Vec::with_capacity(data.definitions() as usize + 1);
    let mut at = 0_u32;
    for d in 0..data.definitions() {
        let def = data.def(d);
        if def.code_length > 0 {
            if def.code_position < at {
                return None;
            }
            // A gap between two functions belongs to the one before it.
            at = def.code_position;
        }
        starts.push(at);
        at += def.code_length;
    }
    starts.push(u32::try_from(code_len).ok()?.max(at));
    Some(starts)
}

/// The run image's format, written into `RunImage.format` (offset 0): the loft runner refuses an
/// image of another format before it reads anything else (`selfhost/src/load.loft` `load_run`).
/// It equals `selfhost/src/ir.loft`'s `RUN_IMAGE_FORMAT`, the one the runner is built with —
/// `the_run_image_format_is_the_loft_schemas` holds the two equal.  Raised when what the image's
/// bytes or tables MEAN changes under an unchanged layout; a layout change is the store load's
/// conversion's (`.dschema`).
pub const RUN_IMAGE_FORMAT: i64 = 1;

/// Write the run image of a compiled program to `path` — its bytecode `code`, the natives by
/// index, the `program`'s stores' schema and `#cwd` — with its layout sidecar (`RunImage` of
/// the IR schema), atomically as [`save_bundle`] writes a bundle.  The parts arrive as data:
/// this layer does not name the interpreter that holds them.
///
/// # Errors
/// As [`save_bundle`]: a file-remove, sidecar-write or `rename` error, or a temp path that
/// cannot be created, opened or sized; and `InvalidData` when the bytecode is not laid out in
/// definition order ([`run_image_starts`]).
///
/// # Panics
/// If the materialized root does not land at [`ds::IR_ROOT_REC`].
#[cfg(feature = "mmap")]
pub fn save_run_image(
    code: &[u8],
    library_names: &crate::fxhash::FxHashMap<String, u16>,
    program: &Stores,
    data: &Data,
    lines: &[(u32, u32)],
    path: &str,
) -> std::io::Result<()> {
    let Some(starts) = run_image_starts(data, code.len()) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "the bytecode is not laid out in definition order",
        ));
    };
    let main = match data.def_nr("n_main") {
        u32::MAX => -1,
        d => i64::from(d),
    };
    let tmp = format!("{path}.{}.tmp", crate::file_access::scratch_tag());
    match crate::file_access::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let slot = {
        let fstore = crate::store::Store::try_open(&tmp)?;
        let mut stores = Stores::new();
        let nr = stores.adopt_store(fstore);
        let rec = stores.allocations[nr as usize].claim(ds::RUNIMG_ROOT_WORDS);
        assert_eq!(
            rec,
            ds::IR_ROOT_REC,
            "run-image root must be the first record of a fresh store"
        );
        let root = DbRef {
            store_nr: nr,
            rec,
            pos: ds::IR_ROOT_POS,
        };
        let sidecars = run_image_sidecars(data, program);
        materialize_run_image(
            &mut stores,
            root,
            code,
            &starts,
            &run_image_ops(data),
            &run_image_consts(program),
            &run_image_fnrefs(data, program),
            &run_image_gens(data),
            &run_image_shared(data, library_names),
            &run_image_store_insts(data),
            &run_image_workers(data, program),
            &sidecars,
            &upgrade_shapes(data, program, &sidecars),
            (
                &program.release().oldest,
                &program.release().bridge,
                &crate::file_access::given(&program.source_dir),
                &program.release().version,
            ),
            library_names,
            &program.types,
            main,
            !program.program_relative,
            &run_image_debug(data, library_names, lines),
        );
        // The image is the bytes it holds: the store's growth room past its last record is cut
        // off before the file is published (`Store::shrink_to`, which refuses anything else).
        let live = stores.allocations[nr as usize].usage();
        if live.walk_complete {
            stores.allocations[nr as usize].shrink_to(live.live_end_words);
        }
        nr
    };
    let mut ir = Stores::new();
    let ids = crate::ir_schema_gen::register_ir_schema(&mut ir);
    let identity = crate::schema_sidecar::LayoutIdentity::of_store(&ir, slot, ids.run_image);
    let staged = match identity.stage_beside(std::path::Path::new(path)) {
        Ok(staged) => staged,
        Err(e) => {
            let _ = crate::file_access::remove_file(&tmp);
            return Err(e);
        }
    };
    crate::file_access::rename(&tmp, path)?;
    crate::file_access::rename(
        &staged,
        crate::schema_sidecar::dschema_path(std::path::Path::new(path)),
    )
}

/// Write `v` into the already-allocated `slot` (its bytes are zeroed).
#[expect(clippy::too_many_lines, reason = "inherited")]
fn write_into(stores: &mut Stores, slot: &Node, v: &Value) {
    match v {
        // ── leaves ──────────────────────────────────────────────────────────
        Value::Null => slot.write_null(stores),
        Value::Line(n) => {
            slot.set_discriminant(stores, ds::DISC_LINE);
            slot.set_field_int(stores, ds::NDLINE_N, i64::from(*n));
        }
        Value::Int(n) => slot.write_int(stores, i64::from(*n)),
        Value::Enum(ord, tp) => {
            slot.set_discriminant(stores, ds::DISC_ENUM);
            slot.set_field_int(stores, ds::NDENUM_ORD, i64::from(*ord));
            slot.set_field_int(stores, ds::NDENUM_TP, i64::from(*tp));
        }
        Value::Boolean(b) => {
            slot.set_discriminant(stores, ds::DISC_BOOLEAN);
            slot.set_field_bool(stores, ds::NDBOOLEAN_B, *b);
        }
        Value::Float(f) => {
            slot.set_discriminant(stores, ds::DISC_FLOAT);
            slot.set_field_float(stores, ds::NDFLOAT_F, *f);
        }
        Value::Long(n) => {
            slot.set_discriminant(stores, ds::DISC_LONG);
            slot.set_field_int(stores, ds::NDLONG_N, *n);
        }
        Value::Single(f) => {
            slot.set_discriminant(stores, ds::DISC_SINGLE);
            slot.set_field_single(stores, ds::NDSINGLE_F, *f);
        }
        Value::Text(s) => {
            slot.set_discriminant(stores, ds::DISC_TEXT);
            slot.set_field_str(stores, ds::NDTEXT_S, s);
        }
        Value::Var(n) => {
            slot.set_discriminant(stores, ds::DISC_VAR);
            slot.set_field_int(stores, ds::NDVAR_N, i64::from(*n));
        }
        Value::Break(n) => {
            slot.set_discriminant(stores, ds::DISC_BREAK);
            slot.set_field_int(stores, ds::NDBREAK_N, i64::from(*n));
        }
        Value::Continue(n) => {
            slot.set_discriminant(stores, ds::DISC_CONTINUE);
            slot.set_field_int(stores, ds::NDCONTINUE_N, i64::from(*n));
        }
        Value::FnRefDnr(n) => {
            slot.set_discriminant(stores, ds::DISC_FN_REF_DNR);
            slot.set_field_int(stores, ds::NDFNREFDNR_N, i64::from(*n));
        }
        Value::TupleGet(var, idx) => {
            slot.set_discriminant(stores, ds::DISC_TUPLE_GET);
            slot.set_field_int(stores, ds::NDTUPLEGET_VAR, i64::from(*var));
            slot.set_field_int(stores, ds::NDTUPLEGET_IDX, i64::from(*idx));
        }
        Value::RawExpr(s) => {
            slot.set_discriminant(stores, ds::DISC_RAW_EXPR);
            slot.set_field_str(stores, ds::NDRAWEXPR_S, s);
        }
        // ── scalar(s) + vector<Node> children ────────────────────────────────
        Value::Call(def_nr, args) => {
            slot.write_call(stores, *def_nr);
            push_all(stores, slot.call_parameters(), args);
        }
        Value::CallRef(var, args) => {
            slot.set_discriminant(stores, ds::DISC_CALL_REF);
            slot.set_field_int(stores, ds::NDCALLREF_VAR, i64::from(*var));
            push_all(stores, slot.field_vec(ds::NDCALLREF_ARGS), args);
        }
        Value::Insert(items) => {
            slot.set_discriminant(stores, ds::DISC_INSERT);
            push_all(stores, slot.field_vec(ds::NDINSERT_ITEMS), items);
        }
        Value::Set(var, inner) => {
            slot.set_discriminant(stores, ds::DISC_SET);
            slot.set_field_int(stores, ds::NDSET_VAR, i64::from(*var));
            node_child_rec(stores, slot, ds::NDSET_INNER, inner);
        }
        Value::Return(inner) => {
            slot.set_discriminant(stores, ds::DISC_RETURN);
            node_child_rec(stores, slot, ds::NDRETURN_INNER, inner);
        }
        Value::If(cond, t, f) => {
            slot.set_discriminant(stores, ds::DISC_IF);
            node_child_rec(stores, slot, ds::NDIF_COND, cond);
            node_child_rec(stores, slot, ds::NDIF_T, t);
            node_child_rec(stores, slot, ds::NDIF_F, f);
        }
        Value::Drop(inner) => {
            slot.set_discriminant(stores, ds::DISC_DROP);
            node_child_rec(stores, slot, ds::NDDROP_INNER, inner);
        }
        Value::Iter(var, create, next, init) => {
            slot.set_discriminant(stores, ds::DISC_ITER);
            slot.set_field_int(stores, ds::NDITER_VAR, i64::from(*var));
            node_child_rec(stores, slot, ds::NDITER_CREATE, create);
            node_child_rec(stores, slot, ds::NDITER_NEXT, next);
            node_child_rec(stores, slot, ds::NDITER_INIT, init);
        }
        Value::Tuple(items) => {
            slot.set_discriminant(stores, ds::DISC_TUPLE);
            push_all(stores, slot.field_vec(ds::NDTUPLE_ITEMS), items);
        }
        Value::TuplePut(var, idx, inner) => {
            slot.set_discriminant(stores, ds::DISC_TUPLE_PUT);
            slot.set_field_int(stores, ds::NDTUPLEPUT_VAR, i64::from(*var));
            slot.set_field_int(stores, ds::NDTUPLEPUT_IDX, i64::from(*idx));
            node_child_rec(stores, slot, ds::NDTUPLEPUT_INNER, inner);
        }
        Value::Yield(inner) => {
            slot.set_discriminant(stores, ds::DISC_YIELD);
            node_child_rec(stores, slot, ds::NDYIELD_INNER, inner);
        }
        Value::Parallel(arms) => {
            slot.set_discriminant(stores, ds::DISC_PARALLEL);
            push_all(stores, slot.field_vec(ds::NDPARALLEL_ARMS), arms);
        }
        // ── inlined Block ────────────────────────────────────────────────────
        Value::Block(b) => write_block(stores, slot, ds::DISC_BLOCK, b),
        Value::Loop(b) => write_block(stores, slot, ds::DISC_LOOP, b),
        // ── inlined sub-structs (no TypeT) ────────────────────────────────────
        Value::Span(boxed) => {
            let (position, inner) = &**boxed;
            slot.set_discriminant(stores, ds::DISC_SPAN);
            slot.set_field_int(stores, ds::SPAN_POS_LINE, i64::from(position.line));
            slot.set_field_int(stores, ds::SPAN_POS_POS, i64::from(position.pos));
            slot.set_field_str(stores, ds::SPAN_POS_FILE, position.file.as_str());
            node_child_rec(stores, slot, ds::NDSPAN_INNER, inner);
        }
        // ── vector of a non-Node struct ───────────────────────────────────────
        Value::Keys(keys) => {
            slot.set_discriminant(stores, ds::DISC_KEYS);
            let kv = slot.field_recvec(ds::NDKEYS_KEYS, ds::KEY_STRIDE);
            for k in keys {
                let e = kv.push(stores);
                e.set_field_int(stores, ds::KEY_TYPE_NR, i64::from(k.type_nr));
                e.set_field_int(stores, ds::KEY_POSITION, i64::from(k.position));
                e.set_field_int(stores, ds::KEY_START, i64::from(k.start));
            }
        }
        // ── carries a vector<TypeT> ────────────────────────────────────────────
        Value::FnRef(def_nr, var, t) => {
            slot.set_discriminant(stores, ds::DISC_FN_REF);
            slot.set_field_int(stores, ds::NDFNREF_DEF_NR, i64::from(*def_nr));
            slot.set_field_int(stores, ds::NDFNREF_VAR, i64::from(*var));
            // t is Box<Type> → one-element vector<TypeT> (box-of-one).
            materialize_type(
                stores,
                slot.field_recvec(ds::NDFNREF_T, ds::TYPET_STRIDE),
                t,
            );
        }
    }
}

/// the C backend\'s `keyed_local_type`: the collection type a keyed local's store is minted as, looked up in
/// `scratch` (a clone of the program's stores, where the lookup may number a type), or `None`
/// for one past the program's own `limit` types — for a reader without the C backend's context too (the run
/// image's sidecars, @PLN91).
pub(crate) fn keyed_local_type_in(
    data: &crate::data::Data,
    scratch: &mut crate::database::Stores,
    limit: usize,
    tp: &crate::data::Type,
) -> Option<u16> {
    let known = |td: u32| data.def(td).known_type();
    let nr = match tp.base() {
        crate::data::Type::Sorted(td, key, _) => scratch.sorted(known(*td), key),
        crate::data::Type::Hash(td, key, _) => scratch.hash(known(*td), key),
        crate::data::Type::Index(td, key, _) => scratch.index(known(*td), key),
        crate::data::Type::Radix(td, key, _) => scratch.spatial(known(*td), key),
        crate::data::Type::Trie(td, key, _) => scratch.trie(known(*td), key),
        _ => return None,
    };
    (usize::from(nr) < limit).then_some(nr)
}

#[cfg(test)]
mod tests {
    /// The writer's format number is the one the runner is built with: `lib/loft_ir/src/ir.loft`
    /// spells it `pub RUN_IMAGE_FORMAT = <n>;`.
    #[test]
    fn the_run_image_format_is_the_loft_schemas() {
        let src = crate::file_access::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/lib/loft_ir/src/ir.loft"
        ))
        .expect("lib/loft_ir/src/ir.loft");
        let n: i64 = src
            .lines()
            .find_map(|l| {
                l.trim()
                    .strip_prefix("pub RUN_IMAGE_FORMAT = ")?
                    .strip_suffix(';')?
                    .parse()
                    .ok()
            })
            .expect("ir.loft declares `pub RUN_IMAGE_FORMAT = <n>;`");
        assert_eq!(
            n,
            super::RUN_IMAGE_FORMAT,
            "ir.loft's RUN_IMAGE_FORMAT and the writer's differ"
        );
    }

    use super::*;
    use crate::data::Deps;
    use crate::data::{Attribute, Block, IntegerSpec, LinkedFieldGroup, LinkedFieldKind, Type};
    use crate::data_store::{self as ds, RecVector, Record, TypeKind, ValueType};
    use crate::ir_schema_gen::register_ir_schema;
    use crate::keys::Key;
    use crate::lexer::Position;
    use std::num::NonZeroU8;

    /// A standalone host record whose offset-0 field is the root
    /// `vector<Node>` the materializer writes into.
    fn root_vector(stores: &mut Stores) -> ValuesVector {
        ValuesVector::new(stores.vector_buffer(16))
    }

    #[test]
    fn materialize_call_tree_round_trips() {
        let mut stores = Stores::new();
        let _ids = register_ir_schema(&mut stores);

        let native = Value::Call(144, vec![Value::Int(7), Value::Int(9)]);

        let root = root_vector(&mut stores);
        materialize_node(&mut stores, root, &native);

        let got = root.get(0, &stores);
        assert_eq!(got.value_type(&stores), ValueType::Call);
        assert_eq!(got.call_to(&stores), 144);
        let params = got.call_parameters();
        assert_eq!(params.len(&stores), 2);
        assert_eq!(params.get(0, &stores).int_value(&stores), 7);
        assert_eq!(params.get(1, &stores).int_value(&stores), 9);
    }

    #[test]
    fn materialize_block_round_trips() {
        let mut stores = Stores::new();
        let _ids = register_ir_schema(&mut stores);

        let native = Value::Block(Box::new(Block {
            name: "loop_body",
            operators: vec![Value::Call(5, vec![Value::Int(1)]), Value::Null],
            result: Type::Boolean,
            scope: 3,
            var_size: 16,
        }));

        let root = root_vector(&mut stores);
        materialize_node(&mut stores, root, &native);

        let got = root.get(0, &stores);
        assert_eq!(got.value_type(&stores), ValueType::Block);
        assert_eq!(got.block_name(&stores), "loop_body");

        let ops = got.block_operators(&stores);
        assert_eq!(ops.len(&stores), 2);

        let call = ops.get(0, &stores);
        assert_eq!(call.value_type(&stores), ValueType::Call);
        assert_eq!(call.call_to(&stores), 5);
        assert_eq!(call.call_parameters().get(0, &stores).int_value(&stores), 1);

        assert_eq!(ops.get(1, &stores).value_type(&stores), ValueType::Null);

        // Block tail: scope, var_size, and result (box-of-one vector<TypeT>).
        // Read off the referenced `Block` record — the fields are its own now,
        // not the Node's plus an inline base.
        let blk = got.block_rec(&stores);
        assert_eq!(blk.field_int(&stores, ds::BLOCK_SCOPE), 3);
        assert_eq!(blk.field_int(&stores, ds::BLOCK_VAR_SIZE), 16);
        let result = blk.field_recvec(ds::BLOCK_RESULT, ds::TYPET_STRIDE);
        assert_eq!(result.len(&stores), 1);
        assert_eq!(
            ds::type_kind(result.get(0, &stores).discriminant(&stores)),
            TypeKind::Boolean
        );
    }

    #[test]
    fn materialize_leaf_scalars_round_trip() {
        let mut stores = Stores::new();
        let _ids = register_ir_schema(&mut stores);

        // One of every leaf-scalar variant, wrapped in a tuple so they share a
        // single root vector.
        let native = Value::Tuple(vec![
            Value::Line(3),
            Value::Long(99),
            Value::Float(2.5),
            Value::Single(1.5),
            Value::Boolean(true),
            Value::Text("hi".into()),
            Value::Var(7),
            Value::Break(2),
            Value::Continue(1),
            Value::FnRefDnr(4),
            Value::Enum(5, 6),
            Value::TupleGet(1, 2),
            Value::RawExpr("x".into()),
        ]);

        let root = root_vector(&mut stores);
        materialize_node(&mut stores, root, &native);

        let tuple = root.get(0, &stores);
        assert_eq!(tuple.value_type(&stores), ValueType::Tuple);
        let items = tuple.field_vec(ds::NDTUPLE_ITEMS);
        assert_eq!(items.len(&stores), 13);

        let e = |i: u32| items.get(i, &stores);
        assert_eq!(e(0).value_type(&stores), ValueType::Line);
        assert_eq!(e(0).field_int(&stores, ds::NDLINE_N), 3);
        assert_eq!(e(1).value_type(&stores), ValueType::Long);
        assert_eq!(e(1).field_int(&stores, ds::NDLONG_N), 99);
        assert_eq!(e(2).value_type(&stores), ValueType::Float);
        assert_eq!(
            e(2).field_float(&stores, ds::NDFLOAT_F).to_bits(),
            2.5_f64.to_bits()
        );
        assert_eq!(e(3).value_type(&stores), ValueType::Single);
        assert_eq!(
            e(3).field_single(&stores, ds::NDSINGLE_F).to_bits(),
            1.5_f32.to_bits()
        );
        assert_eq!(e(4).value_type(&stores), ValueType::Boolean);
        assert!(e(4).field_bool(&stores, ds::NDBOOLEAN_B));
        assert_eq!(e(5).value_type(&stores), ValueType::Text);
        assert_eq!(e(5).field_str(&stores, ds::NDTEXT_S), "hi");
        assert_eq!(e(6).value_type(&stores), ValueType::Var);
        assert_eq!(e(6).field_int(&stores, ds::NDVAR_N), 7);
        assert_eq!(e(7).value_type(&stores), ValueType::Break);
        assert_eq!(e(7).field_int(&stores, ds::NDBREAK_N), 2);
        assert_eq!(e(8).value_type(&stores), ValueType::Continue);
        assert_eq!(e(9).value_type(&stores), ValueType::FnRefDnr);
        assert_eq!(e(9).field_int(&stores, ds::NDFNREFDNR_N), 4);
        assert_eq!(e(10).value_type(&stores), ValueType::Enum);
        assert_eq!(e(10).field_int(&stores, ds::NDENUM_ORD), 5);
        assert_eq!(e(10).field_int(&stores, ds::NDENUM_TP), 6);
        assert_eq!(e(11).value_type(&stores), ValueType::TupleGet);
        assert_eq!(e(11).field_int(&stores, ds::NDTUPLEGET_VAR), 1);
        assert_eq!(e(11).field_int(&stores, ds::NDTUPLEGET_IDX), 2);
        assert_eq!(e(12).value_type(&stores), ValueType::RawExpr);
        assert_eq!(e(12).field_str(&stores, ds::NDRAWEXPR_S), "x");
    }

    #[test]
    fn materialize_control_flow_round_trip() {
        let mut stores = Stores::new();
        let _ids = register_ir_schema(&mut stores);

        // if 1 { return 2 } else { drop 3 }
        let native = Value::If(
            Box::new(Value::Int(1)),
            Box::new(Value::Return(Box::new(Value::Int(2)))),
            Box::new(Value::Drop(Box::new(Value::Int(3)))),
        );

        let root = root_vector(&mut stores);
        materialize_node(&mut stores, root, &native);

        let if_node = root.get(0, &stores);
        assert_eq!(if_node.value_type(&stores), ValueType::If);

        let cond = if_node.field_child(&stores, ds::NDIF_COND);
        assert_eq!(cond.int_value(&stores), 1);

        let then = if_node.field_child(&stores, ds::NDIF_T);
        assert_eq!(then.value_type(&stores), ValueType::Return);
        let ret_inner = then.field_child(&stores, ds::NDRETURN_INNER);
        assert_eq!(ret_inner.int_value(&stores), 2);

        let els = if_node.field_child(&stores, ds::NDIF_F);
        assert_eq!(els.value_type(&stores), ValueType::Drop);
        let drop_inner = els.field_child(&stores, ds::NDDROP_INNER);
        assert_eq!(drop_inner.int_value(&stores), 3);
    }

    #[test]
    fn materialize_box_of_one_and_multi_vector_round_trip() {
        let mut stores = Stores::new();
        let _ids = register_ir_schema(&mut stores);

        // A mix: Set (scalar + box-of-one), CallRef (scalar + Vec),
        // Iter (scalar + three box-of-one children).
        let native = Value::Tuple(vec![
            Value::Set(9, Box::new(Value::Long(42))),
            Value::CallRef(3, vec![Value::Int(1), Value::Int(2)]),
            Value::Iter(
                5,
                Box::new(Value::Int(10)),
                Box::new(Value::Int(11)),
                Box::new(Value::Int(12)),
            ),
        ]);

        let root = root_vector(&mut stores);
        materialize_node(&mut stores, root, &native);
        let items = root.get(0, &stores).field_vec(ds::NDTUPLE_ITEMS);

        let set = items.get(0, &stores);
        assert_eq!(set.value_type(&stores), ValueType::Set);
        assert_eq!(set.field_int(&stores, ds::NDSET_VAR), 9);
        assert_eq!(
            set.field_child(&stores, ds::NDSET_INNER)
                .field_int(&stores, ds::NDLONG_N),
            42
        );

        let call_ref = items.get(1, &stores);
        assert_eq!(call_ref.value_type(&stores), ValueType::CallRef);
        assert_eq!(call_ref.field_int(&stores, ds::NDCALLREF_VAR), 3);
        let args = call_ref.field_vec(ds::NDCALLREF_ARGS);
        assert_eq!(args.len(&stores), 2);
        assert_eq!(args.get(1, &stores).int_value(&stores), 2);

        let iter = items.get(2, &stores);
        assert_eq!(iter.value_type(&stores), ValueType::Iter);
        assert_eq!(iter.field_int(&stores, ds::NDITER_VAR), 5);
        assert_eq!(
            iter.field_child(&stores, ds::NDITER_CREATE)
                .int_value(&stores),
            10
        );
        assert_eq!(
            iter.field_child(&stores, ds::NDITER_NEXT)
                .int_value(&stores),
            11
        );
        assert_eq!(
            iter.field_child(&stores, ds::NDITER_INIT)
                .int_value(&stores),
            12
        );
    }

    #[test]
    fn materialize_loop_round_trip() {
        let mut stores = Stores::new();
        let _ids = register_ir_schema(&mut stores);

        let native = Value::Loop(Box::new(Block {
            name: "spin",
            operators: vec![Value::Break(0)],
            result: Type::Void,
            scope: 0,
            var_size: 0,
        }));

        let root = root_vector(&mut stores);
        materialize_node(&mut stores, root, &native);

        let lp = root.get(0, &stores);
        assert_eq!(lp.value_type(&stores), ValueType::Loop);
        assert_eq!(lp.block_name(&stores), "spin");
        let ops = lp.block_operators(&stores);
        assert_eq!(ops.len(&stores), 1);
        assert_eq!(ops.get(0, &stores).value_type(&stores), ValueType::Break);
    }

    #[test]
    fn materialize_span_round_trip() {
        let mut stores = Stores::new();
        let _ids = register_ir_schema(&mut stores);

        let native = Value::Span(Box::new((
            Position {
                file: "f.loft".into(),
                line: 12,
                pos: 3,
            },
            Value::Int(7),
        )));

        let root = root_vector(&mut stores);
        materialize_node(&mut stores, root, &native);

        let span = root.get(0, &stores);
        assert_eq!(span.value_type(&stores), ValueType::Span);
        assert_eq!(span.field_int(&stores, ds::SPAN_POS_LINE), 12);
        assert_eq!(span.field_int(&stores, ds::SPAN_POS_POS), 3);
        assert_eq!(span.field_str(&stores, ds::SPAN_POS_FILE), "f.loft");
        assert_eq!(
            span.field_child(&stores, ds::NDSPAN_INNER)
                .int_value(&stores),
            7
        );
    }

    #[test]
    fn materialize_keys_round_trip() {
        let mut stores = Stores::new();
        let _ids = register_ir_schema(&mut stores);

        // vector<Key> — the generic RecVector path (negative i8 included).
        let native = Value::Keys(vec![
            Key {
                type_nr: 3,
                position: 7,
                start: -128,
            },
            Key {
                type_nr: -1,
                position: 42,
                start: 0,
            },
        ]);

        let root = root_vector(&mut stores);
        materialize_node(&mut stores, root, &native);

        let k = root.get(0, &stores);
        assert_eq!(k.value_type(&stores), ValueType::Keys);
        let kv = k.field_recvec(ds::NDKEYS_KEYS, ds::KEY_STRIDE);
        assert_eq!(kv.len(&stores), 2);

        let e0 = kv.get(0, &stores);
        assert_eq!(e0.field_int(&stores, ds::KEY_TYPE_NR), 3);
        assert_eq!(e0.field_int(&stores, ds::KEY_POSITION), 7);
        let e1 = kv.get(1, &stores);
        assert_eq!(e1.field_int(&stores, ds::KEY_TYPE_NR), -1);
        assert_eq!(e1.field_int(&stores, ds::KEY_POSITION), 42);
    }

    /// H7 — EXHAUSTIVE: every `Value` variant survives the STORE codec
    /// (`materialize_node` → `read_value`), the path the startup cache uses.
    ///
    /// The per-shape tests above check the WRITE side (materialized fields) for
    /// ~29 variants; this checks the full write→read round-trip for ALL 32,
    /// including the 5 the per-shape tests miss (`Insert`/`TuplePut`/
    /// `Yield`/`Parallel`) and the rare ones the program corpus can't exercise
    /// (`Yield` is coroutine 1.1+).  The `samples.len() == 34` guard is the
    /// explicit "a new variant must be added here" reminder the F9 schema macro
    /// would automate — until then, a dropped field or a new variant fails here
    /// loudly instead of corrupting the cache silently.
    #[test]
    fn materialize_all_variants_round_trip() {
        use crate::ir_read::read_value;
        let block = || Block {
            name: "b",
            operators: vec![Value::Int(1), Value::Null],
            result: Type::Boolean,
            scope: 2,
            var_size: 8,
        };
        let samples: Vec<Value> = vec![
            Value::Null,
            Value::Line(3),
            Value::Span(Box::new((
                Position {
                    file: "f.loft".into(),
                    line: 12,
                    pos: 4,
                },
                Value::Int(9),
            ))),
            Value::Int(42),
            Value::Enum(5, 6),
            Value::Boolean(true),
            Value::Float(2.5),
            Value::Long(99),
            Value::Single(1.5),
            Value::Text("hi".into()),
            Value::Call(7, vec![Value::Var(0)]),
            Value::CallRef(3, vec![Value::Int(1)]),
            Value::Block(Box::new(block())),
            Value::Insert(vec![Value::Null, Value::Int(2)]),
            Value::Var(7),
            Value::Set(1, Box::new(Value::Int(2))),
            Value::Return(Box::new(Value::Var(0))),
            Value::Break(2),
            Value::Continue(1),
            Value::If(
                Box::new(Value::Boolean(true)),
                Box::new(Value::Int(1)),
                Box::new(Value::Int(2)),
            ),
            Value::Loop(Box::new(block())),
            Value::Drop(Box::new(Value::Var(0))),
            Value::Iter(
                1,
                Box::new(Value::Var(0)),
                Box::new(Value::Var(1)),
                Box::new(Value::Int(0)),
            ),
            Value::Keys(vec![Key {
                type_nr: 3,
                position: 7,
                start: 100,
            }]),
            Value::Tuple(vec![Value::Int(1), Value::Text("a".into())]),
            Value::TupleGet(0, 1),
            Value::TuplePut(0, 1, Box::new(Value::Int(2))),
            Value::Yield(Box::new(Value::Var(0))),
            Value::FnRef(2, 1, Box::new(Type::Boolean)),
            Value::FnRefDnr(4),
            Value::Parallel(vec![Value::Int(1)]),
            Value::RawExpr("x".into()),
        ];
        assert_eq!(
            samples.len(),
            32,
            "every Value variant must appear here (add the new one)"
        );
        for v in &samples {
            let mut stores = Stores::new();
            let _ids = register_ir_schema(&mut stores);
            let root = root_vector(&mut stores);
            materialize_node(&mut stores, root, v);
            let node = root.get(0, &stores);
            let back = read_value(&stores, node);
            assert_eq!(&back, v, "store-codec round-trip mismatch for {v:?}");
        }
    }

    /// A standalone host record whose offset-0 field is the root
    /// `vector<TypeT>` the type materializer writes into.
    fn root_type_vector(stores: &mut Stores) -> RecVector {
        RecVector::new(stores.vector_buffer(16), ds::TYPET_STRIDE)
    }

    #[test]
    fn materialize_type_round_trips() {
        let mut stores = Stores::new();
        let _ids = register_ir_schema(&mut stores);

        // fn(integer{-5..100, !null, size 4}, text[1,2]) -> vector<boolean>[3]
        // with dep [7] — exercises scalars, IntegerSpec, dep lists, box-of-one
        // (result), Vec<Type> (args), and recursion (Vector inner).
        let ty = Type::Function(
            vec![
                Type::Integer(IntegerSpec {
                    min: -5,
                    max: 100,
                    not_null: true,
                    forced_size: NonZeroU8::new(4),
                }),
                Type::Text(Deps::unknown(vec![1, 2])),
            ],
            Box::new(Type::Vector(
                Box::new(Type::Boolean),
                Deps::unknown(vec![3]),
            )),
            Deps::unknown(vec![7]),
            crate::data::ConstParams::from_bits(0b1),
        );

        let root = root_type_vector(&mut stores);
        materialize_type(&mut stores, root, &ty);

        let f = root.get(0, &stores);
        assert_eq!(ds::type_kind(f.discriminant(&stores)), TypeKind::Function);

        let args = f.field_recvec(ds::TYFUNC_ARGS, ds::TYPET_STRIDE);
        assert_eq!(args.len(&stores), 2);

        let int = args.get(0, &stores);
        assert_eq!(ds::type_kind(int.discriminant(&stores)), TypeKind::Integer);
        assert_eq!(int.field_int(&stores, ds::TYINTEGER_MIN), -5);
        assert_eq!(int.field_int(&stores, ds::TYINTEGER_MAX), 100);
        assert!(int.field_bool(&stores, ds::TYINTEGER_NOT_NULL));
        assert_eq!(int.field_int(&stores, ds::TYINTEGER_FORCED), 4);

        let text = args.get(1, &stores);
        assert_eq!(ds::type_kind(text.discriminant(&stores)), TypeKind::Text);
        let tdep = text.field_recvec(ds::TYTEXT_DEP, ds::INT_STRIDE);
        assert_eq!(tdep.len(&stores), 2);
        assert_eq!(tdep.get(0, &stores).field_int(&stores, 0), 1);
        assert_eq!(tdep.get(1, &stores).field_int(&stores, 0), 2);

        // result: a child TypeT (`@FR-L-OutOfLine`) holding the Vector type.
        let vec_ty = f.field_child(&stores, ds::TYFUNC_RESULT);
        assert_eq!(
            ds::type_kind(vec_ty.discriminant(&stores)),
            TypeKind::Vector
        );
        let inner = vec_ty.field_child(&stores, ds::TYVECTOR_INNER);
        assert_eq!(
            ds::type_kind(inner.discriminant(&stores)),
            TypeKind::Boolean
        );
        let vdep = vec_ty.field_recvec(ds::TYVECTOR_DEP, ds::INT_STRIDE);
        assert_eq!(vdep.get(0, &stores).field_int(&stores, 0), 3);

        let fdep = f.field_recvec(ds::TYFUNC_DEP, ds::INT_STRIDE);
        assert_eq!(fdep.len(&stores), 1);
        assert_eq!(fdep.get(0, &stores).field_int(&stores, 0), 7);
    }

    #[test]
    fn materialize_type_sorted_keys_round_trips() {
        let mut stores = Stores::new();
        let _ids = register_ir_schema(&mut stores);

        // Sorted + Radix exercise vector<SortKey> and vector<NameRef>.
        let ty = Type::Sorted(
            9,
            vec![("name".into(), true), ("age".into(), false)],
            Deps::unknown(vec![2]),
        );
        let root = root_type_vector(&mut stores);
        materialize_type(&mut stores, root, &ty);
        let s = root.get(0, &stores);
        assert_eq!(ds::type_kind(s.discriminant(&stores)), TypeKind::Sorted);
        assert_eq!(s.field_int(&stores, ds::TYSORTED_N), 9);
        let keys = s.field_recvec(ds::TYSORTED_KEYS, ds::SORTKEY_STRIDE);
        assert_eq!(keys.len(&stores), 2);
        let k0 = keys.get(0, &stores);
        assert_eq!(k0.field_str(&stores, ds::SORTKEY_NAME), "name");
        assert!(k0.field_bool(&stores, ds::SORTKEY_ASC));
        let k1 = keys.get(1, &stores);
        assert_eq!(k1.field_str(&stores, ds::SORTKEY_NAME), "age");
        assert!(!k1.field_bool(&stores, ds::SORTKEY_ASC));

        let sp = Type::Radix(4, vec!["x".into(), "y".into()], Deps::none());
        let root2 = root_type_vector(&mut stores);
        materialize_type(&mut stores, root2, &sp);
        let spr = root2.get(0, &stores);
        assert_eq!(ds::type_kind(spr.discriminant(&stores)), TypeKind::Radix);
        let names = spr.field_recvec(ds::TYRADIX_NAMES, ds::NAMEREF_STRIDE);
        assert_eq!(names.len(&stores), 2);
        assert_eq!(
            names.get(0, &stores).field_str(&stores, ds::NAMEREF_NAME),
            "x"
        );
        assert_eq!(
            names.get(1, &stores).field_str(&stores, ds::NAMEREF_NAME),
            "y"
        );
    }

    #[test]
    fn materialize_fn_ref_round_trips() {
        let mut stores = Stores::new();
        let _ids = register_ir_schema(&mut stores);

        let native = Value::FnRef(42, 3, Box::new(Type::Boolean));
        let root = root_vector(&mut stores);
        materialize_node(&mut stores, root, &native);

        let fr = root.get(0, &stores);
        assert_eq!(fr.value_type(&stores), ValueType::FnRef);
        assert_eq!(fr.field_int(&stores, ds::NDFNREF_DEF_NR), 42);
        assert_eq!(fr.field_int(&stores, ds::NDFNREF_VAR), 3);
        let t = fr.field_recvec(ds::NDFNREF_T, ds::TYPET_STRIDE);
        assert_eq!(t.len(&stores), 1);
        assert_eq!(
            ds::type_kind(t.get(0, &stores).discriminant(&stores)),
            TypeKind::Boolean
        );
    }

    #[test]
    fn materialize_attributes_round_trip() {
        let mut stores = Stores::new();
        let _ids = register_ir_schema(&mut stores);

        let attrs = vec![Attribute {
            name: "count".into(),
            typedef: Type::Integer(IntegerSpec {
                min: 0,
                max: 10,
                not_null: true,
                forced_size: None,
            }),
            mutable: true,
            constant: false,
            const_field: true,
            value_const: true,
            init: false,
            nullable: true,
            primary: false,
            hidden: false,
            name_made: false,
            work_buffer: false,
            pub_field: false,
            value: Value::Int(7),
            check: Value::Null,
            check_message: Value::Text("bad".into()),
            alias_d_nr: 3,
            fact: crate::data::AliasFact::Plain,
            assigned_lambda_d_nr: 99,
            links: vec!["fs#read".into()],
            lexeme: false,
        }];

        // Host record whose field 0 is the root vector<Attribute>.
        let host = Record::new(stores.vector_buffer(16));
        materialize_attributes(&mut stores, &host, 0, &attrs);

        let v = host.field_recvec(0, ds::ATTRIBUTE_STRIDE);
        assert_eq!(v.len(&stores), 1);
        let a = v.get(0, &stores);
        assert_eq!(a.field_str(&stores, ds::ATTR_NAME), "count");
        assert!(a.field_bool(&stores, ds::ATTR_MUTABLE));
        assert!(!a.field_bool(&stores, ds::ATTR_CONSTANT));
        // @PLN40 — non-vacuous: the attr was built with const_field: true, so a broken
        // write/offset would read back false here.
        assert!(a.field_bool(&stores, ds::ATTR_CONST_FIELD));
        // C124 — the same for value_const, built true: a function's `const` parameter must
        // survive the store, or a cached callee refuses a legal call.
        assert!(a.field_bool(&stores, ds::ATTR_VALUE_CONST));
        assert!(a.field_bool(&stores, ds::ATTR_NULLABLE));
        assert_eq!(a.field_int(&stores, ds::ATTR_ALIAS_D_NR), 3);
        assert_eq!(a.field_int(&stores, ds::ATTR_ASSIGNED_LAMBDA_D_NR), 99);

        let td = a.field_recvec(ds::ATTR_TYPEDEF, ds::TYPET_STRIDE);
        assert_eq!(
            ds::type_kind(td.get(0, &stores).discriminant(&stores)),
            TypeKind::Integer
        );
        assert_eq!(
            a.field_vec(ds::ATTR_VALUE)
                .get(0, &stores)
                .int_value(&stores),
            7
        );
        assert_eq!(
            a.field_vec(ds::ATTR_CHECK)
                .get(0, &stores)
                .value_type(&stores),
            ValueType::Null
        );
        assert_eq!(
            a.field_vec(ds::ATTR_CHECK_MESSAGE)
                .get(0, &stores)
                .field_str(&stores, ds::NDTEXT_S),
            "bad"
        );
    }

    #[test]
    fn materialize_field_groups_round_trip() {
        let mut stores = Stores::new();
        let _ids = register_ir_schema(&mut stores);

        let groups = vec![
            LinkedFieldGroup {
                kind: LinkedFieldKind::Tuple,
                instance: 2,
                field_indices: vec![5, 6, 7],
                alignment: 4,
                size: 9,
            },
            LinkedFieldGroup {
                kind: LinkedFieldKind::Tuple,
                instance: 0,
                field_indices: vec![1],
                alignment: 8,
                size: 16,
            },
        ];

        let host = Record::new(stores.vector_buffer(16));
        materialize_field_groups(&mut stores, &host, 0, &groups);

        let v = host.field_recvec(0, ds::LFG_STRIDE);
        assert_eq!(v.len(&stores), 2);

        let g0 = v.get(0, &stores);
        assert_eq!(g0.field_int(&stores, ds::LFG_KIND), 0); // Tuple
        assert_eq!(g0.field_int(&stores, ds::LFG_INSTANCE), 2);
        assert_eq!(g0.field_int(&stores, ds::LFG_ALIGNMENT), 4);
        assert_eq!(g0.field_int(&stores, ds::LFG_SIZE), 9);
        let fi = g0.field_recvec(ds::LFG_FIELD_INDICES, ds::INT_STRIDE);
        assert_eq!(fi.len(&stores), 3);
        assert_eq!(fi.get(2, &stores).field_int(&stores, 0), 7);

        let g1 = v.get(1, &stores);
        assert_eq!(g1.field_int(&stores, ds::LFG_KIND), 0); // Tuple
        assert_eq!(g1.field_int(&stores, ds::LFG_SIZE), 16);
    }

    /// Capstone: materialize the whole real `default/` stdlib `Data` into a
    /// store and verify the structure survives — every definition's name, its
    /// attribute count, and its `Function` variable count round-trip.  This
    /// exercises every Node/TypeT variant and every struct on real IR (the
    /// strongest arc B write-path validation short of a store→native reader).
    #[test]
    fn materialize_whole_stdlib_smoke() {
        let mut p = crate::parser::Parser::new();
        p.parse_dir("default", true, false)
            .expect("parse default/ stdlib");
        let data = p.data;
        assert!(
            data.definitions.len() > 100,
            "stdlib should have many definitions, got {}",
            data.definitions.len()
        );

        let mut ir = Stores::new();
        let _ids = register_ir_schema(&mut ir);
        let root = materialize_data(&mut ir, &data);

        let r = Record::new(root);
        assert_eq!(r.field_int(&ir, ds::DATA_SOURCE), i64::from(data.source));
        let defs = r.field_recvec(ds::DATA_DEFINITIONS, ds::DEFINITION_STRIDE);
        assert_eq!(defs.len(&ir) as usize, data.definitions.len());

        let mut saw_attrs = false;
        let mut saw_vars = false;
        for (i, d) in data.definitions.iter().enumerate() {
            let dr = defs.get(i as u32, &ir);
            assert_eq!(dr.field_str(&ir, ds::DEF_NAME), d.name, "def {i} name");

            let attrs = dr.field_recvec(ds::DEF_ATTRIBUTES, ds::ATTRIBUTE_STRIDE);
            assert_eq!(
                attrs.len(&ir) as usize,
                d.attributes.len(),
                "def {i} ({}) attribute count",
                d.name
            );
            saw_attrs |= !d.attributes.is_empty();

            let br = r
                .field_recvec(ds::DATA_BODIES, ds::BODY_STRIDE)
                .get(i as u32, &ir);
            let vars = br.field_recvec(ds::BODY_VARIABLES + ds::FN_VARIABLES, ds::VARIABLE_STRIDE);
            assert_eq!(
                vars.len(&ir) as usize,
                data.bodies[i].variables.snapshot_len(),
                "def {i} ({}) variable count",
                d.name
            );
            saw_vars |= data.bodies[i].variables.snapshot_len() > 0;
        }
        assert!(saw_attrs, "some stdlib def should have attributes");
        assert!(saw_vars, "some stdlib def should have variables");
    }

    /// @PLN11 D2a step 2 — materialize the real stdlib's database type schema
    /// (`Stores.types`) into a `vector<DbType>` and verify it structurally:
    /// the type count round-trips, every `DbType` name matches, and each
    /// `Parts::Struct`'s field count survives.  (Full field-equivalence is the
    /// step-3 `read_schema` job.)
    #[test]
    fn materialize_stdlib_schema_smoke() {
        use crate::database::Parts;

        let mut p = crate::parser::Parser::new();
        p.parse_dir("default", true, false)
            .expect("parse default/ stdlib");
        let schema = &p.database.types;
        assert!(
            schema.len() > 50,
            "stdlib schema should have many types, got {}",
            schema.len()
        );

        let mut ir = Stores::new();
        let _ids = register_ir_schema(&mut ir);
        let host = Record::new(ir.vector_buffer(16));
        materialize_schema(&mut ir, &host, 0, schema);

        let dst = host.field_recvec(0, ds::DBTYPE_STRIDE);
        assert_eq!(dst.len(&ir) as usize, schema.len(), "type count");

        let mut saw_struct = false;
        for (i, t) in schema.iter().enumerate() {
            let r = dst.get(i as u32, &ir);
            assert_eq!(r.field_str(&ir, ds::DBTYPE_NAME), t.name, "type {i} name");
            if let Parts::Struct(fields) = &t.parts {
                let pr = r
                    .field_recvec(ds::DBTYPE_PARTS, ds::DBPARTS_STRIDE)
                    .get(0, &ir);
                assert_eq!(pr.discriminant(&ir), ds::PT_STRUCT, "type {i} parts disc");
                let fv = pr.field_recvec(ds::PTSTRUCT_FIELDS, ds::DBFIELD_STRIDE);
                assert_eq!(
                    fv.len(&ir) as usize,
                    fields.len(),
                    "type {i} ({}) field count",
                    t.name
                );
                saw_struct = true;
            }
        }
        assert!(saw_struct, "stdlib schema should have struct types");
    }
}
