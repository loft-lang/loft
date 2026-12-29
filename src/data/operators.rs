// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, operators and conversions

//! Which operator, conversion or operator form answers for the types at hand: the candidates per
//! operator, the left operand of an overload, and the keys a form and a hook are stored under.

use super::{Data, DefType, STD_SOURCE, Type, Value, holds_dbref};
use crate::lexer::Lexer;

impl Data {
    /// Assign an operator definition its op_code.
    ///
    /// Op_codes 0..N map to `fill::OPERATORS[0..N]`.  Bytecode encoding is
    /// transparent via `fill::emit_op`: codes < 255 use 1 byte, codes >= 255
    /// use 2 bytes (255 + offset).
    ///
    /// Op_code assignment runs at parse time and may legitimately exceed
    /// `fill::OPERATORS.len()` when a new opcode has just been added to
    /// `default/*.loft` and `src/fill.rs` has not yet been regenerated.  The
    /// staleness checks (`n9_generated_fill_matches_src` and
    /// `fill_rs_up_to_date` in `tests/issues.rs`) catch the drift; the
    /// runtime would index-OOB on dispatch if a stale `fill.rs` were
    /// actually executed.
    ///
    /// `@FR-R-OpPriority` — the number depends on the operator's priority (`#hot` / `#cold`,
    /// parsed before this runs): hot operators take the first slots, cold ones the last, the rest between, each
    /// class in declaration order — the slot order the `fill.rs` generator lays the tables
    /// out in, from the class sizes it recorded there (`op_layout::OP_HOT`, `OP_NORMAL`).
    /// So every route that parses `default/` numbers it the same way, and `stdlib_ops::verify`
    /// still compares the result slot by slot.
    pub fn op_code(&mut self, def_nr: u32) {
        if !self.def(def_nr).is_operator() || self.def(def_nr).op_code != u16::MAX {
            return;
        }
        let class = usize::from(self.def(def_nr).op_priority);
        let base = [
            0,
            crate::op_layout::OP_HOT,
            crate::op_layout::OP_HOT + crate::op_layout::OP_NORMAL,
        ][class];
        let code = base + self.op_next[class];
        self.op_next[class] += 1;
        self.definitions[def_nr as usize].op_code = code;
        self.operators.insert(code, def_nr);
        self.op_codes = self.op_codes.max(code + 1);
    }

    #[must_use]
    /// # Panics
    /// When an operator is searched that is currently not known.
    pub fn get_possible(&self, start: &str, lexer: &Lexer) -> &Vec<u32> {
        assert!(
            self.possible.contains_key(start),
            "Unknown operator {start} at {}",
            lexer.pos()
        );
        &self.possible[start]
    }

    /// Does the conversion `dnr` (an `OpConv…`, not a `…FromNull`) take a value of `is_type` —
    /// flattened to `check_type` for a handle or a plain enum, as [`crate::parser::Parser`]'s
    /// `convert` flattens it — into a slot of type `should`?  The one question both the
    /// implicit conversion and overload selection ask (`@FR-Disp-Applicable`: a definition
    /// takes a call when the call's own argument check would accept it).
    #[must_use]
    pub fn converts_with(
        &self,
        dnr: u32,
        check_type: &Type,
        is_type: &Type,
        should: &Type,
    ) -> bool {
        self.attributes(dnr) > 0
            && (self.attr_type(dnr, 0).is_equal(check_type)
                || self.attr_type(dnr, 0).is_equal(is_type))
            && self.def(dnr).returned().is_equal(should)
    }

    /// The operator definition whose SIGNATURE matches — same candidate list the concrete
    /// path walks, asked with the arity and receiver instead of the name alone.
    ///
    /// `formal/interfaces.md` `(G-Sat)` satisfies a bound with a function of signature
    /// `[Self ↦ C](p̄ -> R)`, the parameter list included, and `-` desugars to `OpMin` at BOTH
    /// arities.  [`Self::find_fn`] takes a name and a receiver and no arity, so for a bound
    /// requiring binary `-` it answered the UNARY `OpMinSingleInt` and the call bound one
    /// operand too many — `diff(10, 3)` computed `-10` (loft#1299).
    ///
    /// Deliberately the `possible` map and not a fresh scan: it is where `call_op` finds the
    /// concrete operator, so the two paths cannot come to disagree about which definitions
    /// exist for an operator. `call_op` picks among them by TRYING each (`call_nr` answers
    /// `Type::Null` on a mismatch); this is that question asked statically, which is all a
    /// `&Data` resolver can do.
    ///
    /// A USER operator is not in that map: it is a method, and one type defining a name at
    /// two arities (`OpMin(self: V)` beside `OpMin(self: V, o: V)`) is an overload set whose
    /// second member is keyed by its full spelling, where `find_fn` / `find_op_method` never
    /// look — they answer the slot's incumbent whatever the arity.  So the set is asked too,
    /// on the VISIBLE count (a struct return carries a hidden buffer).  Without it `a - b`
    /// called the unary member with one operand too many, `(G-Sat)` reported the binary one
    /// missing, and a monomorph bound the unary one for `a - b` (loft#1794).
    #[must_use]
    pub fn possible_with_signature(&self, start: &str, arity: usize, first: &Type) -> Option<u32> {
        let want = self.type_def_nr(first);
        let builtin = self.possible.get(start).and_then(|list| {
            list.iter().copied().find(|&d| {
                let def = &self.definitions[d as usize];
                def.attributes().len() == arity
                    && def
                        .attributes()
                        .first()
                        .is_some_and(|a| self.type_def_nr(&a.typedef) == want)
            })
        });
        builtin.or_else(|| {
            self.overload_routines(start).into_iter().find(|&d| {
                let params = self.visible_params(d);
                params.len() == arity && params.first().is_some_and(|t| self.type_def_nr(t) == want)
            })
        })
    }

    /// Does `name` carry an overload set — a `Dynamic` definition listing its members?  Asked
    /// before any work that only a set needs, so a name without one allocates nothing.
    #[must_use]
    pub fn has_overload_set(&self, name: &str) -> bool {
        let main = self.def_nr(name);
        main != u32::MAX && self.def(main).def_type == DefType::Dynamic
    }

    /// `@FR-Op-Home` (@C206) — the right operand's type when an operator of `form` on `params`
    /// (its visible parameters, `self` first) is the exception (Op-Home) makes for a built-in
    /// left operand: `self` a number, a boolean, a character or a text, the other operand a
    /// struct or enum of THIS source (`operator times(self: float, v: V2) -> V2`), so only the
    /// source that owns the right operand's type can write the pair, and the stdlib, which
    /// names no type of a program, holds no definition it could meet.  `None` for any other
    /// definition.  A struct declared below is still its stub on the first pass (`@FR-F-Order`).
    /// A text's `+` already appends any value (`@FR-F-Render`), so `text + T` has a meaning a
    /// definition could not change: it is no exception, and (Op-Home) refuses it.
    #[must_use]
    pub(crate) fn builtin_left_operand(&self, form: &str, params: &[&Type]) -> Option<u32> {
        if self.source == STD_SOURCE
            || (form == "plus" && matches!(params.first().map(|t| t.base()), Some(Type::Text(_))))
            || params.len() != 2
            || !matches!(
                form,
                "compare" | "plus" | "minus" | "times" | "divided_by" | "remainder"
            )
            || !matches!(
                params[0].base(),
                Type::Integer(_)
                    | Type::Float
                    | Type::Single
                    | Type::Boolean
                    | Type::Character
                    | Type::Text(_)
            )
        {
            return None;
        }
        let (Type::Reference(d, _) | Type::Enum(d, _, _) | Type::Unknown(d)) = params[1].base()
        else {
            return None;
        };
        if (*d as usize) >= self.definitions.len() {
            return None;
        }
        let home = self.method_family(*d);
        (self.def(home).source == self.source).then_some(*d)
    }

    /// `@FR-Op-Home` (@C206), `@FR-Op-Left` — the definition a built-in `left` operand reaches for
    /// `form` with a struct or enum `right` ([`Self::builtin_left_operand`]): keyed by the pair,
    /// in the source of the right operand's type.  `u32::MAX` where that source writes none.
    #[must_use]
    pub(crate) fn builtin_left_operator(&self, form: &str, left: &Type, right: &Type) -> u32 {
        let (Type::Reference(d, _) | Type::Enum(d, _, _)) = right.base() else {
            return u32::MAX;
        };
        let source = self.def(self.method_family(*d)).source;
        let pair = [left.base().clone(), right.base().clone()];
        let Some(full) = self.full_spelling(pair.iter()) else {
            return u32::MAX;
        };
        self.def_names
            .get(&Self::mangle_method(&full, &Self::op_key(form)), source)
            .unwrap_or(u32::MAX)
    }

    /// The source whose overload set `name` a call on `receiver` chooses among: the caller's
    /// scope (`u16::MAX`) when the set is there, else the source that declares the receiver's
    /// TYPE when that source has one.  `(Op-Left)` and `x.m(…)` choose among the members of
    /// the RECEIVER's method, and a library declares its type's overloads in its own source:
    /// through a qualified import (`use time;`, @C98) the set's bare name is not in the
    /// caller's scope, so `d.minus(span)` reached the first member alone and refused the
    /// `Duration` the second one takes, and `d - span` was refused outright.
    ///
    /// Asked for a RECEIVER only — the method spelling and the operator forms.  A free call
    /// keeps its own scope: a type's source is never a second place to find a free function
    /// (loft#853), and the stdlib's sets are in every scope already.
    #[must_use]
    pub fn receiver_overload_source(&self, name: &str, receiver: &Type) -> u16 {
        if self.has_overload_set(name) {
            return u16::MAX;
        }
        // `@FR-N-Shape` — a `τ?` or `&τ` receiver is the type it wraps.
        let tp = match receiver.base() {
            Type::RefVar(inner) => inner.base(),
            other => other,
        };
        let type_nr = self.type_def_nr(tp);
        if type_nr == u32::MAX {
            return u16::MAX;
        }
        let own = self.definitions[type_nr as usize].source;
        let set = self.source_nr(own, name);
        if own != STD_SOURCE && set != u32::MAX && self.def(set).def_type == DefType::Dynamic {
            own
        } else {
            u16::MAX
        }
    }

    /// Is there an overload set named `name` in `source` (`u16::MAX`: the caller's scope)?
    #[must_use]
    pub fn has_overload_set_in(&self, source: u16, name: &str) -> bool {
        let main = self.source_nr(source, name);
        main != u32::MAX && self.def(main).def_type == DefType::Dynamic
    }

    /// Does `d_nr` declare the visible parameters `params` — compared by type definition, at
    /// every position whose wanted type is concrete (a type variable or an unknown there asks
    /// nothing)?
    ///
    /// A parameter that is itself a type variable (a template member) asks nothing either; and
    /// a variant and its enum fit each other, the one widening the enum lattice has
    /// (`@FR-C-Var`), in whichever direction the receiver's lookup crossed it.
    #[must_use]
    pub fn params_fit(&self, d_nr: u32, params: &[Type]) -> bool {
        let have = self.visible_params(d_nr);
        have.len() == params.len()
            && have.iter().zip(params).all(|(h, w)| {
                self.param_fits(h, w)
                    && (w.is_unknown()
                        || self.mentions_type_var(w)
                        || self.mentions_type_var(h)
                        || matches!(h.base(), Type::RefVar(_))
                            == matches!(w.base(), Type::RefVar(_)))
            })
    }

    /// One position of [`Self::params_fit`]: does the declared parameter `have` take the
    /// wanted type `want`?
    #[must_use]
    pub fn param_fits(&self, have: &Type, want: &Type) -> bool {
        if want.peel_link().is_unknown()
            || self.mentions_type_var(want)
            || self.mentions_type_var(have)
        {
            return true;
        }
        let (h, w) = (self.referent_def_nr(have), self.referent_def_nr(want));
        let variant_of = |v: u32, e: u32| {
            v != u32::MAX && self.def(v).def_type == DefType::EnumValue && self.def(v).parent == e
        };
        h == w || variant_of(h, w) || variant_of(w, h)
    }

    /// `@FR-G-Sat` — may a member returning `have` stand where an interface member declares the
    /// return `want` (`Self` already replaced)?  The return is part of the signature
    /// `[Self ↦ C](p̄ -> R)` the generic body was typed with: a `float` read where `integer`
    /// was promised is its bits, a `text` its handle.  Compared as a parameter is
    /// ([`Self::param_fits`]) at every position of the type — a collection's element, a
    /// function type's parameters and result — with nullability peeled at each, as a nullable
    /// parameter takes its dense type.  A `want` naming a type variable or unknown asks
    /// nothing; `have` returning NOTHING meets only a `want` of nothing.
    #[must_use]
    pub fn return_fits(&self, have: &Type, want: &Type) -> bool {
        let (h, w) = (have.base(), want.base());
        if w.is_unknown() || self.mentions_type_var(w) || self.mentions_type_var(h) {
            return true;
        }
        if matches!(h, Type::Void) || matches!(w, Type::Void) {
            return matches!(h, Type::Void) == matches!(w, Type::Void);
        }
        if !h.has_child_types() && !w.has_child_types() {
            return self.param_fits(h, w);
        }
        if std::mem::discriminant(h) != std::mem::discriminant(w) {
            return false;
        }
        h.zip_children(w)
            .is_some_and(|pairs| pairs.into_iter().all(|(a, b)| self.return_fits(a, b)))
    }

    /// The member of `start`'s overload set whose visible parameters are `params`
    /// ([`Self::params_fit`]) — `None` when the name has no set or no member fits.  What
    /// [`Self::possible_with_signature`] asks by arity and receiver, asked of the whole
    /// parameter list, so a set overloaded on a LATER operand is not answered by whichever
    /// member was declared first (`@FR-F-Recv`).
    #[must_use]
    pub fn overload_with_params(&self, start: &str, params: &[Type]) -> Option<u32> {
        // A CONCRETE member only (`@FR-G-Sat`): a template takes any list at its variables,
        // and the monomorph that binds the answer has no step that would instantiate it.
        // Prefer an exact parameter-identity match (`u8` over widened `integer`, `@FR-G-Mono`)
        // before falling back to widened `params_fit`.
        let routines = self.overload_routines(start);
        routines
            .iter()
            .copied()
            .find(|&d| {
                if self.def(d).def_type == DefType::Generic {
                    return false;
                }
                let vis: Vec<&Type> = self
                    .def(d)
                    .attributes
                    .iter()
                    .filter(|a| !a.hidden)
                    .map(|a| &a.typedef)
                    .collect();
                vis.len() == params.len()
                    && vis
                        .iter()
                        .zip(params)
                        .all(|(a, p)| self.key_identity(a) == self.key_identity(p))
            })
            .or_else(|| {
                routines.into_iter().find(|&d| {
                    self.def(d).def_type != DefType::Generic && self.params_fit(d, params)
                })
            })
    }

    /// @PLN99 Arc C — register `d_nr` into the `possible[prefix]` operator map.
    /// A user-defined conversion (`fn OpConvXFromY`) is a global stored `n_OpConv…`,
    /// so it skips `add_op`'s name-gated registration and never entered `possible` —
    /// which is the list `convert`'s type-matching OpConv loop searches. Registering
    /// it here (deduped) lets `x as T` and implicit conversions find a user `S → T`.
    pub fn register_possible(&mut self, prefix: &str, d_nr: u32) {
        let slot = self.possible.entry(prefix.to_string()).or_default();
        if !slot.contains(&d_nr) {
            slot.push(d_nr);
        }
    }

    /// `@FR-Op-Bound` (@PLN182) — the `operator compare(self: C, other: C) -> Ordering` a
    /// type `C` declares, which meets `Ordered` the way a built-in type's `<` does.
    #[must_use]
    pub fn operator_compare_for(&self, concrete: &Type) -> Option<u32> {
        self.operator_member_for("compare", concrete)
    }

    /// `@FR-Op-Bound` — the `operator <form>(self: C, other: C)` a type `C` declares at the
    /// signature a bound asks: `compare` answering `Ordering` (`Ordered`), and `plus` /
    /// `minus` / `times` answering `C` (`Addable`, `Subtractable`, the `*` of `Numeric`).  A
    /// plain `fn` of the name meets nothing (`@FR-Op-Mark`).
    #[must_use]
    pub fn operator_member_for(&self, form: &str, concrete: &Type) -> Option<u32> {
        let base = concrete.base().clone();
        self.operator_member_with(form, &[base.clone(), base.clone()], Some(&base))
    }

    /// [`Self::operator_member_for`] at the signature an interface member declares, `Self`
    /// already replaced: `params[0]` is the type, the rest what the member takes
    /// (`op * (self: Self, factor: float)`), and `result` what it answers — `None` leaves
    /// the result unasked.  `compare` always answers `Ordering`.
    #[must_use]
    pub fn operator_member_with(
        &self,
        form: &str,
        params: &[Type],
        result: Option<&Type>,
    ) -> Option<u32> {
        let is_compare = form == "compare";
        let op = Self::op_key(form);
        let form = op.as_str();
        let first = params.first()?;
        let shape = first.base();
        if !matches!(shape, Type::Reference(_, _) | Type::Enum(_, _, _)) {
            return None;
        }
        let base = shape.clone();
        // A form may be an overload set (several right-hand types), and `compare` always is
        // one beside the stdlib's own members on the base types.
        //
        // `@FR-Op-Bound` — a bound is met by the RECEIVER's own member.  The set holds every
        // type's members of the form, and `params_fit` lets a type variable stand for anything,
        // so a struct declaring `compare` against two right-hand types made a bare `T` meet
        // `Ordered` through that struct's `compare(D, D)`: `sort` in an unbounded generic was
        // admitted in every program once the stdlib declared one (`Release`).
        let receiver = self.type_def_nr(&base);
        let variant_of = |v: u32, e: u32| {
            v != u32::MAX && self.def(v).def_type == DefType::EnumValue && self.def(v).parent == e
        };
        let mut candidates: Vec<u32> = self
            .overload_routines(form)
            .into_iter()
            .filter(|&d| {
                self.visible_params(d).first().is_some_and(|h| {
                    let h = self.referent_def_nr(h);
                    h == receiver || variant_of(h, receiver) || variant_of(receiver, h)
                })
            })
            .collect();
        let found = self.find_fn(u16::MAX, form, &base);
        if found != u32::MAX && !candidates.contains(&found) {
            candidates.push(found);
        }
        let ordering = self.def_nr("Ordering");
        // `@FR-G-Sat` — a bound is met by a CONCRETE member of its signature; a template member
        // (`operator plus<U>`) is reached by the operator, never bound.
        candidates.into_iter().find(|&d| {
            self.def(d).operator_form
                && self.def(d).def_type != DefType::Generic
                && self.params_fit(d, params)
                && if is_compare {
                    matches!(self.def(d).returned().base(), Type::Enum(e, false, _) if *e == ordering)
                } else {
                    // By the type alone: a method handing back `self` carries a dep on it.
                    result.is_none_or(|r| self.def(d).returned().base().is_same(r.base()))
                }
        })
    }

    /// `@FR-Op-Conv` (@PLN182) — the name `to_<name>` an `operator` conversion INTO `tp` has:
    /// the six base types by their own names, a non-generic struct or enum by its name in snake
    /// case (`DateTime` → `date_time`; an all-capital run is one word, `HTTPRequest` →
    /// `http_request`; a digit stays with the word before it, `Vec2` → `vec2`).  A generic
    /// instance, a narrowed integer and any other type have none.
    #[must_use]
    pub fn conversion_name(&self, tp: &Type) -> Option<String> {
        // `x as T?` converts to T: the nullability bit names no other conversion.
        match tp.base() {
            // `IntegerSpec::source_name` is the one home for "this spells `integer`": both
            // templates do, and a narrow alias (`u8`, `i32`) carries a forced size of its own.
            Type::Integer(spec)
                if spec.source_name() == Some("integer") && spec.forced_size.is_none() =>
            {
                Some("integer".to_string())
            }
            Type::Float => Some("float".to_string()),
            Type::Single => Some("single".to_string()),
            Type::Text(_) => Some("text".to_string()),
            Type::Boolean => Some("boolean".to_string()),
            Type::Character => Some("character".to_string()),
            Type::Reference(d, _) | Type::Enum(d, false, _)
                if matches!(self.def(*d).def_type, DefType::Struct | DefType::Enum)
                    && self.def(*d).instance_of == u32::MAX
                    && !self.is_type_var_placeholder(*d) =>
            {
                Some(Self::snake_case(self.def(*d).name()))
            }
            _ => None,
        }
    }

    /// `DateTime` → `date_time`, `HTTPRequest` → `http_request`, `Vec2` → `vec2`.
    #[must_use]
    pub fn snake_case_name(name: &str) -> String {
        Self::snake_case(name)
    }

    /// `DateTime` → `date_time`, `HTTPRequest` → `http_request`, `Vec2` → `vec2`.
    fn snake_case(name: &str) -> String {
        let chars: Vec<char> = name.chars().collect();
        let mut out = String::new();
        for (i, &c) in chars.iter().enumerate() {
            if c.is_ascii_uppercase() {
                let prev = if i > 0 { Some(chars[i - 1]) } else { None };
                let next_lower = chars.get(i + 1).is_some_and(char::is_ascii_lowercase);
                let after_word = prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit());
                let run_ends = prev.is_some_and(|p| p.is_ascii_uppercase()) && next_lower;
                if after_word || run_ends {
                    out.push('_');
                }
                out.push(c.to_ascii_lowercase());
            } else {
                out.push(c);
            }
        }
        out
    }

    /// The `operator` form a bound's operator member names: `OpLt` → `compare`, `OpAdd` →
    /// `plus`, a two-operand `OpMin` → `minus`, `OpMul` → `times`, `OpDiv` → `divided_by`,
    /// `OpRem` → `remainder`, a one-operand `OpMin` → `negate`.
    /// `@FR-Op-Name`, @C176 — the key an `operator` definition is registered and looked up
    /// under: its form behind a `#`, a name no written call can spell, so the definition is
    /// reached only through the form it backs and the bare name stays free for a program's own
    /// functions.  A name that is no form, and a key already made, pass through unchanged.
    #[must_use]
    pub fn op_key(form: &str) -> String {
        if form.starts_with('#') || !Self::is_operator_form_name(form) {
            form.to_string()
        } else {
            format!("#{form}")
        }
    }

    /// `op_key("to_text")`, spelled once for the sites that match a bound stub's name per call
    /// and must not allocate.
    pub const TO_TEXT_KEY: &'static str = "#to_text";

    /// The form a key names, as the author wrote it — what every diagnostic shows.
    #[must_use]
    pub fn form_of_key(key: &str) -> &str {
        key.trim_start_matches('#')
    }

    /// Whether `name` is the name of an operator form (`@FR-Op-Back`): the table's names and
    /// every conversion `to_<t>`.
    #[must_use]
    pub fn is_operator_form_name(name: &str) -> bool {
        matches!(
            name,
            "compare"
                | "plus"
                | "minus"
                | "times"
                | "divided_by"
                | "remainder"
                | "negate"
                | "next"
                | "drop"
                | "copy"
                | "lit"
        ) || name.starts_with("to_")
            || name.starts_with("hole_")
    }

    /// `@FR-Op-Const` (@C205) — does the form `name` back an expression that ANSWERS a value (`a + b`,
    /// `a < b`, `-a`, `a as T`, `"{a}"`)?  Such an operator leaves its operands as they were.
    /// The other forms change their receiver by design and are not here: `next` takes an item
    /// from its source, `lit` and `hole_<kind>` append to a format target, and the `copy` and
    /// `drop` hooks adjust the record they are called on.  A form added to
    /// [`Self::is_operator_form_name`] is placed on one side of this line or the other.
    #[must_use]
    pub fn operator_form_answers_value(name: &str) -> bool {
        matches!(
            name,
            "compare" | "plus" | "minus" | "times" | "divided_by" | "remainder" | "negate"
        ) || name.starts_with("to_")
    }

    /// `@FR-Op-Const` (@C205) — does an `operator <form>` hold its parameter `name` of type `tp`
    /// read-only?  An operand of a form that answers a value whose write would reach the
    /// caller's value (`@FR-F-ParamHeap`: a struct that is not a value struct, a vector, a
    /// keyed collection).  A value struct, a scalar and a text are the operator's own values
    /// already, and a hidden parameter is no operand.  The one predicate both times of asking
    /// read: a definition's header, and [`Self::mark_const_operands`] once every type is known.
    #[must_use]
    pub fn holds_operand_const(&self, form: &str, name: &str, tp: &Type) -> bool {
        if !Self::operator_form_answers_value(form)
            || name.starts_with("__")
            || crate::keys::const_operands_off()
        {
            return false;
        }
        let tp = tp.base();
        holds_dbref(tp) && !matches!(tp, Type::Reference(td, _) if self.is_value_struct(*td))
    }

    /// `@FR-Op-Const` (@C205) — mark every operator operand [`Self::holds_operand_const`]
    /// holds as `const` in its definition's signature, the fact a call's hand-off reads
    /// (`value_const`, C124).  Run between the passes: a header names an operand type declared
    /// further down as an unresolved stub, so the header alone cannot answer, and a call parsed
    /// before the definition's second-pass header must already read the signature right.
    pub fn mark_const_operands(&mut self) {
        for d in 0..self.definitions.len() {
            let def = &self.definitions[d];
            if !def.operator_form() {
                continue;
            }
            let Some(form) = def.name().rsplit_once('#').map(|(_, f)| f.to_string()) else {
                continue;
            };
            for a in 0..def.attributes.len() {
                let attr = &self.definitions[d].attributes[a];
                if !attr.value_const && self.holds_operand_const(&form, &attr.name, &attr.typedef) {
                    self.definitions[d].attributes[a].value_const = true;
                }
            }
        }
    }

    /// `@FR-Op-Hook` (C23-R1) — the three hooks the compiler calls on its own, `operator drop`,
    /// `operator copy` and `operator lit` / `hole_<kind>`, keyed by their form as every
    /// operator is ([`Self::op_key`]): `t_<n><Type>_#drop`, never a name a program calls.
    pub const DROP_KEY: &'static str = "#drop";
    /// The method-name suffix of a type's `operator drop`.
    pub const DROP_SUFFIX: &'static str = "_#drop";
    /// `operator copy`'s key, see [`Self::DROP_KEY`].
    pub const COPY_KEY: &'static str = "#copy";
    /// The method-name suffix of a type's `operator copy`.
    pub const COPY_SUFFIX: &'static str = "_#copy";
    /// `operator lit`'s key, see [`Self::DROP_KEY`].
    pub const LIT_KEY: &'static str = "#lit";

    /// `@FR-Op-Hook` — is `name`, a definition's key, one of the hooks the compiler calls on its
    /// own (`operator drop`, `copy`, `lit`, `hole_<kind>`)?  Each acts on the value its `self`
    /// names — the one ending, the new copy, the format target — so `self` is never a copy of
    /// it (`@FR-F-ParamValue`).
    #[must_use]
    pub fn is_hook_key(name: &str) -> bool {
        name.ends_with(Self::DROP_SUFFIX)
            || name.ends_with(Self::COPY_SUFFIX)
            || name.ends_with("_#lit")
            || name.contains("_#hole_")
    }

    /// The key of a format target's `operator hole_<kind>`.
    #[must_use]
    pub fn hole_key(kind: &str) -> String {
        format!("#hole_{kind}")
    }

    #[must_use]
    pub fn operator_form_of_member(member: &str, arity: usize) -> Option<&'static str> {
        match (member, arity) {
            ("OpLt", 2) => Some("compare"),
            ("OpAdd", 2) => Some("plus"),
            ("OpMin", 2) => Some("minus"),
            ("OpMul", 2) => Some("times"),
            ("OpDiv", 2) => Some("divided_by"),
            ("OpRem", 2) => Some("remainder"),
            ("OpMin", 1) => Some("negate"),
            _ => None,
        }
    }

    /// `@FR-Op-Std`, @C132 (@PLN182 P5) — whether the `Op…` definition `d` backs an operator:
    /// only the stdlib's do.  A program's or a library's `fn OpAdd` / `OpLt` / `OpIndex` /
    /// `OpConv…` is an ordinary function — callable by its name, reached by no operator, `[]`
    /// or `as`, and meeting no bound.
    #[must_use]
    pub fn backs_operator(&self, d: u32) -> bool {
        d != u32::MAX && self.def(d).is_stdlib()
    }

    /// The stored discriminant of one `Ordering` variant (`Less`, `Equal`, `Greater`), read
    /// from the enum's own definition rather than assumed from its declaration order.
    #[must_use]
    pub fn ordering_discriminant(&self, variant: &str) -> i32 {
        let ordering = self.def_nr("Ordering");
        if ordering == u32::MAX {
            return 0;
        }
        self.def(ordering)
            .attributes()
            .iter()
            .find(|a| a.name == variant)
            .and_then(|a| match a.value {
                Value::Enum(nr, _) => Some(i32::from(nr)),
                _ => None,
            })
            .unwrap_or(0)
    }
}
