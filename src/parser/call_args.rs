// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! What a call hands its callee and takes back: each argument converted and validated
//! against its parameter, the defaults filled in, and the dependencies a result carries —
//! which caller frame a returned view borrows from, what a fn-ref value publishes.

use super::{
    ConstHandOff, Deps, Level, Parser, Position, Type, Value, diagnostic_format, v_block, v_set,
};
use crate::data::Attribute;
use std::collections::BTreeSet;

impl Parser {
    /// Two operands, each a value of the same plain enum (a `&E` included); a `never` operand
    /// is a value of the other's enum (`@FR-C-Never`).
    fn one_plain_enum(types: &[Type]) -> bool {
        let plain = |t: &Type| match t.peel_link().base() {
            Type::Enum(d, false, _) => Some(*d),
            _ => None,
        };
        let never = |t: &Type| matches!(t.base(), Type::Never);
        types.len() == 2
            && match (plain(&types[0]), plain(&types[1])) {
                (Some(l), Some(r)) => l == r,
                (Some(_), None) => never(&types[1]),
                (None, Some(_)) => never(&types[0]),
                (None, None) => false,
            }
    }

    /// Convert and validate each positional argument for a call.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(super) fn process_call_args(
        &mut self,
        d_nr: u32,
        list: &[Value],
        types: &[Type],
        all_types: &mut [Type],
        report: bool,
        arg_pos: &[Position],
    ) -> Vec<Value> {
        let mut actual = Vec::new();
        // loft#2146 — an overload trial converts arguments too; only the call built from THIS
        // conversion takes its store-backs.
        self.pending_arg_pres.clear();
        self.pending_arg_posts.clear();
        if types.is_empty() {
            return actual;
        }
        // `@FR-F-Arity` — a compiler-inserted slot (a record's `__retbuf`, a text return's
        // buffer) is not a user parameter: an argument past the declared ones is too many,
        // never a fill of the hidden buffer.  Counted as a parameter, `txt("a", "b", "c")`
        // handed `"c"` to `txt`'s text buffer and answered `ab` in silence, and a record
        // return's extra argument was refused as a type mismatch on the buffer.
        // A compiler-built call (an enum-variant dispatcher forwarding its own buffer) does
        // fill the hidden slot, and with a buffer variable: that is the one extra argument a
        // hidden slot takes.
        let attrs = self.data.def(d_nr).attributes();
        let overfilled = list.len() > attrs.len()
            || list.iter().enumerate().any(|(i, arg)| {
                attrs[i].hidden
                    && !matches!(arg.unspan(), Value::Var(v)
                        if *v < self.vars.count() && self.vars.label(*v).starts_with("__"))
            });
        if overfilled {
            if report {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Too many parameters for {}",
                    self.data.user_facing_name(d_nr)
                );
            }
            return actual;
        }
        // @PLN102 gate-2 (N-Store) at the CALL-ARG site — constant across the args: the callee
        // name (for the diagnostic) and whether the call-arg check applies. Null-transparent fns
        // (`min`/`max`/`clamp`/`abs`/… — `is_null_transparent`) PROPAGATE null via a runtime guard
        // (`wrap_null_transparent`), so a nullable arg into their non-null param is intentional, not
        // an unsound store — exempt them (operators already dodge this path via the nullable-op swap).
        // A specialisation of an overload set (`<name>__dyn_<spelling>`, `<name>__sel_…`,
        // @PLN162) stands for the call the author wrote: it is named, and exempted, as the name
        // it dispatches — never by the compiler's own spelling of it.
        let original = self.data.def(d_nr).original_name().clone();
        let callee_name = if self.data.def(d_nr).synthetic == Some("dynamic_dispatcher") {
            original
                .split_once("__dyn_")
                .or_else(|| original.split_once("__sel_"))
                .map_or_else(|| original.clone(), |(set, _)| set.to_string())
        } else {
            // An operator's key shows as its form (`@FR-Op-Name`): `compare`, never `#compare`.
            crate::data::Data::form_of_key(&original).to_string()
        };
        let callarg_nstore =
            crate::keys::callarg_nstore_enabled() && !Self::is_null_transparent(&callee_name);
        for (nr, a_code) in list.iter().enumerate() {
            let tp = self.data.attr_type(d_nr, nr);
            let Some(actual_type) = types.get(nr) else {
                continue;
            };
            let mut actual_code = a_code.clone();
            // `@C183` — a present head-node local handed to a `&` parameter links its field, as
            // every head-node local's link does: the overload was picked on the record's type,
            // and `convert` links a `&τ` to the payload of the slot (`__nullable<S>` into `&S`)
            // and a `&τ?` to the slot itself, which the callee may write absent.
            // A LINK-WORD slot's read is already its record (`@C182`), so a `&τ` hand-on of it
            // keeps the record's type: read as `τ?` it was taken for a value that may be null.
            // So does a struct-enum's child slot, whose read names the variant record.
            let mut slot_tp = actual_type.clone();
            let actual_type = if matches!(tp.base(), Type::RefVar(_))
                && self
                    .head_cell_unnarrow(&mut actual_code, &mut slot_tp)
                    .is_some()
                && !(matches!(tp.base(), Type::RefVar(inner) if !inner.is_optional())
                    && (self.link_word_elem_kt(&slot_tp).is_some()
                        || self.struct_enum_child_slot(&slot_tp)))
            {
                &slot_tp
            } else {
                actual_type
            };
            if let (Type::Vector(to_tp, _), Type::Vector(a_tp, _)) = (&tp, actual_type)
                && a_tp.is_unknown()
                && !to_tp.is_unknown()
            {
                self.change_var(&actual_code, &tp);
                actual.push(actual_code);
                continue;
            }
            // empty `[]` literal → create temp vector where parameter type is known.
            if matches!(&actual_code, Value::Insert(ops) if ops.len() <= 1)
                && let Type::Vector(elm_tp, dep) = &tp
            {
                let vec = self.create_unique("vec", &Type::Vector(elm_tp.clone(), dep.clone()));
                let mut ls = self.vector_db(elm_tp, vec);
                ls.push(Value::Var(vec));
                actual.push(v_block(ls, tp.clone(), "empty_vector_arg"));
                all_types[nr] = tp.clone();
                continue;
            }
            // … and at a KEYED parameter, the empty collection its concrete spelling builds
            // (`f([])` at a `hash<K[k]>` mints a `__kvb_N` store, loft#703).  A generic's
            // parameter learns it is keyed only here (`fold(v, [], add)` binds `U` from
            // `add`), and without this arm the `[]` reached the callee as a bare `null`: the
            // interpreter looped in the instance and `--native` did not compile (E0308), where
            // a typed empty local passed in its place was right.
            if matches!(&actual_code, Value::Insert(ops) if ops.len() <= 1)
                && crate::parser::vectors::is_keyed(&tp)
                && let Some(kt) = self.keyed_known_type(&tp)
            {
                let kvb = self.vars.work_keyed(&tp.without_deps(), &mut self.lexer);
                let ls = vec![
                    v_set(kvb, Value::Null),
                    self.cl("OpDatabase", &[Value::Var(kvb), Value::Int(i32::from(kt))]),
                    Value::Var(kvb),
                ];
                actual.push(v_block(ls, tp.clone(), "empty_vector_arg"));
                all_types[nr] = tp.clone();
                continue;
            }
            // L4: reject non-variable expressions passed to `&` parameters (except &text
            // which has its own work-text copy handling in convert()).  The `&` modifier
            // means "mutations propagate back to the caller" — passing a literal means
            // the mutations are silently discarded, which is almost certainly a bug.
            // also accept "addressable" expressions — vector element access
            // (`v[i]`), field access (`s.field`), and chains thereof — since these
            // produce a DbRef into existing mutable storage.
            // @FR-B-Ref-Lvalue — a SCALAR field or element is a place too, and a `&` parameter
            // links to it through the lowering the `&` bind uses (`scalar_place_ref`, in
            // `convert`) — except a narrow integer store place, which no link can honour yet
            // (D-bind-39), refused here in the bind's own words.
            // A heap member of a tuple local handed to a `&` parameter: the local is built as its
            // record, whose field the parameter then links (`record_heap_member_link`).
            if matches!(tp.base(), Type::RefVar(_))
                && let Some((setup, call, tail)) = Self::peel_place_ref_call(&actual_code)
            {
                if !self.first_pass
                    && !self
                        .data
                        .def(d_nr)
                        .attributes()
                        .get(nr)
                        .is_some_and(|a| a.value_const)
                    && self.call_is_const_place_ref(&call)
                {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Cannot pass a `const &` return place to mutable `&` parameter '{}' — \
                         declare the parameter `const &` or pass a local copy",
                        self.data.attr_name(d_nr, nr)
                    );
                }
                self.pending_arg_pres.extend(setup);
                actual_code = tail;
            }
            if matches!(tp.base(), Type::RefVar(_))
                && let Value::TupleGet(t, i) = actual_code.unspan()
            {
                self.record_heap_member_link(*t, *i);
            }
            if report
                && (self.data.def(d_nr).attributes().get(nr)).is_some_and(Attribute::takes_member)
            {
                self.hand_over_link(&mut actual_code);
            }
            let scalar_place = matches!(tp.base(), Type::RefVar(inner) if crate::data::is_scalar(inner))
                && !matches!(actual_code.unspan(), Value::Var(_))
                && Self::is_amp_place(&actual_code, &self.data);
            // loft#1602 — a `&text` parameter handed a text FIELD or ELEMENT.  A text place is a
            // string record in a store, and a `&text` parameter today reaches only a text
            // variable, so `convert` would hand the callee a work copy and drop its write.
            // `(B-Ref-Reshape)`: refuse a link that cannot be honoured rather than downgrade it
            // to a copy.  A text that is no place (a literal, a computed text, a constant's) is
            // refused below, as any other `&` argument that is no place is (loft#2876).
            // @PLN167 C3 — the parameter links that place: the argument is the slot's `DbRef`
            // (the place a `&` bind of it takes), and after pass 2 the call is pointed at the
            // callee's STORE instance, whose parameter reads and writes through the field ops
            // (`store_text.rs`).  The stack instance is the function as written.
            if matches!(tp.base(), Type::RefVar(inner) if matches!(inner.base(), Type::Text(_)))
                && self.is_text_place(&actual_code)
                && let Some(place) = self.scalar_place_ref(&actual_code)
            {
                self.store_text_args = true;
                actual.push(place);
                all_types[nr] = tp.clone();
                continue;
            }
            // A tuple member no link can honour: refused by name rather than handed a work copy
            // that would drop the callee's write (`(B-Ref-Reshape)`, as the `&` bind of the same
            // member refuses).
            if matches!(tp.base(), Type::RefVar(_))
                && let Value::TupleGet(t, i) = actual_code.unspan()
                && let Err(elem) = self.linkable_tuple_member(*t, *i)
            {
                let (t, i) = (*t, *i);
                self.refuse_tuple_member_link(t, &elem, i);
                if !self.first_pass {
                    actual.push(actual_code);
                    continue;
                }
            }
            // `@FR-B-Ref-Source` — a binder handed whole to a `&` parameter: no link is made of
            // it, as a bind makes none.
            if report
                && matches!(tp.base(), Type::RefVar(_))
                && !self
                    .data
                    .def(d_nr)
                    .attributes
                    .get(nr)
                    .is_some_and(|a| a.value_const)
                && let Value::Var(v) = actual_code.unspan()
            {
                let param = self.data.attr_name(d_nr, nr).clone();
                let how = if param == "self" {
                    crate::parser::binder_assign::LinkOf::Receiver {
                        callee: callee_name.clone(),
                    }
                } else {
                    crate::parser::binder_assign::LinkOf::Arg {
                        callee: callee_name.clone(),
                        param,
                    }
                };
                let at = arg_pos.get(nr).copied().unwrap_or(*self.lexer.pos());
                if self.refuse_binder_link(*v, &how, &at) {
                    actual.push(actual_code);
                    continue;
                }
            }
            // @PLN236 value-or-place census: a binder handed to a `&` parameter.
            if !self.first_pass
                && crate::vp_census::on()
                && matches!(tp.base(), Type::RefVar(_))
                && let Value::Var(v) = actual_code.unspan()
                && let Some(binder) = self.vp_binder(*v)
                && binder != "linkparam"
            {
                let detail = if self.data.attr_name(d_nr, nr) == "self" {
                    "receiver"
                } else {
                    "arg"
                };
                self.vp_report(&format!("link-of:{binder}"), *v, detail);
            }
            if matches!(tp.base(), Type::RefVar(_))
                && !self.first_pass
                && !self
                    .data
                    .def(d_nr)
                    .attributes()
                    .get(nr)
                    .is_some_and(|a| a.value_const)
                && matches!(actual_code.unspan(), Value::Call(cd, _)
                    if (*cd as usize) < self.data.definitions.len()
                        && self.data.def(*cd).returned_ref
                        && self.data.def(*cd).returned_const)
            {
                // @FR-B-RefType-Return, @FR-Const-Value — a `-> const &T` place cannot be handed
                // to a mutable `&T` parameter.
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Cannot pass a `const &` return place to mutable `&` parameter '{}' — \
                     declare the parameter `const &` or pass a local copy",
                    self.data.attr_name(d_nr, nr)
                );
            }
            let callref_place = matches!(&actual_code.unspan(), Value::CallRef(v, _)
                if self.vars.tp(*v).function_consts().is_some_and(crate::data::ConstParams::ret_ref));
            // `@FR-F-ParamRef`, `@FR-H-WriteLocked-Static` — a `&` argument is a place of the
            // caller, a text one too: a text literal, a call's text and a constant's text are
            // refused, never handed a work copy whose write nobody reads (loft#2876).  A text
            // place — a field or element read off one, a store-text link, a tuple local's
            // member — is linked (`is_amp_place`, the `&` bind's own test).
            if let Type::RefVar(inner) = &tp
                && !(matches!(inner.as_ref(), Type::Text(_))
                    && Self::is_amp_place(&actual_code, &self.data))
                && !matches!(&actual_code, Value::Var(_))
                && !scalar_place
                && !callref_place
                && !Self::is_addressable(&actual_code, &self.data)
                && !self.place_in_a_capture(&actual_code)
                // A closure's capture is the variable it names (`@FR-L-CapHeap`), read whole out
                // of the record: a place, as the variable is outside the closure (P17-G6).  A
                // NULLABLE pointee is refused below, with its reason.
                && (!self.reads_a_capture_whole(&actual_code)
                    || matches!(inner.as_ref(), Type::Optional(_)))
                && !Self::stored_tuple_dest(&actual_code)
                    .is_some_and(|d| d.is_place_read(&self.data))
                // @PLN219 — an out-of-line field is a place a slot parameter links.
                && !(self.out_of_line_place(&actual_code).is_some()
                    && self.data.slot_link_def(&tp).is_some())
            {
                // Defer on pass 1 (#375): a field access on a struct whose
                // layout is not yet finalised — because one of its fields is a
                // forward / cross-package reference still resolving — lowers to
                // `Null` here, which is not addressable.  Erroring now would
                // abort pass 1 before the type resolves; on pass 2 the layout is
                // complete and the access lowers to `OpGetField` (addressable),
                // so the check passes.  A genuine literal-to-`&` is still an
                // error: it is non-addressable on pass 2 too, where this fires.
                let tuple_param = match inner.base() {
                    Type::Tuple(_) => true,
                    Type::Reference(t, _) => self.data.def(*t).name().starts_with("__tuple<"),
                    _ => false,
                };
                if self.first_pass {
                } else if tuple_param {
                    self.refuse_tuple_value_link();
                } else if self.reads_a_capture_whole(&actual_code) {
                    // `@FR-L-CapHeap`, @C185 — a whole write into a nullable place gives it a
                    // fresh record, which would land in the closure's slot and not in the
                    // variable outside: the closure shares the record the variable held at the
                    // build, and there was none.
                    let callee = self.data.def(d_nr).original_name();
                    let param = self.data.attr_name(d_nr, nr);
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a captured variable cannot be passed to the nullable `&` parameter \
                         `{param}` of `{callee}` inside its closure — `{callee}` may give it a \
                         new record, which the variable outside the closure would not hold; \
                         pass it outside the closure, or give it a record before the closure \
                         is built"
                    );
                } else {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Cannot pass a literal or expression to a '&' parameter — \
                         assign to a variable first"
                    );
                }
                actual.push(actual_code);
                continue;
            }
            if actual_type.is_unknown() && matches!(&tp, Type::Vector(_, _)) {
                self.change_var(&actual_code, &tp);
                actual.push(actual_code);
                continue;
            }
            // @PLN102 gate-2 (N-Store) at the CALL-ARG site — the last store site the teeth did
            // not cover (converges with the earlier routing-feedback f4 fix). `convert` below
            // leniently peels an `Optional`, so a nullable `τ?` (or a bare `null` under DN1) bound
            // silently into a non-null PARAMETER. Run the same `n_store_violation` check here
            // (identical Phase-1 warn/error split) so the param binding is held to the same rule as
            // an assignment / field / return. On a hard error (a narrow-width param) skip
            // `convert`'s generic diagnostic; otherwise fall through and let `convert` peel it.
            // The position anchors to the argument's own span (nstore-position-fix.md) so a TAIL
            // call reports at the call, not the next line.
            // loft#1540, C124 — a value-const value reaches a `&` parameter never and a plain
            // record or collection parameter only when it is `const`; the question and its
            // wording live in `report_const_argument`, shared with a function reference's call
            // and a builtin's callback.
            // An OP is exempt: it is a primitive only the standard library's own bodies call,
            // where `const` on a parameter means an immediate operand in the bytecode
            // (`Data::add_op`), not a read-only borrow; the stdlib's `pub fn` wrapper around it
            // carries the signature a program is judged by.
            let callee_is_op = self.data.def(d_nr).is_operator();
            if report && !self.first_pass && !callee_is_op {
                if nr == 0 {
                    self.note_list_call(d_nr, &actual_code, actual_type);
                }
                let attr = self.data.def(d_nr).attributes().get(nr);
                let param_const = attr.is_some_and(|a| a.value_const);
                let param = attr.map(|a| a.name.clone());
                self.report_const_argument(
                    &actual_code,
                    &tp,
                    param_const,
                    ConstHandOff::Declared {
                        callee: &callee_name,
                        nr,
                        param: param.as_deref(),
                    },
                );
            }
            // @FR-N-Store — the parameter is a slot when this binding is REPORTED and the callee
            // is not null-transparent; an overload TRIAL (`!report`) and a null-transparent
            // callee (`abs(x)` propagates the null through a runtime guard) only test the fit.
            // @PLN204 — a 64-bit caller's argument for a 32-bit library's parameter.
            let narrowed = self.width32_call_argument(&mut actual_code, actual_type, &tp, d_nr);
            let actual_type = narrowed.as_ref().unwrap_or(actual_type);
            // The argument's own span, else its first token (`arg_pos`, captured in
            // `parse_call`): a local read carries no span, and the cursor has moved to `)`.
            let arg_at = actual_code
                .span_pos()
                .copied()
                .or_else(|| arg_pos.get(nr).copied());
            // A scalar PLACE is linked, not stored, so @FR-N-Store's "a nullable value becomes
            // null there" does not describe it, and its cure (`?`) would turn the place into a
            // value.  What can go wrong is that the element is absent: a link to an absent place
            // reads null (@C80), so a callee whose `&τ` is non-null would see one.
            let linked_place = scalar_place && report && !self.first_pass;
            if linked_place
                && matches!(actual_type, Type::Optional(_))
                && matches!(tp.base(), Type::RefVar(pointee) if !matches!(pointee.as_ref(), Type::Optional(_)))
            {
                let msg = diagnostic_format(
                    Level::Warning,
                    format_args!(
                        "the element handed to parameter {} of `{callee_name}` may not exist, and \
                         the parameter is the non-null `{}` — a link to an absent element reads \
                         null; guard the index (`if i < len(v)`) or declare the parameter `{}?`",
                        nr + 1,
                        tp.source_name(&self.data),
                        tp.source_name(&self.data),
                    ),
                );
                self.nstore_diag(arg_at.as_ref(), Level::Warning, &msg);
            }
            let accepted = if report && callarg_nstore && !linked_place {
                self.convert_store(
                    &mut actual_code,
                    actual_type,
                    &tp,
                    &format!("parameter {} of `{callee_name}`", nr + 1),
                    arg_at.as_ref(),
                )
            } else {
                // `@FR-Op-EnumNum` — the standard library orders and compares two values of one
                // plain enum through their variant numbers: the program wrote no integer.
                let asked = self.enum_number_asked;
                self.enum_number_asked |=
                    self.data.def(d_nr).name().starts_with("Op") && Self::one_plain_enum(types);
                let accepted = self.convert_admitting(&mut actual_code, actual_type, &tp);
                self.enum_number_asked = asked;
                accepted
            };
            if accepted && report {
                let pos = arg_pos
                    .get(nr)
                    .copied()
                    .unwrap_or_else(|| *self.lexer.pos());
                self.refuse_variant_for_compound_param(
                    d_nr,
                    nr,
                    &actual_code,
                    actual_type,
                    &tp,
                    &pos,
                );
            }
            // loft#1729, @FR-R-Const — a top-level constant's use site is a VIEW of the
            // write-locked constant store, and a callee that writes its by-value parameter
            // writes through it: `(R-Const)` makes that hand-off B-Copy's copy.
            if accepted
                && self.constant_arg_needs_copy(d_nr, nr, &actual_code, &tp)
                && !matches!(tp.base(), Type::Vector(_, _))
            {
                // A record read out of the constant (`bump(PTS[0])`): bound to a temp of the
                // caller's that owns its store, which the element copy fills (`bind_lowering`'s
                // F4: no deps, a projection of the constant), and handed to the callee.
                let param = tp.base().without_deps();
                let tmp = self.create_unique("__blk_val", &param);
                if tmp != u16::MAX {
                    self.vars.defined(tmp);
                    let read = std::mem::replace(&mut actual_code, Value::Null);
                    actual_code = v_block(
                        vec![v_set(tmp, read), Value::Var(tmp)],
                        param,
                        "Record copy",
                    );
                }
            } else if accepted && self.constant_arg_needs_copy(d_nr, nr, &actual_code, &tp) {
                let param = tp.base().without_deps();
                let tmp = self.materialize_collection_value(&mut actual_code, &param);
                // A VALUE, typed by the temp's own deps — the buffer the copy lives in — the
                // way a vector literal argument is a `Vector` block naming its buffer.  A bare
                // `Insert` gave the scope pass no owner for that buffer inside an `assert`'s
                // lazily built message, and it placed the buffer's free before its allocation.
                if tmp != u16::MAX
                    && let Value::Insert(ops) = &mut actual_code
                {
                    let ops = std::mem::take(ops);
                    actual_code = v_block(ops, self.vars.tp(tmp).clone(), "Vector");
                }
            }
            if !accepted {
                if report {
                    let context = format!(
                        "argument {} of call to {}",
                        nr + 1,
                        crate::data::Data::form_of_key(&self.data.def(d_nr).original_name())
                    );
                    // `arg_pos[nr]` is the argument's start, captured in
                    // `parse_call`; the lexer cursor has drifted to `)` / `,`.
                    // Synthetic / reordered call paths pass an empty slice and
                    // fall back to the cursor.
                    let pos = arg_pos
                        .get(nr)
                        .copied()
                        .unwrap_or_else(|| *self.lexer.pos());
                    // loft#1008 — a `both`/`self` METHOD is registered only as
                    // `t_<len><Type>_<name>`, so its bare name has no value to bind. In a
                    // fn-ref ARGUMENT position it survives as an untyped placeholder and this
                    // site reported *"expected fn(P) -> integer, got null"* — a value the
                    // author wrote nowhere. Name what the argument is instead; the unknown-name
                    // sites do the same for the spellings that reach them.
                    //
                    // Reaches the `self` spelling, which arrives as a placeholder VARIABLE. A
                    // `both` one arrives as a bare `Value::Null` with no name attached, so it
                    // cannot be named HERE — it is reported at the bare-name site in
                    // `objects.rs` instead, where the name is still in hand, and both
                    // receivers now give the same message.
                    let method_arg = if matches!(tp, Type::Function(..))
                        && matches!(actual_type, Type::Null | Type::Unknown(_))
                        && let Value::Var(v) = actual_code.unspan()
                    {
                        let nm = self.vars.name(*v).to_string();
                        let recv = self.method_receivers_named(&nm);
                        if recv.is_empty() {
                            None
                        } else {
                            Some((nm, recv))
                        }
                    } else {
                        None
                    };
                    if let Some((nm, recv)) = method_arg {
                        let on = recv.join("`, `");
                        diagnostic_at!(
                            self.lexer,
                            &pos,
                            Level::Error,
                            "`{nm}` is a method on `{on}`, and a method is not a function VALUE \
                             — there is nothing to pass here. Wrap it: `|x| {{ x.{nm}(…) }}`, or \
                             declare the function with a plain first-parameter name (not \
                             `self`), which makes it a free function and a usable fn-ref"
                        );
                    } else {
                        // @C112 — a local hiding the function the author named: say so.
                        let context = match self.shadowed_function_hint(&actual_code, true) {
                            Some(hint) if matches!(tp.base(), Type::Function(..)) => {
                                format!("{context}; {hint}")
                            }
                            // A number, a flag or a character handed where text is taken
                            // (`println(i)`): the cure is a format string, which renders any of
                            // them — name it with the argument's own spelling when it is a name.
                            _ if matches!(tp.base(), Type::Text(_))
                                && matches!(
                                    actual_type.base(),
                                    Type::Integer(_)
                                        | Type::Float
                                        | Type::Single
                                        | Type::Boolean
                                        | Type::Character
                                ) =>
                            {
                                let shown = match actual_code.unspan() {
                                    Value::Var(v) => self.vars.name(*v).to_string(),
                                    _ => "…".to_string(),
                                };
                                format!(
                                    "{context} — a format string turns a value into text: \
                                     `\"{{{shown}}}\"`"
                                )
                            }
                            _ => context,
                        };
                        self.validate_convert(&context, actual_type, &tp, &pos);
                    }
                } else if !self.can_convert(actual_type, &tp) {
                    return Vec::new();
                }
            }
            // `@FR-N-Guard` — a local `&` link handed on as it is to a `&` parameter: the
            // callee may write the place, so what was proven of it ends here, under every name
            // of the place.  Its type already matches, so no conversion asks it.
            if report
                && matches!(tp.base(), Type::RefVar(_))
                && let Value::Var(v) = actual_code.unspan()
                && matches!(self.vars.tp(*v).base(), Type::RefVar(_))
            {
                let v = *v;
                self.end_proofs_of(v);
            }
            actual.push(actual_code);
        }
        actual
    }

    /// loft#663 — the caller buffer a heap-vector return is actually delivered
    /// into, for a callee whose declared return deps cannot be read yet.
    ///
    /// A vector return names its hidden `__retbuf` attribute in `returned()`'s
    /// deps, and `resolve_deps` maps that onto the buffer the call site
    /// allocated.  But while a function's OWN body is being parsed its returned
    /// type has not been re-promoted this pass, so a SELF- or MUTUALLY-recursive
    /// call reads EMPTY deps.  The receiving local then looks like a vector that
    /// owns nothing, and `vector_db` hands it a fresh backing store and repoints
    /// it — discarding the value the call had just delivered into the buffer, so
    /// `r = f(n-1); r += [x]; return r` returned only `[x]`.
    ///
    /// A body-carrying vector-returning function always has the unconditional H1
    /// `__retbuf`, and `add_defaults` has already allocated the buffer for it
    /// (that attribute's entry in `types` carries `Deps::frame1(vr)`), so when
    /// the declared deps are silent that buffer is where the value is.  A
    /// fallback only: a callee whose signature IS final resolves exactly as
    /// before.
    pub(super) fn caller_vector_retbuf_dep(&self, d_nr: u32, types: &[Type]) -> Vec<u16> {
        let attrs = self.data.def(d_nr).attributes();
        for (i, a) in attrs.iter().enumerate() {
            if !a.hidden || i >= types.len() {
                continue;
            }
            if let Type::Vector(_, dep) = &types[i]
                && !dep.is_empty()
            {
                return dep.into_iter().copied().collect();
            }
        }
        Vec::new()
    }

    // Gather depended on variables from arguments of the given called routine.
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per collection shape over the same peeled type; a split would \
                  carry `reopt` and the peel state into each part"
    )]
    pub(super) fn call_dependencies(&mut self, d_nr: u32, types: &[Type]) -> Type {
        self.data
            .trace_row_read(d_nr, "returned", "call_dependencies");
        // loft#938 — peel `Optional` before asking the shape question, and put it back on
        // the answer.  Every arm below matches a BARE shape, so a `-> vector<T>?` return
        // matched none of them and fell through the final `else { tp }`, which hands the
        // declared type back VERBATIM — with the callee's deps still in it.  Those deps are
        // ATTRIBUTE indices in callee space; read in the caller they are frame variable
        // numbers, so the result was typed as borrowing whichever caller local happened to
        // hold that number.  With two call sites the second one landed on the first's local
        // and was freed on its schedule (`gd`/`gl` both typed `["gd"]`), which is the whole
        // of the `LOFT_NULLABLE_RETBUF` blocker: values all correct, nothing leaked, and
        // only `LOFT_STRICT_STORES=1` able to see it.
        //
        // Same peel `scopes.rs` already does for the ownership question (loft#879's
        // `peel_optional` + [`Self::reopt`]); this is the dep-translation half.
        //
        // A placed callee the whole program's body sweep reads after this body has returned
        // nothing yet: its type is the declared one, without the borrows its header holds
        // (@PLN253, `walks_later`).  One read before it on the sweep, or after it on the final
        // walk, has the borrows the sweep gave it, which its final return may not
        // (`Data::swept_borrows`).
        let returned = self.data.def(d_nr).returned();
        let returned = if self.walks_later(d_nr) {
            returned.without_deps()
        } else if let Some(swept) = self.data.swept_borrows.get(&d_nr)
            && self.data.bodied_elsewhere.contains(&d_nr)
            && (self.first_pass || self.read_later(d_nr))
        {
            returned.with_deps(&crate::data::Deps::attrs(swept.clone()))
        } else {
            returned.clone()
        };
        let (declared, opt) = returned.peel_optional();
        let was_optional = opt && crate::keys::optional_dep_peel();
        let unopt = if was_optional {
            declared.clone()
        } else {
            returned.clone()
        };
        let (tp, was_refvar) = match unopt {
            Type::RefVar(inner) => (*inner, true),
            other => (other, false),
        };
        let reopt = |t: Type| {
            let wrapped = if was_refvar {
                Type::RefVar(Box::new(t))
            } else {
                t
            };
            if was_optional {
                Type::optional(wrapped)
            } else {
                wrapped
            }
        };
        // for Reference returns (structs), filter out hidden return-mechanism
        // attributes from dep resolution. The struct owns its store independently —
        // hidden return-store buffers are implementation artifacts.
        // Text/Vector returns genuinely depend on their hidden work buffers.
        let attrs = self.data.def(d_nr).attributes();
        let filter_hidden = |d: &[u16]| -> Vec<u16> {
            d.iter()
                .copied()
                .filter(|&i| (i as usize) >= attrs.len() || !attrs[i as usize].hidden)
                .collect()
        };
        if let Type::Text(d) = tp {
            reopt(Type::Text(Deps::frame(Self::resolve_deps(
                types,
                d.as_attr_indices(),
            ))))
        } else if let Type::Vector(to, d) = tp {
            // A vector return genuinely depends on its hidden retbuf (see above), so
            // an EMPTY result here means the dep could not be read — not that the
            // value owns nothing.  Fall back to the buffer this call site allocated
            // (loft#663).
            let mut dp = Self::resolve_deps(types, d.as_attr_indices());
            // Only a callee whose row is not final for this walk (`row_of`: itself, or a
            // body walked later in this pass) can have lost its dep.  A callee walked
            // before, or a monomorph of a final template, is resolved, so an empty dep
            // there is the truth and must be left alone.
            if dp.is_empty() && self.row_of(d_nr) != super::rows::Row::Final {
                dp = self.caller_vector_retbuf_dep(d_nr, types);
            }
            reopt(Type::Vector(to, Deps::frame(dp)))
        } else if let Type::Sorted(to, key, d) = tp {
            reopt(Type::Sorted(
                to,
                key,
                Deps::frame(Self::resolve_deps(types, d.as_attr_indices())),
            ))
        } else if let Type::Hash(to, key, d) = tp {
            reopt(Type::Hash(
                to,
                key,
                Deps::frame(Self::resolve_deps(types, d.as_attr_indices())),
            ))
        } else if let Type::Index(to, key, d) = tp {
            reopt(Type::Index(
                to,
                key,
                Deps::frame(Self::resolve_deps(types, d.as_attr_indices())),
            ))
        } else if let Type::Radix(to, key, d) = tp {
            reopt(Type::Radix(
                to,
                key,
                Deps::frame(Self::resolve_deps(types, d.as_attr_indices())),
            ))
        } else if !tp.is_optional()
            && let Type::Trie(to, key, d) = tp.base().clone()
        {
            reopt(Type::Trie(
                to,
                key,
                Deps::frame(Self::resolve_deps(types, d.as_attr_indices())),
            ))
        } else if let Type::Reference(to, d) = tp {
            reopt(Type::Reference(
                to,
                Deps::frame(Self::resolve_deps(
                    types,
                    &filter_hidden(d.as_attr_indices()),
                )),
            ))
        } else if let Type::Enum(to, true, d) = tp {
            reopt(Type::Enum(
                to,
                true,
                Deps::frame(Self::resolve_deps(
                    types,
                    &filter_hidden(d.as_attr_indices()),
                )),
            ))
        } else if !tp.is_optional()
            && let Type::Function(args, ret, d, consts) = tp.base()
            && !d.is_empty()
            && d.entries()
                .all(|e| matches!(e, crate::data::DepEntry::CalleeFrame(_)))
        {
            // `@FR-O-Borrow-Final` — a returned fn-ref's callee-frame note says only that the
            // result owns a closure record the callee minted (`owns_closure`); its number is a
            // callee frame variable.  The caller reads it in one form, the same on both passes,
            // in a list of its OWN: beside a local's in the arms of an `if` the two are joined.
            reopt(Type::Function(
                args.clone(),
                ret.clone(),
                Deps::frame(Deps::callee_frame_seen().to_vec()),
                *consts,
            ))
        } else {
            reopt(tp)
        }
    }

    /// @PLN85 L1 — the def→frame dep conversion for FN-REF call results.
    /// A fn-ref/lambda call's declared return type carries the CALLEE's
    /// attr-space deps (e.g. a grown hidden work-buffer's index).  Read
    /// verbatim in the caller they alias arbitrary caller attrs/frame vars —
    /// the L1 leak: a lambda's hidden-buffer index 1 read as the CALLER's
    /// attr 1 (`__retbuf`) made `ref_return` believe the CallRef tail already
    /// rode the buffer, so no delivery was emitted and the store
    /// `fn_call_ref` allocates at runtime leaked on both backends.  Convert
    /// exactly as plain calls do (`call_dependencies`): map visible-param
    /// indices through the actual argument types.
    ///
    /// **An index naming no visible argument names the CLOSURE, and `fn_var` is where the
    /// caller can reach it** (loft#1180).  Dropping those indices outright — on the stated
    /// grounds that the fn-ref ABI allocates such buffers at runtime, *"so the value arrives
    /// OWNED"* — is true of a hidden work buffer and false of `__closure`, which is the
    /// CALLER's own record.  A lambda handing back what it captured then read as owned, so
    /// the bind ADOPTED the capture and scope exit released it: the captured variable
    /// answered EMPTY from the second call onward, on both backends, with nothing saying so.
    /// This is loft#1114's sentence in a third position — *a dep dropped as uninteresting is
    /// not a dep that was never there.*
    ///
    /// Only for a fn-ref that CAPTURES, which is what `fn_var` carries: a non-capturing slot
    /// has no closure record to borrow from, so its dropped indices really are the runtime
    /// buffers and dropping them is right.  The predicate is sound HERE, where the fn-ref is
    /// a caller LOCAL whose type was inferred at the bind and whose deps therefore name the
    /// closure — it is inert one frame down, where the same slot is a parameter with a
    /// DECLARED fn-type that carries no deps whatever is passed (loft#1176 measured that).
    ///
    /// ⚠ **And only for a COLLECTION return, which is where the capture actually crosses.**
    /// A struct, record-enum or text return is materialised into a fresh copy before it
    /// leaves the callee, so `fn(i: integer) -> P { cap }` hands the caller its own record
    /// and is correct as it stands; a collection return hands back the STORE.  Without that
    /// restriction the dep is a pure over-approximation and it costs: the out-of-range index
    /// is `__closure` for `{ cap }` and `{ q.xs }` AND for `{ sr_make(k) }`, whose result is
    /// a fresh store built from a captured value, so a dep-index test alone cannot separate
    /// them and reading it as a borrow leaks every struct-returning capturing lambda —
    /// eleven stores of them in `717-closure-struct-return.loft`.
    /// `v_nr` when it holds a CAPTURING fn-ref, and `None` otherwise — the closure a
    /// [`fnref_result_type`](Self::fnref_result_type) dep can name.
    ///
    /// The fn-ref TYPE's own deps are exactly the capture question, and they mean it in this
    /// position: a caller local's fn-type was INFERRED at the bind, so a capturing lambda
    /// leaves the closure record in them and a non-capturing one leaves them empty.
    pub(super) fn capturing_fnref_var(vars: &crate::variables::Function, v_nr: u16) -> Option<u16> {
        matches!(vars.tp(v_nr).base(), Type::Function(_, _, d, ..) if !d.is_empty()).then_some(v_nr)
    }

    /// The return type a fn-ref VALUE publishes to whoever holds it — the deps a CALLER can
    /// act on, and only those.
    ///
    /// A definition's return deps are ATTR-space indices into its own parameter list, and a
    /// caller can name only the visible ones.  Of the rest exactly ONE is something the
    /// caller reaches: `__closure`, the record the caller allocated and still owns.  Every
    /// other hidden attribute — `ref_return`'s `__ref_N`, a text work buffer — is an
    /// allocation the CALLEE makes and hands over, so a return tied to it arrives owned.
    ///
    /// Publishing both as *"an index the caller cannot name"* is what made `{ cap }` and
    /// `{ sr_make(k) }` read the same downstream, and the only way to read the first as a
    /// borrow was then to read the second as one too — every struct-returning capturing
    /// lambda into a leak.  [`Argument::hidden`](crate::data::Argument::hidden) is the
    /// distinction, and its own doc already states the conclusion: *"not a user-declared
    /// parameter — should be excluded from dep propagation."*  Dropping those indices here
    /// changes nothing else, because [`fnref_result_type`](Self::fnref_result_type) drops
    /// every out-of-range index anyway; what it buys is that the one index left over means
    /// what the caller reads it to mean.
    pub(super) fn published_ret_type(&self, d_nr: u32, ret: Type) -> Type {
        let ret = self.user_spelling(d_nr, ret);
        let Some(dep) = ret.deps_ref() else {
            return ret;
        };
        let def = self.data.def(d_nr);
        // A JOIN counts as well as a plain place.  Read as OWNED, the arm that yields the
        // CAPTURE is a use-after-free the moment the caller rebinds (loft#1186's present arm,
        // and loft#1181's mechanism one shape over).  Read as a borrow, the arm that MINTS
        // still has an owner: a caller through a function value owns the answer whichever arm
        // made it (@FR-O-Opaque).  See `formal/closures-history.md` D-clo-13, @PLN150.
        let place_tail = self.tail_is_a_place(def) || self.tail_joins_with_a_place(def);
        let copies = self.answers_its_buffer(d_nr);
        let kept: Vec<u16> = dep
            .as_attr_indices()
            .iter()
            .copied()
            .filter(|a| match def.attributes().get(*a as usize) {
                // A hidden buffer is the callee's own allocation, handed over: OWNED.
                Some(at) if at.hidden => false,
                // The caller's own record — a borrow, but only where the tail READS it.
                Some(at) if at.label() == "__closure" => place_tail,
                // A visible parameter: the caller maps it through its own argument — unless
                // the body is a value body, which answers a copy of it.
                Some(_) => !copies,
                // Past the attribute list: the same closure question in a grown spelling.
                None => place_tail,
            })
            .collect();
        if kept.len() == dep.as_attr_indices().len() {
            return ret;
        }
        ret.with_deps(&crate::data::Deps::attrs(kept))
    }

    /// `@PLN239` P4 S7 — does `d_nr` answer, through a function value, a record the caller owns
    /// rather than a parameter it borrows?  A value body (`Parser::fn_value_def`) and a lambda
    /// answering a record into its return buffer do: `variants::fill_value_bodies` copies each
    /// exit that answered a parameter.  The value's type then names no parameter, so the
    /// caller owns and releases what it gets — as it does for a call through a parameter
    /// declared `fn(P) -> P`, whose type names no parameter either (`@FR-O-Opaque`).
    pub(super) fn answers_its_buffer(&self, d_nr: u32) -> bool {
        crate::variants::answers_a_copy(&self.data, d_nr)
    }

    /// Is this body's tail a PLACE — a slot, or a field / element / capture read out of one?
    ///
    /// The question [`published_ret_type`](Self::published_ret_type) asks about the closure:
    /// a tail that READS the closure hands back the captured store itself, so the caller
    /// borrows.  A tail that JOINS — a `??`, an `if`, a `match` — may hand back a fresh store
    /// on one arm and the capture on another, and the union its deps carry then names the
    /// closure for a value that is often the callee's own.  Neither static reading serves both
    /// arms: read as a borrow the minting arm leaks, read as owned the capture arm is released
    /// while its variable is still live.  Answering only for the tail that cannot join keeps
    /// the reading positive and UNDER-approximating, which is the direction every ownership
    /// proof in this file takes — a shape it cannot read keeps the behaviour it already had.
    ///
    /// Reads through the projection ops and `OpGetDbRef`, which is how a capture is read out
    /// of the closure record.
    pub(super) fn tail_is_a_place(&self, def: &crate::data::Definition) -> bool {
        self.tail_place_root(def).is_some()
    }

    /// Does this body's tail JOIN, with at least one arm a place?
    ///
    /// The `??` / `if` / `match` shape [`tail_is_a_place`](Self::tail_is_a_place) deliberately
    /// answered `false` for, back when a borrow reading leaked the minting arm.  Kept as its
    /// own question rather than folded into `tail_place_root`: that one answers *"which
    /// variable IS the tail"*, and a join has no single answer — asking it separately leaves
    /// every non-join tail reading exactly as before.
    ///
    /// Looks through the value-block wrappers a lowered `??` puts in the way, and asks only
    /// about the ARMS: a join two of whose arms mint is not this question.
    pub(super) fn tail_joins_with_a_place(&self, def: &crate::data::Definition) -> bool {
        let Value::Block(bl) = def.code() else {
            return false;
        };
        let Some(tail) = bl.operators.last() else {
            return false;
        };
        let mut node = tail.unspan();
        loop {
            match node {
                Value::Return(inner) => node = inner.unspan(),
                Value::Insert(steps) | Value::Parallel(steps) => match steps.last() {
                    Some(last) => node = last.unspan(),
                    None => return false,
                },
                Value::Block(inner) => match inner.operators.last() {
                    Some(last) => node = last.unspan(),
                    None => return false,
                },
                Value::If(_, t, e) => {
                    return self.node_place_root(t).is_some() || self.node_place_root(e).is_some();
                }
                _ => return false,
            }
        }
    }

    /// [`tail_place_root`](Self::tail_place_root) for an arbitrary node rather than a body's
    /// tail — the arm-level question [`tail_joins_with_a_place`](Self::tail_joins_with_a_place)
    /// asks.
    pub(super) fn node_place_root(&self, node: &Value) -> Option<u16> {
        let (get_field, get_vector, get_dbref) = (
            self.data.def_nr("OpGetField"),
            self.data.def_nr("OpGetVector"),
            self.data.def_nr("OpGetDbRef"),
        );
        let mut node = node.unspan();
        loop {
            match node {
                Value::Return(inner) => node = inner.unspan(),
                Value::Insert(steps) => node = steps.last()?.unspan(),
                Value::Block(bl) => node = bl.operators.last()?.unspan(),
                Value::Var(v) | Value::TupleGet(v, _) => return Some(*v),
                Value::Call(d, args) if *d == get_field || *d == get_vector || *d == get_dbref => {
                    node = args.first()?.unspan();
                }
                _ => return None,
            }
        }
    }

    /// The root variable of a PLACE tail — `None` when the tail is not a place.
    pub(super) fn tail_place_root(&self, def: &crate::data::Definition) -> Option<u16> {
        let Value::Block(bl) = def.code() else {
            return None;
        };
        let tail = bl.operators.last()?;
        let (get_field, get_vector, get_dbref) = (
            self.data.def_nr("OpGetField"),
            self.data.def_nr("OpGetVector"),
            self.data.def_nr("OpGetDbRef"),
        );
        let mut node = tail.unspan();
        loop {
            match node {
                Value::Return(inner) => node = inner.unspan(),
                // `ref_return`'s delivery wrapper: the steps that prepare a buffer, then the
                // value actually handed back.  The LAST element is the answer — a body that
                // clears a buffer and then returns a place is the shape loft#1182 names,
                // where the buffer is declared and ignored.
                Value::Insert(steps) => node = steps.last()?.unspan(),
                Value::Var(v) | Value::TupleGet(v, _) => return Some(*v),
                Value::Call(d, args) if *d == get_field || *d == get_vector || *d == get_dbref => {
                    node = args.first()?.unspan();
                }
                _ => return None,
            }
        }
    }

    pub(super) fn fnref_result_type(ret: Type, types: &[Type], fn_var: Option<u16>) -> Type {
        let visible = |d: &Deps| Deps::frame(Self::resolve_deps(types, d.as_attr_indices()));
        // The CLOSURE half.  Every index left in a PUBLISHED return type that names no
        // visible argument names `__closure` — [`published_ret_type`](Self::published_ret_type)
        // drops the callee's own hidden buffers before the type ever leaves the lambda — so
        // an out-of-range index here is the caller's own record and the value is a BORROW of
        // it.  A store handed back that way is the capture itself, whatever its type:
        // `(L-CapHeap)` names struct and vector in one breath, and the caller may read it,
        // never take it.
        let borrows_closure = |d: &Deps| {
            fn_var.is_some()
                && d.as_attr_indices()
                    .iter()
                    .any(|a| *a as usize >= types.len())
        };
        // `visible`, plus the fn-ref slot when the return borrows the closure it carries.
        let through = |d: &Deps| {
            let mut out = Self::resolve_deps(types, d.as_attr_indices());
            if borrows_closure(d)
                && let Some(v) = fn_var
                && !out.contains(&v)
            {
                out.push(v);
            }
            Deps::frame(out)
        };
        // Which shapes carry a borrow list is `Type::deps_ref` / `Type::with_deps`'s
        // question (@FR-O-Deps: one fact, read everywhere), so it is asked there rather than
        // restated as a list of variants here.  The list this replaces named four — text,
        // vector, record, record enum — and a KEYED collection or a nullable return fell
        // through it with the callee's ATTRIBUTE indices still in place, which the caller
        // then read as its own frame variables: `r = if c { h(bag) } else { d }` with
        // `h = fn(q: Bag) -> hash<K[k]> { q.m }` unioned attribute 0 (`q`) into a frame-space
        // list — the debug-assertions gate's "dep-space violation" (loft#1335), and in a
        // release build a borrow of whatever caller variable happens to be number 0.
        match ret {
            // Text is COPIED out through a work buffer rather than handed back, so the
            // caller's value is its own however the callee reached it — under `?` too.
            other if matches!(other.base(), Type::Text(_)) => match other.borrow_deps() {
                Some(d) => other.rewrap_deps(&visible(&d)),
                None => other,
            },
            // A tuple has no list of its own: each element is a return in its own right.
            Type::Tuple(elems) => Type::Tuple(
                elems
                    .into_iter()
                    .map(|e| Self::fnref_result_type(e, types, fn_var))
                    .collect(),
            ),
            // Every other kind that borrows — vector, struct, enum, the five keyed
            // collections, a fn-ref, and an `Optional`/`RefVar` over any of them — is asked
            // through `borrow_deps`, which is where "what does this type borrow?" is
            // answered and which peels a `Rewritten` wrapper on the way.
            // Enforces @FR-O-Move: *if the return borrows a parameter, the return type
            // records it* — recorded in the callee's space, and mapped into the caller's here.
            // The hand-written list this replaces named four shapes, so a keyed return
            // (`fn(q: Bag) -> hash<K[k]> { q.m }`) reached the caller with the callee's
            // ATTRIBUTE indices still in it: read in the caller's frame they name whichever
            // local holds that number, and a branch join over such an arm unioned attr-space
            // with frame-space deps (the debug-assertions gate's `dep-space violation`,
            // loft#1335).  `call_dependencies` is the named-call twin, and loft#938 was the
            // same omission there for `Optional`.
            other => match other.borrow_deps() {
                Some(d) => other.rewrap_deps(&through(&d)),
                None => other,
            },
        }
    }

    /// THE def→frame dep converter (H2 / DEPS_INVENTORY): maps the
    /// callee's ATTR-INDEX deps through the actual argument types at a
    /// call site into caller FRAME var deps.  `d` must be attr-space
    /// (callers read it via `Deps::as_attr_indices`); the result is
    /// wrapped `Deps::frame` by `call_dependencies`.
    ///
    /// The result is in the callee's order — each dep where the first attribute naming it puts
    /// it, once — so it is the same on every run.  A `HashSet` here answered its random hash
    /// order: the call's deps, a return's `Rename(…)` and the parsed image changed run to run.
    pub(super) fn resolve_deps(types: &[Type], d: &[u16]) -> Vec<u16> {
        let mut dp: Vec<u16> = Vec::new();
        for ar in d {
            if *ar as usize >= types.len() {
                continue;
            }
            // Asked through [`Type::deps_ref`], which is where "what does this type
            // borrow?" is answered, rather than re-listing the kinds that carry deps.  The
            // hand-written list this replaces was missing `Optional`, so a `τ?` argument
            // contributed nothing: a function delegating to one that borrows its argument
            // (`fn outer(a: S?, c) -> S? { inner(a, c) }`) declared an EMPTY return dep and
            // so read as returning an OWNED store.  The caller then lifted that return and
            // freed it — releasing its own record while the variable holding it was still
            // live, and answering whatever the next allocation reused (loft#1114's class,
            // and its dense twin was correct throughout).  `deps_ref` documents `Optional`
            // as dep-transparent; a second list could only agree with it by accident.
            Self::type_deps(&types[*ar as usize], &mut dp);
        }
        dp
    }

    /// What a value of `tp` borrows: its dep list, or — a TUPLE having none of its own — the
    /// deps its members carry (`fn first(p: (R, integer)) -> R { p.0 }` answers a store the
    /// argument's member borrows; read as nothing, the bind adopted that store and freed it
    /// beside its holder, `@FR-H-FreeTwice`).
    /// `LOFT_NO_TUPLE_ARG_DEPS=1` reads a tuple as borrowing nothing, as before.
    fn type_deps(tp: &Type, dp: &mut Vec<u16>) {
        if let Type::Tuple(elems) = tp.base()
            && !crate::env_once!(std::env::var_os("LOFT_NO_TUPLE_ARG_DEPS").is_some())
        {
            for e in elems {
                Self::type_deps(e, dp);
            }
        } else if let Some(ad) = tp.deps_ref() {
            for &x in ad {
                if !dp.contains(&x) {
                    dp.push(x);
                }
            }
        }
    }

    /// The pooled buffer for work-buffer attribute `a_nr` of callee `d_nr` in the current
    /// caller (`Parser::work_buffer_pool`): minted on its first use, the same variable after.
    /// `None` when no pool is open or the attribute is not a work buffer — a return buffer's
    /// contents outlive the call, so it keeps a store per site.
    pub(super) fn pooled_work_buffer(
        &mut self,
        d_nr: u32,
        a_nr: usize,
        content: &Type,
    ) -> Option<u16> {
        self.work_buffer_pool.as_ref()?;
        let attrs = self.data.def(d_nr).attributes();
        if !attrs[a_nr].work_buffer {
            return None;
        }
        let same = |a: &crate::data::Attribute| {
            a.work_buffer && matches!(a.typedef.base(), Type::Vector(c, _) if **c == *content)
        };
        let k = attrs[..a_nr].iter().filter(|a| same(a)).count();
        // Another function on the caller's cycle of calls pools apart: a buffer it shares is
        // declined whole (`admit_work_ref`), and its buffers may arrive a round after the rest,
        // so a shared pool would make the caller's buffers depend on the order of the rounds.
        // A self-call keeps the shared pool: its buffers are the caller's own, which the
        // caller's own round decides, and it takes the forwarded buffer an activation holds
        // nothing in across the call (loft#1697).
        let group = |d: u32| {
            self.work_buffer_group
                .get(d as usize)
                .copied()
                .unwrap_or(u32::MAX)
        };
        let on_cycle =
            d_nr != self.context && group(d_nr) != u32::MAX && group(d_nr) == group(self.context);
        let key = (
            self.context,
            format!("{content:?}{}", if on_cycle { " on the cycle" } else { "" }),
            k,
        );
        if let Some(&vr) = self.work_buffer_pool.as_ref()?.get(&key)
            && vr < self.vars.count()
        {
            return Some(vr);
        }
        let buf_tp = Type::Vector(Box::new(content.clone()), Deps::none());
        let vr = self.vars.work_refs(&buf_tp, &mut self.lexer);
        self.work_buffer_pool.as_mut()?.insert(key, vr);
        Some(vr)
    }

    /// `@FR-I-Break` — the flag a call hands a callee that can break the cursor it receives
    /// as its `param` (`arg`, as written): a fresh one when a loop here walks that cursor, or
    /// this function's own when it breaks its parameter by handing it on.  Each is recorded
    /// in `break_checks` for the call's wrapper (`wrap_break_checks`).  Anywhere else the break
    /// would have no loop to end: refused.
    pub(crate) fn break_flag_arg(
        &mut self,
        arg: Option<&Value>,
        fname: &str,
        param: &str,
    ) -> Value {
        let cursor = arg.and_then(|a| match *a.unspan() {
            Value::Var(v) => Some(v),
            _ => None,
        });
        let level = cursor.and_then(|v| self.vars.loop_of_cursor(v));
        self.value_left(level);
        // Handed on: `c` is this function's own parameter and it breaks it too
        // (`close_cursor_breaks`, or its type says `#break`) — pass its own flag.
        let own = cursor.filter(|_| level.is_none()).map(|v| {
            let n = format!("__brk_{}", self.vars.name(v));
            self.vars.var(crate::variables::VarName::made(&n))
        });
        if let Some(flag) = own.filter(|f| *f != u16::MAX) {
            self.break_checks.push((flag, u16::MAX));
            return Value::Var(flag);
        }
        let handed_by_pub = cursor.is_some_and(|v| self.vars.is_argument(v))
            && self.data.def(self.context).pub_visible;
        if level.is_none() && !self.first_pass && handed_by_pub {
            let here = self.data.def(self.context).display_name().to_string();
            let cure = cursor.map_or_else(String::new, |v| self.break_declaration(v));
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{fname}` can end the loop that walks `{param}` (`{param}#break`), and handing it \
                 a parameter makes the `pub` function `{here}` end its caller's loop{cure}"
            );
        } else if level.is_none() && !self.first_pass {
            let written = cursor.map_or_else(|| "c".to_string(), |v| self.vars.name(v).to_string());
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{fname}` can end the loop that walks its `{param}` (`{param}#break`), and no loop \
                 around this call walks `{written}` — call it inside `for x in {written} {{ … }}`, \
                 handing that loop's cursor"
            );
        }
        let flag = self.create_unique("__brk", &Type::Boolean);
        self.vars.defined(flag);
        if let Some(lv) = level {
            self.break_checks.push((flag, lv));
        }
        self.cl("OpCreateStack", &[Value::Var(flag)])
    }

    /// `@FR-I-Break` — a function that can end its caller's loop (it carries a hidden
    /// `__brk_<c>`) is not a value: a call through a function value hands no flag and
    /// checks none, and a function value's type cannot say it breaks.
    pub(crate) fn refuse_breaking_fn_value(&mut self, d_nr: u32) {
        if self.first_pass || d_nr == u32::MAX {
            return;
        }
        let def = self.data.def(d_nr);
        // A `#break` its parameter's type declares is in the function's type: a call through
        // the value hands the flag.  Only an inferred one is invisible there.
        let Some(param) = def
            .attributes()
            .iter()
            .filter_map(|a| a.label().strip_prefix("__brk_"))
            .find(|p| {
                let j = self.data.attr(d_nr, p);
                j == usize::MAX || !self.data.attr_type(d_nr, j).declares_break()
            })
            .map(str::to_string)
        else {
            return;
        };
        let fname = def.display_name().to_string();
        diagnostic!(
            self.lexer,
            Level::Error,
            "`{fname}` can end the loop that walks its `{param}` (`{param}#break`), and a \
             function value's type says so only when the parameter does: write its type \
             `iterator<T[#break]>`, or call `{fname}` by name inside that loop"
        );
    }

    /// `@FR-I-Break` — on pass 1, each argument that is a cursor PARAMETER of this
    /// function, handed on outside any loop of this function that walks it, is an edge for
    /// `close_cursor_breaks`: if `callee` breaks that argument, this function breaks its own.
    /// Handed the cursor of a loop here, it ends that loop: then the call leaves the assignment
    /// it stands in (`@FR-E-Asgn`).
    pub(crate) fn note_cursor_hand_on(&mut self, callee: &str, args: &[Value]) {
        if self.context == u32::MAX {
            return;
        }
        for (j, arg) in args.iter().enumerate() {
            if let Value::Var(v) = *arg.unspan()
                && self.vars.exists(v)
            {
                let level = self.vars.loop_of_cursor(v);
                if level.is_some() || self.vars.is_argument(v) {
                    self.value_may_leave(level, callee, j);
                }
            }
            if let Value::Var(v) = *arg.unspan()
                && self.vars.exists(v)
                && self.vars.is_argument(v)
                && self.vars.loop_of_cursor(v).is_none()
                && self.break_cursor(self.vars.var_name(v)).is_some()
            {
                let name = self.vars.name(v).to_string();
                self.cursor_param_edges
                    .push((self.context, name, callee.to_string(), j));
            }
        }
    }

    pub(super) fn add_defaults(
        &mut self,
        d_nr: u32,
        actual: &mut Vec<Value>,
        all_types: &mut Vec<Type>,
    ) {
        self.add_defaults_to(d_nr, usize::MAX, actual, all_types);
    }

    /// [`Self::add_defaults`] for the first `params` parameters of `d_nr`: a call through a
    /// variable fills no hidden one (`@FR-F-Default-Held`).
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(super) fn add_defaults_to(
        &mut self,
        d_nr: u32,
        params: usize,
        actual: &mut Vec<Value>,
        all_types: &mut Vec<Type>,
    ) {
        // @PLAN59 phase 2: the `__rref_N` recursive-self counter dance is
        // gone.  It existed to keep `__ref_N` numbering pass-stable so
        // `ref_return` could re-find its promoted attr BY NAME instead of
        // growing the attr count across passes.  With the signature-time
        // `__retbuf` the attr exists before any body parses and the
        // promotion re-find no longer depends on work-ref numbering.
        // The slots the caller wrote: every caller hands in its own arguments alone.
        let supplied = actual.len();
        // `@FR-I-Break` — a cursor PARAMETER handed on: recorded on pass 1.
        if self.first_pass {
            let callee = self.data.def(d_nr).name().to_string();
            let supplied_args: Vec<Value> = actual.iter().take(supplied).cloned().collect();
            self.note_cursor_hand_on(&callee, &supplied_args);
        }
        // @PLN249 B5 — a callee's trailing work buffers are handed out by Phase B
        // (`patch_callers_in`), after every body is parsed and every local promoted,
        // so its refs are numbered after the arguments Phase A adds and pooled per frame.  In
        // a whole-program build no callee has one yet while its callers parse; a callee placed
        // from its header has them already, and its calls take them there too.
        let arity = if self.filling_work_buffers {
            self.data.attributes(d_nr)
        } else {
            let attrs = self.data.def(d_nr).attributes();
            let trailing = attrs.iter().rev().take_while(|a| a.work_buffer).count();
            if trailing > 0 && crate::keys::trace_work_buffer() {
                eprintln!(
                    "[work-buffer] fn={} leaves {trailing} work buffer(s) of {} to Phase B",
                    if self.context == u32::MAX {
                        "-"
                    } else {
                        self.data.def(self.context).name()
                    },
                    self.data.def(d_nr).name()
                );
            }
            // What a caller read before the callee's body sees: its declared parameters.  So does
            // a first pass that calls a placed file's default (`reserve_late_return_buffers`).
            let declared = if self.walks_later(d_nr)
                || (self.first_pass
                    && self.data.bodied_elsewhere.contains(&d_nr)
                    && self.data.def(d_nr).label().contains("___dflt_"))
            {
                self.data
                    .declared_attrs
                    .get(&d_nr)
                    .map_or(usize::MAX, |&n| usize::from(n))
            } else {
                usize::MAX
            };
            (attrs.len() - trailing).min(declared).max(actual.len())
        }
        .min(params.max(actual.len()));
        // Extend to full parameter count so we can fill gaps from named arguments.
        while actual.len() < arity {
            actual.push(Value::Null);
            all_types.push(Type::Unknown(0));
        }
        // What a default reads for each earlier parameter: its argument, or the variable holding it.
        let mut seen: Vec<Value> = Vec::new();
        let mut held: BTreeSet<usize> = BTreeSet::new();
        {
            // Fill all missing (Null) parameter slots with defaults.
            for a_nr in 0..arity {
                seen.extend(actual[seen.len()..a_nr].iter().cloned());
                if actual[a_nr] != Value::Null {
                    continue;
                }
                let mut default = self.data.def(d_nr).attributes()[a_nr].value.clone();
                if matches!(default, Value::Call(_, _)) {
                    let own: Vec<Type> = (0..a_nr).map(|i| self.data.attr_type(d_nr, i)).collect();
                    default = self.instance_default(default, &own);
                }
                let tp = self.data.attr_type(d_nr, a_nr);
                // Arity: a slot with NO provided argument and NO explicit default is a
                // too-few-arguments error. loft's old "defaulted-null args" lenience (omit a trailing
                // arg → null/empty fill) was REMOVED (owner decision 2026-07-17): it was a footgun —
                // a real consumer hit it as both a stdlib SIGSEGV (a missing fn-typed arg fills a
                // broken `()`) and a silent-wrong (a missing scalar fills null). Skip the cases that
                // are NOT a user argument:
                //  · a NULLABLE param defaults to null (still optional);
                //  · a `= expr` default (value != Null) is filled below;
                //  · a COMPILER-inserted return slot — `hidden` (a `ref_return` out-buffer), a
                //    `__`-prefixed name (`__retbuf` / `__work_N` / `__tret`), OR an attr the RETURN
                //    VALUE depends on (a local promoted to a caller buffer, e.g. a returned view
                //    `return tv[0]` keeps the local's name, so `returned.depend()` names that index).
                // Pass 1 defers (a forward-ref `&` arg lowers to Null and only looks missing then);
                // the named-param feature made an internal Null slot normal, which lost this check.
                let (a_name, a_label, a_hidden) = {
                    let a = &self.data.def(d_nr).attributes()[a_nr];
                    (a.name.clone(), a.label().to_string(), a.hidden)
                };
                let promoted = a_hidden
                    || a_label.starts_with("__")
                    || self
                        .data
                        .def(d_nr)
                        .returned
                        .depend()
                        .contains(&(a_nr as u16));
                // A slot the caller DID write, whose expression already errored, is not a
                // missing argument.  Such an expression is poisoned to `Never` by the site
                // that reported it (@P376's rule), and it lowers to `Value::Null` because
                // there is no value to lower — which is exactly what this check reads as
                // "nothing supplied".  Reporting it again names an internal opcode and a
                // parameter the program never wrote: `v > PEUnknown` answered
                // "missing argument for parameter 'v1' of `OpLtInt`" (loft#934).
                let already_errored = matches!(all_types.get(a_nr), Some(Type::Never));
                if !self.first_pass
                    && default == Value::Null
                    && !matches!(tp, Type::Optional(_))
                    && !promoted
                    && !already_errored
                {
                    let fname = self.data.def(d_nr).display_name().to_string();
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "missing argument for parameter '{a_name}' of `{fname}` — the call supplies \
                         too few arguments (add it, or give the parameter a default `= …`)"
                    );
                    continue;
                }
                // A slot the caller WROTE is no slot to fill, even where its argument lowered to
                // `Null`: on the first pass an argument can (an element read of a local not
                // typed yet, a forward-ref `&` argument).  Handed a buffer there, it left an
                // unused work ref, flagged a caller buffer, in the frame's table; the second
                // pass has the argument's value and never comes here for it.
                if self.first_pass && a_nr < supplied && !a_hidden && !a_label.starts_with("__") {
                    continue;
                }
                // The three heap arms below allocate a caller-side BUFFER for a slot that
                // has no value of its own — a compiler-inserted return slot, or a
                // parameter left to fill.  A slot with a user `= …` default has a value,
                // so it takes the general path instead; before loft#699 these arms ran
                // for it too and asserted the default away.
                // `@FR-I-Break` — the callee can break the cursor handed at `param`: the
                // caller hands a fresh flag when a loop here walks that cursor, and `call_nr`
                // leaves that loop right after the call if the flag is set.  Anywhere else the
                // break would have no loop to end: refused.
                if let Some(param) = a_label.strip_prefix("__brk_") {
                    let j = self.data.attr(d_nr, param);
                    let arg = (j != usize::MAX).then(|| actual[j].clone());
                    let fname = self.data.def(d_nr).display_name().to_string();
                    actual[a_nr] = self.break_flag_arg(arg.as_ref(), &fname, param);
                    all_types[a_nr] = Type::RefVar(Box::new(Type::Boolean));
                    continue;
                }
                let no_default = default == Value::Null;
                if let Type::Vector(content, _) = &tp
                    && no_default
                {
                    // #306: the attr's dep list is callee-internal (attr
                    // indices); inherited verbatim it reads as CALLER var
                    // numbers and mislabels the fresh buffer a borrow.
                    let buf_tp = Type::Vector(content.clone(), Deps::none());
                    let vr = match self.pooled_work_buffer(d_nr, a_nr, content) {
                        Some(vr) => vr,
                        None => self.vars.work_refs(&buf_tp, &mut self.lexer),
                    };
                    // @PLAN51 Cluster IV: tag this work-ref so parse_code's
                    // preamble emits Set(vr, Null) regardless of vr's
                    // typedef dep list.  Without it, if-tail / recursion
                    // shapes leave vr without a first_def → slot allocator
                    // skips → codegen panics.
                    self.vars.mark_caller_hidden_buf(vr);
                    self.data.vector_def(&mut self.lexer, content);
                    all_types[a_nr] = Type::Vector(content.clone(), Deps::frame1(vr));
                    actual[a_nr] = Value::Var(vr);
                } else if let Type::Reference(content, _) = tp
                    && no_default
                {
                    // #306: strip the callee-internal dep list (see Vector arm).
                    let buf_tp = Type::Reference(content, Deps::none());
                    let vr = self.vars.work_refs(&buf_tp, &mut self.lexer);
                    self.vars.mark_caller_hidden_buf(vr);
                    all_types[a_nr] = Type::Reference(content, Deps::frame1(vr));
                    actual[a_nr] = Value::Var(vr);
                } else if let Type::Enum(content, true, _) = tp
                    && no_default
                {
                    // @P301 — struct-enums are heap records like
                    // Reference/Vector, so a struct-enum return-slot
                    // promoted to a hidden caller arg by `ref_return`
                    // (parser/control.rs) needs a pre-allocated work-ref
                    // passed in.  Without this arm the hidden param
                    // stayed `Value::Null` → emitted as `()` natively
                    // (E0308: expected DbRef, found ()).  Mirrors the
                    // Reference arm above, keeping the struct-enum
                    // discriminator in the result type.
                    // #306: strip the callee-internal dep list (see Vector arm).
                    let buf_tp = Type::Enum(content, true, Deps::none());
                    let vr = self.vars.work_refs(&buf_tp, &mut self.lexer);
                    self.vars.mark_caller_hidden_buf(vr);
                    all_types[a_nr] = Type::Enum(content, true, Deps::frame1(vr));
                    actual[a_nr] = Value::Var(vr);
                } else if let Type::RefVar(vtp) = &tp {
                    let mut ls = Vec::new();
                    let vr = if matches!(**vtp, Type::Text(_)) {
                        // Its OWN counter, like the `work_refs` retbuf arm above
                        // (loft#662): this buffer only exists once the callee's
                        // `&text` ABI does, so for a self-/forward-recursive callee
                        // it is minted on pass 2 ONLY.  Taking it from `work_text`
                        // shifted every later `__work_N` by one, and since the
                        // variable tables persist across passes by name, pass 2's
                        // format buffers then re-found pass 1's variables under the
                        // wrong roles.
                        let wv = self.vars.caller_text_buf(&mut self.lexer);
                        // clear the work buffer before each call so loop
                        // iterations start fresh (matches fn-ref path in control.rs).
                        ls.push(v_set(wv, Value::Text(String::new())));
                        if default != Value::Null
                            && if let Value::Text(t) = &default {
                                !t.is_empty()
                            } else {
                                true
                            }
                        {
                            ls.push(self.cl("OpAppendText", &[Value::Var(wv), default]));
                        }
                        wv
                    } else if self.first_pass {
                        // Defer on pass 1 (#375): this missing-slot filler runs
                        // when an arg lowered to `Null`.  A `&` field arg whose
                        // owning struct's layout is not yet finalised (a forward /
                        // cross-package field still resolving) lowers to `Null`
                        // here, so it looks like a missing parameter.  Erroring
                        // would abort pass 1; on pass 2 the access lowers to a real
                        // `OpGetField` (non-Null), this filler is skipped, and a
                        // genuinely-missing non-text `&` default still errors then.
                        0
                    } else {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Unexpected reference type {}",
                            vtp.source_name(&self.data)
                        );
                        0
                    };
                    // A var whose own type is already `RefVar(_)` HOLDS the borrow.
                    // `OpCreateStack` is how a var that OWNS its value hands out a
                    // reference to it; applied to a reference it builds a DbRef pointing
                    // at the reference SLOT, and the callee's single deref then reads that
                    // slot as the value — loft#806, a SIGSEGV in the interpreter.
                    // `--native` passes the reference by the Rust ABI and is immune, which
                    // is why the two backends disagreed instead of both crashing.
                    //
                    // `caller_text_buf` reaches such a var because it re-finds `__work_cN`
                    // by NAME, and that name can already be a `&text` PARAMETER of this
                    // function: `text_return` promotes a text local the return value
                    // depends on into a hidden caller buffer (loft#662), and the promotion
                    // persists in the var table across the pass boundary.  This is the same
                    // rule #266 states for non-text references at the argument-coercion
                    // site; that site compares TYPES, so a var already holding the wanted
                    // reference never reaches its conversion at all.  This one picks its
                    // variable by NAME, so it has to ask.
                    //
                    // Hand over the BARE variable, not a wrapper.  The interpreter already
                    // forwards a `RefVar` argument into a `RefVar` parameter without a
                    // deref (`codegen.rs` OpVarRef), and recognises that shape only as a
                    // literal `Value::Var` — wrapped
                    // in a block or an `Insert` the generic path runs instead and re-derefs.
                    // The per-call clear is not lost: a promoted buffer is cleared by the
                    // function preamble, once per invocation, and promotion only happens
                    // when the RETURN VALUE depends on the buffer, which puts its call in
                    // tail position — reached once.
                    //
                    // Restricted to the no-default case (`ls` holding only that clear).
                    // A `&text` parameter carrying a `= "…"` default needs the default
                    // WRITTEN into the buffer, which a bare var cannot express; that path
                    // keeps its existing lowering rather than trading this crash for a
                    // dropped default.  `vr == 0` is the pass-1 defer / unexpected-type
                    // sentinel from the arms above, not a variable.
                    // `ls` is exactly the buffer-clearing `Set` when the parameter has no
                    // `= "…"` default; a default adds the `OpAppendText` that writes it.
                    let only_the_clear = ls.len() == 1;
                    let holds_borrow =
                        vr != 0 && only_the_clear && matches!(self.vars.tp(vr), Type::RefVar(_));
                    if holds_borrow {
                        actual[a_nr] = Value::Var(vr);
                    } else {
                        ls.push(self.cl("OpCreateStack", &[Value::Var(vr)]));
                        actual[a_nr] = v_block(
                            ls,
                            Type::Reference(self.data.def_nr("reference"), Deps::frame1(vr)),
                            "default ref",
                        );
                    }
                    all_types[a_nr] = tp.clone();
                } else {
                    // default expressions may reference earlier
                    // parameters by `Var(N)` slots (e.g. `b: integer = a * 2`
                    // produces a tree with `Var(0)`).  Substitute those
                    // references with the caller's actual argument values
                    // so the emitted code uses the caller's scope, not
                    // the callee's (which wouldn't resolve at the call
                    // site).  Only parameters 0..a_nr are earlier; no
                    // recursion into the current or later default.
                    self.hold_read_arguments(
                        d_nr,
                        &default,
                        &mut actual[..a_nr],
                        all_types,
                        &mut seen,
                        &mut held,
                    );
                    let mut substituted = Self::substitute_param_refs(default, &seen[..a_nr]);
                    all_types[a_nr] = tp.clone();
                    // loft#699 — a default that CALLS something (the function a default
                    // needing a temporary is lowered into, or a plain `= mk()`) is stored
                    // with its user arguments only.  A call returning a heap value also
                    // takes a caller-allocated return buffer, and "caller" is THIS frame,
                    // not the signature the default was written in — so the hidden slots
                    // are filled here, once per call site, exactly as `object_init` fills
                    // them for a field default.  Left unfilled the call reached codegen a
                    // parameter short and tripped its arity assert.  The buffer is what
                    // gives the value a home, so its type is what this argument IS.
                    if let Value::Call(d, args) = &substituted
                        && args.len() < self.data.attributes(*d)
                    {
                        let (d, mut inner) = (*d, args.clone());
                        let mut inner_types = vec![Type::Unknown(0); inner.len()];
                        self.add_defaults(d, &mut inner, &mut inner_types);
                        if let Some(buf) = inner_types.get(args.len())
                            && !buf.is_unknown()
                            // (A text's buffer is a `&text`; what the call answers is a text.)
                            && !matches!(buf.base(), Type::RefVar(_))
                        {
                            all_types[a_nr] = buf.clone();
                        }
                        substituted = Value::Call(d, inner);
                    }
                    // loft#1758, `@FR-F-Default` — the default answers what the same expression
                    // written as the argument would, and a call returning a lifetime-bearing
                    // tuple hands back the BOXED `__tuple<…>` record (`boxed_tuple_return`).
                    // An argument written by hand is unboxed on its way into a tuple parameter
                    // (`convert`'s stored-tuple arm); a default's call has to take the same
                    // conversion, or the callee reads the record's DbRef as its tuple — `null`
                    // members on the interpreter, a type error under `--native`.
                    if matches!(tp.base(), Type::Tuple(_))
                        && matches!(all_types[a_nr].base(), Type::Reference(_, _))
                    {
                        let boxed = all_types[a_nr].clone();
                        self.convert(&mut substituted, &boxed, &tp);
                        all_types[a_nr] = tp.clone();
                    }
                    actual[a_nr] = substituted;
                }
            }
        }
    }

    /// `@FR-F-Default` — a default reads the ARGUMENT a call supplied, which is evaluated once: each
    /// one of `actual` that `default` names is held in a variable where it stands (`held`), and
    /// `seen` names that variable for the defaults.  A constant answers the same read again, and so
    /// does a variable, unless a later argument can write the value it holds.
    fn hold_read_arguments(
        &mut self,
        d_nr: u32,
        default: &Value,
        actual: &mut [Value],
        types: &[Type],
        seen: &mut [Value],
        held: &mut BTreeSet<usize>,
    ) {
        if self.first_pass {
            return;
        }
        for k in 0..actual.len() {
            if held.contains(&k)
                || matches!(types[k].base(), Type::Unknown(_) | Type::Never)
                || matches!(self.data.attr_type(d_nr, k).base(), Type::RefVar(_))
                || !default.any_node(&mut |n| matches!(n, Value::Var(v) if *v as usize == k))
            {
                continue;
            }
            let is_var = |v: &Value| matches!(v.unspan(), Value::Var(_));
            let settled = if is_var(&actual[k]) {
                crate::data::is_dbref(types[k].base())
                    || actual[k + 1..]
                        .iter()
                        .all(|a| is_var(a) || Self::same_when_read_again(a, &self.data))
            } else {
                Self::same_when_read_again(&actual[k], &self.data)
            };
            if settled {
                continue;
            }
            let given = std::mem::replace(&mut actual[k], Value::Null);
            (actual[k], seen[k]) = self.held_argument(given, &types[k]);
            held.insert(k);
        }
    }

    /// `given`, evaluated into a variable where it stands, and the read of that variable.  What owns
    /// a store or a text ends with the function, as its answer may view the argument.
    fn held_argument(&mut self, mut given: Value, tp: &Type) -> (Value, Value) {
        if Self::same_when_read_again(&given, &self.data) {
            return (given.clone(), given);
        }
        if let (Value::Tuple(members), Type::Tuple(tps)) = (given.unspan(), tp.base())
            && members.len() == tps.len()
        {
            let held = members
                .clone()
                .into_iter()
                .zip(tps.clone())
                .map(|(m, t)| self.held_argument(m, &t));
            let (given, seen) = held.unzip();
            return (Value::Tuple(given), Value::Tuple(seen));
        }
        // A call's tuple is read out of the record it answers, which a work ref holds already.
        if let Value::Block(bl) = given.unspan()
            && bl.name == "tuple_unbox"
            && let Some(members) = bl.operators.last().cloned()
        {
            return (given, members);
        }
        if matches!(tp.base(), Type::Text(_)) {
            let w = self.vars.work_text_p2(&mut self.lexer);
            let text = v_block(
                vec![
                    v_set(w, Value::Text(String::new())),
                    self.cl("OpAppendText", &[Value::Var(w), given]),
                    Value::Var(w),
                ],
                Type::Text(Deps::frame1(w)),
                "held argument",
            );
            return (text, Value::Var(w));
        }
        // A member of a call's answer (`mk().list`): the record is held, and read again.
        if let Value::Call(op, args) = given.unspan()
            && matches!(self.data.def(*op).name(), "OpGetField" | "OpGetVector")
            && let Some(Value::Call(made, _)) = args.first().map(Value::unspan)
            && self.data.loft_defined(*made)
            && !self.data.def(*made).returned_ref
            && self.data.def(*made).returned().depend().iter().all(|&a| {
                let attributes = self.data.def(*made).attributes();
                attributes.get(a as usize).is_some_and(|a| a.hidden)
            })
        {
            let record = self.data.def(*made).returned().without_deps();
            let (op, mut args) = (*op, args.clone());
            let mut again = args.clone();
            for a in 0..args.len() {
                let part = std::mem::replace(&mut args[a], Value::Null);
                let part_tp = if a == 0 { &record } else { &crate::data::I32 };
                (args[a], again[a]) = self.held_argument(part, part_tp);
            }
            return (Value::Call(op, args), Value::Call(op, again));
        }
        // An answer that lives in a store of this frame is viewed, one of its own is owned.
        let mut homes: Vec<u16> = tp.depend();
        if crate::data::is_dbref(tp.base()) {
            self.answer_homes(&given, &mut homes);
        }
        // A closure a call makes is owned as a record it makes is.
        let made = matches!(tp.base(), Type::Function(..))
            && matches!(given.unspan(), Value::Call(d, _) if self.data.loft_defined(*d));
        let (w, held_tp) = if made || crate::data::is_dbref(tp.base()) && homes.is_empty() {
            let w = self.vars.work_refs_p2(&tp.without_deps(), &mut self.lexer);
            self.vars.mark_inline_ref(w);
            (w, tp.with_deps(&Deps::frame1(w)))
        } else {
            let mut viewed = tp.with_deps(&Deps::frame(homes));
            // (A call in one arm of a join another arm of which is viewed is given a home.)
            self.own_joined_call_arms(&mut given, &mut viewed);
            (self.create_unique("held_arg", &viewed), viewed)
        };
        let block = v_block(vec![v_set(w, given), Value::Var(w)], held_tp, "inline ref");
        (block, Value::Var(w))
    }

    /// The variables of this frame that hold what `v` answers: the record a `??` tests, the buffer a
    /// call fills with a collection, the store a literal is built in.  A call that answers a record
    /// of its own names none.
    fn answer_homes(&self, v: &Value, homes: &mut Vec<u16>) {
        match v.unspan() {
            Value::Var(v) => homes.push(*v),
            Value::If(_, t, e) => {
                self.answer_homes(t, homes);
                self.answer_homes(e, homes);
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last() {
                    self.answer_homes(last, homes);
                }
            }
            Value::Block(bl) => {
                homes.extend(bl.result.depend().iter().copied());
                if let Some(last) = bl.operators.last() {
                    self.answer_homes(last, homes);
                }
            }
            Value::Call(d, args) if crate::use_analysis::is_projection_op(&self.data, *d) => {
                if let Some(base) = args.first() {
                    self.answer_homes(base, homes);
                }
            }
            Value::Call(d, args)
                if crate::data::is_collection(self.data.def(*d).returned().base()) =>
            {
                homes.extend(args.iter().filter_map(|a| match a.unspan() {
                    Value::Var(v) if self.vars.is_work_ref(*v) => Some(*v),
                    _ => None,
                }));
            }
            _ => {}
        }
    }

    /// Is `v` made of constants and the operators that only read?
    fn same_when_read_again(v: &Value, data: &crate::parser::Data) -> bool {
        !v.any_node(&mut |n| match n {
            Value::Null
            | Value::Int(_)
            | Value::Long(_)
            | Value::Float(_)
            | Value::Single(_)
            | Value::Boolean(_)
            | Value::Enum(..)
            | Value::Text(_)
            | Value::Span(..) => false,
            Value::Call(d, _) => !crate::pure_reuse::reads_only(data.def(*d).name()),
            _ => true,
        })
    }

    /// replace `Value::Var(from)` with `Value::Var(to)` throughout
    /// a default-expression tree.  Used by `parse_arguments` to rewrite
    /// internally-allocated slot numbers into stable argument indices
    /// before the default is stored on the function definition.
    ///
    /// Walks with [`visit_constant_vars`], the exhaustive walker, rather than a `match`
    /// of its own.  The hand-written one silently returned any shape it did not list
    /// UNCHANGED, and `Span` was one of them — so on the second pass, where the parser
    /// records positions, `b: integer = a + c` kept the CALLEE's raw slot numbers and
    /// the two passes disagreed about what the default names (loft#699).  A walker that
    /// reports refusal instead of guessing cannot develop that hole again: a shape it
    /// cannot rewrite leaves foreign indices in place, which
    /// `default_replayable_in_place` then reads as "not replayable" and lowers into a
    /// function of its own.
    pub(crate) fn remap_var_nr(mut val: Value, from: u16, to: u16) -> Value {
        crate::parser::definitions::visit_constant_vars(&mut val, &mut |v| {
            if *v == from {
                *v = to;
            }
        });
        val
    }

    /// replace `Value::Var(i)` for `i < args.len()` with `args[i]`
    /// in a default-expression tree.  Used at call sites to transplant a
    /// default's earlier-parameter references into the caller's scope.
    /// `@FR-F-Default` — a default's reference to an EARLIER parameter, `Var(n)` for
    /// `n < args.len()`, replaced by the caller's argument for it.  Through EVERY node shape
    /// (`Value::for_each_child_mut`, the exhaustive child list): a hand-kept list of five shapes
    /// left a TUPLE literal's members alone, so `t: (integer, integer) = (k, 9)` read the
    /// CALLER's `Var(0)` for `k` — `h(1)` answered `(0, 9)`, silently, and native did not
    /// compile.  A replacement is not descended into: it is the caller's expression, and its own
    /// variables are the caller's.
    pub(super) fn substitute_param_refs(mut val: Value, args: &[Value]) -> Value {
        if let Value::Var(n) = val {
            return if (n as usize) < args.len() {
                args[n as usize].clone()
            } else {
                val
            };
        }
        val.for_each_child_mut(&mut |c| {
            let child = std::mem::replace(c, Value::Null);
            *c = Self::substitute_param_refs(child, args);
        });
        val
    }
}
