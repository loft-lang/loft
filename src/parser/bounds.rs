// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! Interface bounds (`(G-Sat)`): whether a concrete type satisfies every bound of a
//! template's variables — the members it must carry, the operators that meet them, the
//! associated types the bounds bind — and every reason it does not, as the message says it.

use super::{Data, DefType, Level, Parser, Type};

impl Parser {
    /// @PLN125 A2c, `@FR-G-Companion` — what each associated type of `g_nr`'s bounds binds to, for the
    /// implementor `concrete_nr`.  One `(placeholder, companion)` pair per associated type
    /// that can be inferred; the empty vector when the bounds declare none.
    ///
    /// The inference is the implementor's own signature read back through the interface's:
    /// where the interface writes `Self.Rows`, the implementor writes a concrete type, and
    /// THAT is the companion.  Nothing else can say it — satisfaction is structural, so
    /// there is no `impl` block to name the companion in.
    ///
    /// Both the return and the parameters are read, and every position must AGREE.  An
    /// implementor whose `open` yields one type while its `feed` takes another does not
    /// have one companion, and binding to whichever the walk reached first would make the
    /// answer depend on declaration order.  Disagreement is a compile error naming both
    /// types, because the alternative is a monomorph typed against a companion the author
    /// never chose.
    pub(super) fn associated_bindings(
        &mut self,
        g_nr: u32,
        var_bindings: &[(u32, Type)],
    ) -> Vec<(u32, Type)> {
        let (out, clashes) = self.infer_associated(g_nr, var_bindings);
        for text in clashes {
            let msg = crate::diagnostics::diagnostic_format(Level::Error, format_args!("{text}"));
            let peek_pos = self.lexer.peek().position;
            self.lexer.pos_diagnostic(Level::Error, &peek_pos, &msg);
        }
        out
    }

    /// [`Self::associated_bindings`] without its diagnostic: the pairs it infers, and one
    /// message per associated type the implementor names two different companions for.
    /// Asked on its own by [`Self::satisfies`], which must answer without reporting.
    pub(super) fn infer_associated(
        &self,
        g_nr: u32,
        var_bindings: &[(u32, Type)],
    ) -> (Vec<(u32, Type)>, Vec<String>) {
        // Per VARIABLE (@PLN165 C3, F13): each variable's bounds name the associated types
        // its binding supplies — `<S: Source, K: Sink>` binds `S.Rows` from `S`'s type and
        // `K.Item` from `K`'s.  Reading only the first left `K.Item` unbound, and a call
        // through its bound read garbage.
        let mut out: Vec<(u32, Type)> = Vec::new();
        let mut clashes: Vec<String> = Vec::new();
        for (i, (holder, bound)) in var_bindings.iter().enumerate() {
            let concrete_nr = self.data.type_def_nr(bound);
            let (o, c) =
                self.infer_associated_for(&self.var_bounds(g_nr, *holder, i == 0), concrete_nr);
            out.extend(o);
            clashes.extend(c);
        }
        (out, clashes)
    }

    /// [`Self::infer_associated`] for one variable: the companions its `bounds` declare, read
    /// off the implementor `concrete_nr`'s own signatures.
    pub(super) fn infer_associated_for(
        &self,
        bounds: &[u32],
        concrete_nr: u32,
    ) -> (Vec<(u32, Type)>, Vec<String>) {
        if bounds.is_empty() || concrete_nr == u32::MAX {
            return (Vec::new(), Vec::new());
        }
        let bounds = self.data.expand_interface_bounds(bounds);
        let all_children: Vec<u32> = bounds
            .iter()
            .flat_map(|&i| self.data.children_of(i))
            .collect();
        let concrete_type = self.data.def(concrete_nr).returned().clone();
        let mut out: Vec<(u32, Type)> = Vec::new();
        let mut clashes: Vec<String> = Vec::new();
        for iface_nr in bounds {
            let children: Vec<u32> = self.data.children_of(iface_nr).collect();
            // The placeholders this interface declares — its non-method children.
            for &ph in &children {
                if !matches!(self.data.def_type(ph), DefType::Struct) {
                    continue;
                }
                let mut found: Option<(Type, String)> = None;
                let mut clash: Option<(String, String)> = None;
                for &child_nr in &all_children {
                    let Some(method) = Self::interface_method_name(&self.data, child_nr) else {
                        continue;
                    };
                    let imp = self.data.find_fn(u16::MAX, &method, &concrete_type);
                    if imp == u32::MAX {
                        continue;
                    }
                    // Every position where the interface named the placeholder, paired with
                    // what the implementor put there.  Parameters align by index: an
                    // interface method carries no hidden parameters, and the hidden ones a
                    // concrete method carries are appended after the declared ones.
                    //
                    // **`without_deps`, because a companion is a TYPE and not a place.**
                    // The implementor's `returned` carries a dep list indexed in the
                    // IMPLEMENTOR's frame — `Reference(Rows, deps=[1])` where 1 is that
                    // function's own return buffer — and it is non-empty exactly when the
                    // producer's return comes from a nested call rather than an inline
                    // construction.  Recorded verbatim, that list is then substituted into
                    // every use of `Self.Rows` inside a monomorph, where the same indices
                    // name unrelated CALLER locals: the caller's binding turns into a view
                    // of whatever variable 1 happens to be, and the free lands on a stack
                    // record (the `#306` guard, then a fault).
                    let mut candidates: Vec<Type> = Vec::new();
                    let ret_iface = self.data.def(child_nr).returned();
                    if ret_iface.contains_def(ph) {
                        let cand = Self::resolve_type_var(
                            &self.data,
                            ret_iface,
                            ph,
                            self.data.def(imp).returned(),
                        );
                        if !cand.is_unknown() {
                            candidates.push(cand);
                        }
                    }
                    for a in 0..self.data.def(child_nr).attributes().len() {
                        let p_iface = self.data.attr_type(child_nr, a);
                        if p_iface.contains_def(ph) && a < self.data.def(imp).attributes().len() {
                            let p_imp = self.data.attr_type(imp, a);
                            let cand = Self::resolve_type_var(&self.data, &p_iface, ph, &p_imp);
                            if !cand.is_unknown() {
                                candidates.push(cand);
                            }
                        }
                    }
                    for cand in candidates {
                        let Some(cand_key) = self.data.key_identity(&cand) else {
                            continue;
                        };
                        match &found {
                            None => found = Some((cand, method.clone())),
                            Some((seen, seen_method)) => {
                                if self.data.key_identity(seen).as_deref()
                                    != Some(cand_key.as_str())
                                {
                                    clash = Some((seen_method.clone(), method.clone()));
                                }
                            }
                        }
                    }
                }
                if let Some((first, second)) = clash {
                    let ph_name = self.data.def(ph).name().to_string();
                    let concrete_name = self.data.def(concrete_nr).name().to_string();
                    clashes.push(format!(
                        "'{concrete_name}' does not agree with itself about '{ph_name}': \
                         '{first}' and '{second}' name different types for it",
                    ));
                    continue;
                }
                if let Some((companion, _)) = found {
                    out.push((ph, companion));
                }
            }
        }
        (out, clashes)
    }

    /// Every way `concrete_nr` fails to satisfy `iface_nr` — empty when it satisfies it.
    ///
    /// One home for the structural judgement, because it is now asked TWICE: of the
    /// implementor against the generic's bounds, and of the COMPANION against the bound
    /// declared on an associated type (@PLN125 A2c). Answering with the reasons rather
    /// than emitting them lets each caller say whose promise was broken; the words after
    /// the colon are the same either way.
    /// The parameter count a SIGNATURE declares — hidden parameters excluded.
    ///
    /// The raw count is not the signature's: a struct-returning function carries a hidden
    /// return buffer and a bound stub carries one too, so comparing raw counts makes a
    /// two-operand operator look like a three-parameter function (loft#1299).
    pub(super) fn visible_arity(data: &Data, d_nr: u32) -> usize {
        if d_nr == u32::MAX || d_nr as usize >= data.definitions.len() {
            return usize::MAX;
        }
        data.definitions[d_nr as usize]
            .attributes()
            .iter()
            .filter(|a| !a.hidden)
            .count()
    }

    /// Does content `==` cover the type `concrete_nr` names — a struct (a `value struct` and a
    /// tuple's `__tuple<…>` included), a struct-enum or one of its variants, a vector, a keyed
    /// collection?
    /// `@FR-G-Sat-Eq` admits such a type for an `OpEq` bound it declares no operator for.
    pub(super) fn content_comparable(&self, concrete_nr: u32) -> bool {
        let name = self.data.def(concrete_nr).name();
        match self.data.def_type(concrete_nr) {
            DefType::Struct => true,
            DefType::EnumValue => true,
            // A struct-enum compares by content and a plain enum by its variant — both are the
            // concrete `a == b` the monomorph lowers to, so `@FR-G-Sat-Eq` holds for every enum.
            DefType::Enum => true,
            _ => matches!(
                name,
                "vector" | "hash" | "sorted" | "index" | "spatial" | "trie"
            ),
        }
    }

    /// `@FR-G-Sat-Print` — does `@FR-F-Render` format `concrete_nr` out of the
    /// box when it declares no `to_text` of its own: a concrete struct (a tuple's `__tuple<…>`
    /// included, an uninstantiated type-variable placeholder not), an enum or variant, a
    /// `vector` or a keyed collection (the list of its records), or a generator handle (its
    /// kind)?
    pub(super) fn structurally_printable(&self, concrete_nr: u32) -> bool {
        if self.data.is_type_var_placeholder(concrete_nr) {
            return false;
        }
        let name = self.data.def(concrete_nr).name();
        match self.data.def_type(concrete_nr) {
            DefType::Struct | DefType::Enum | DefType::EnumValue => true,
            // A generator handle renders as its kind: the bound follows the formatter
            // (`@C177`, one predicate).
            _ => matches!(
                name,
                "vector" | "iterator" | "hash" | "sorted" | "index" | "spatial" | "trie"
            ),
        }
    }

    /// Is `child_nr` (named `member`) the symbolic alias of an `operator` member of the same
    /// interface — `OpLt` beside `operator compare`, `OpMin` at one operand beside `operator
    /// negate`?  Read from the interface's own members, so it holds for an interface loaded
    /// from the startup cache as for one parsed now.
    pub(super) fn is_operator_alias(&self, iface_nr: u32, child_nr: u32, member: &str) -> bool {
        let arity = Self::visible_arity(&self.data, child_nr);
        let Some(form) = Data::operator_form_of_member(member, arity) else {
            return false;
        };
        self.data.children_of(iface_nr).any(|c| {
            c != child_nr
                && self.data.def(c).operator_form()
                && Self::visible_arity(&self.data, c) == arity
                && Self::interface_method_name(&self.data, c)
                    .is_some_and(|m| Data::form_of_key(&m) == form)
        })
    }

    /// The source symbol of an interface's operator member, for a message: `OpMin` at arity 1
    /// is the unary `-`.
    pub(super) fn member_symbol(member: &str, arity: usize) -> String {
        let sym = match (member, arity) {
            ("OpMin", 1) => "unary -",
            ("OpMin", _) => "-",
            ("OpMul", _) => "*",
            ("OpDiv", _) => "/",
            ("OpRem", _) => "%",
            ("OpAdd", _) => "+",
            ("OpLt", _) => "<",
            _ => return format!("`{member}`"),
        };
        format!("`{sym}`")
    }

    /// Why `concrete` does not meet the interface member `child_nr` (`method_suffix`) when it
    /// has no method of the name.  An operator member is met by an `operator` method (C132):
    /// the reason names the one to write, the type's own `operator` at other parameter types
    /// or as a template, or that no program type can meet the member yet.
    pub(super) fn missing_member(
        &self,
        method_suffix: &str,
        child_nr: u32,
        concrete: &Type,
    ) -> String {
        let arity = Self::visible_arity(&self.data, child_nr);
        let method_suffix = method_suffix.trim_start_matches('#');
        let t = concrete.source_name(&self.data);
        // A member written `operator` IS its form; a symbolic one names it.
        let form = if self.data.def(child_nr).operator_form() {
            [
                "compare",
                "plus",
                "minus",
                "times",
                "divided_by",
                "remainder",
                "negate",
            ]
            .into_iter()
            .find(|f| *f == method_suffix)
        } else {
            Data::operator_form_of_member(method_suffix, arity)
        };
        let present = form
            .map(|f| self.data.find_op_method(u16::MAX, f, concrete))
            .filter(|d| *d != u32::MAX && self.data.def(*d).operator_form());
        if let (Some(f), Some(d)) = (form, present) {
            if self.data.def_type(d) == DefType::Generic {
                return format!(
                    "'{f}' is a template, and a bound takes a concrete '{f}' of its \
                     signature; declare one for '{t}'"
                );
            }
            if let Some(other) = self.data.visible_params(d).get(1) {
                return format!(
                    "'{f}' takes '{}' where the interface declares '{t}'",
                    other.source_name(&self.data)
                );
            }
        }
        match form {
            // The member's own signature, `Self` replaced: what the type has to define.
            Some(form) => {
                let params = self.bound_params_at(child_nr, concrete);
                let names: Vec<String> = (0..self.data.def(child_nr).attributes().len())
                    .filter(|a| !self.data.def(child_nr).attributes()[*a].hidden)
                    .map(|a| self.data.attr_name(child_nr, a))
                    .collect();
                let list: Vec<String> = names
                    .iter()
                    .zip(&params)
                    .map(|(n, p)| format!("{n}: {}", p.source_name(&self.data)))
                    .collect();
                let self_nr = self.data.def_nr("Self");
                let ret = Self::substitute_type(
                    self.data.def(child_nr).returned().clone(),
                    self_nr,
                    concrete,
                );
                let ret = if form == "compare" {
                    "Ordering".to_string()
                } else {
                    ret.source_name(&self.data)
                };
                format!("missing `operator {form}({}) -> {ret}`", list.join(", "))
            }
            None if method_suffix.starts_with("Op") => format!(
                "it needs {}, which only the built-in types define",
                Self::member_symbol(method_suffix, arity)
            ),
            // `@C177`, `@FR-G-Sat-Print` — a type the formatter cannot render is told so, not sent
            // looking for a `to_text` it could not declare.
            None if method_suffix.trim_start_matches('#') == "to_text" => {
                "it has no text rendering".to_string()
            }
            None => format!("missing {method_suffix}"),
        }
    }

    /// `@FR-Op-Bound` — does `concrete` meet the operator member `child_nr` with an `operator`
    /// method?  Asked at the member's own signature, `Self` replaced: `op <` is met by
    /// `operator compare`, `op +` by `plus`, a two-operand `op -` by `minus`, and `op * (self:
    /// Self, k: float)` by `operator times(self: C, k: float)`; the monomorph's operator then
    /// calls it (`substitute_type_in_value`).
    pub(super) fn operator_meets_member(
        &self,
        method_suffix: &str,
        child_nr: u32,
        concrete: &Type,
    ) -> bool {
        let arity = Self::visible_arity(&self.data, child_nr);
        let method_suffix = method_suffix.trim_start_matches('#');
        let form = if self.data.def(child_nr).operator_form() {
            Data::operator_form_of_member(method_suffix, arity).or(match method_suffix {
                "compare" => Some("compare"),
                "plus" => Some("plus"),
                "minus" => Some("minus"),
                "times" => Some("times"),
                "divided_by" => Some("divided_by"),
                "remainder" => Some("remainder"),
                "negate" => Some("negate"),
                _ => None,
            })
        } else {
            Data::operator_form_of_member(method_suffix, arity)
        };
        let Some(form) = form else {
            return false;
        };
        let params = self.bound_params_at(child_nr, concrete);
        let self_nr = self.data.def_nr("Self");
        let result = Self::substitute_type(
            self.data.def(child_nr).returned().clone(),
            self_nr,
            concrete,
        );
        self.data
            .operator_member_with(form, &params, Some(&result))
            .is_some()
    }

    /// `@FR-G-Default` — whether `found` is an unrelated free `n_<name>` taking a different
    /// first-parameter type when `child_nr` has a default body (not an attempted override).
    fn is_unrelated_free_for_default(&self, child_nr: u32, found: u32, params: &[Type]) -> bool {
        self.data.interface_default_fn(child_nr) != u32::MAX
            && !self.data.def(found).name().starts_with("t_")
            && self
                .data
                .def(found)
                .attributes
                .first()
                .zip(params.first())
                .is_some_and(|(p, want_recv)| !self.data.param_fits(want_recv, &p.typedef))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one failure line per requirement of the interface, collected in order"
    )]
    pub(crate) fn satisfaction_failures(&self, iface_nr: u32, concrete_nr: u32) -> Vec<String> {
        let concrete_name = self.data.def(concrete_nr).name().to_string();
        let concrete_type = self.data.def(concrete_nr).returned().clone();
        // A struct-enum VARIANT's `returned` is its parent ENUM, so a method declared on the
        // variant itself (`fn tag(self: Cat)`) was never seen: `greet<T: Named>(Cat {…})` was
        // "'Cat' does not satisfy interface 'Named': missing tag" while `c.tag()` compiled —
        // `(G-Sat)` says the methods VISIBLE for the type decide.  The variant's own type is
        // asked first; the enum's methods, visible for every variant, stay the fallback.
        let variant_type = (self.data.def_type(concrete_nr) == DefType::EnumValue)
            .then(|| Type::Reference(concrete_nr, crate::data::Deps::none()));
        let mut out = Vec::new();
        // `@FR-G-Default` — defaulted members of `iface_nr` that `concrete_nr` left un-overridden:
        // `(child_nr, method_name, default_template_nr)`.  Checked for mutual-recursion cycles once
        // all individual member checks pass.
        let mut unoverridden_defaults: Vec<(u32, String, u32)> = Vec::new();
        for child_nr in self.data.children_of(iface_nr).collect::<Vec<u32>>() {
            // Only the METHODS are structural satisfaction; a companion type is matched
            // against the implementor's own by `associated_bindings`, not by looking for a
            // method of that name.  Without this skip, `type Rows` would demand a `rows()`
            // method of every implementor and no type could satisfy the interface at all.
            let Some(method_suffix) = Self::interface_method_name(&self.data, child_nr) else {
                continue;
            };
            // The symbolic alias an `operator` member brings (`OpLt` beside `compare`) is the
            // generic body's handle, not a second requirement: the member decides.
            if self.is_operator_alias(iface_nr, child_nr, &method_suffix) {
                continue;
            }
            // `@FR-Op-Bound` — an operator member met by the type's `operator` method.
            if self.operator_meets_member(&method_suffix, child_nr, &concrete_type) {
                continue;
            }
            // I9-prim: use find_fn which checks both the method-style convention
            // (t_7integer_OpLt) and the add_op convention (OpLtInt via possible map).
            let mut found = variant_type
                .as_ref()
                .map(|v| self.data.find_fn(u16::MAX, &method_suffix, v))
                .filter(|d| *d != u32::MAX)
                .unwrap_or_else(|| self.data.find_fn(u16::MAX, &method_suffix, &concrete_type));
            // @PLN25 E2 — a synth `__nullable<S>` delegates method/interface
            // resolution to its underlying `S` (a method call on a nullable
            // element unwraps through `Some` to call `S`'s method), so satisfy
            // the bound against `S`'s methods when the wrapper itself lacks them.
            // Gate-off-inert (no `__nullable<` type exists).
            if found == u32::MAX
                && let Some(inner) = concrete_name
                    .strip_prefix("__nullable<")
                    .and_then(|r| r.strip_suffix('>'))
            {
                let s_nr = self.data.def_nr(inner);
                if s_nr != u32::MAX {
                    let s_type = self.data.def(s_nr).returned().clone();
                    found = self.data.find_fn(u16::MAX, &method_suffix, &s_type);
                }
            }
            // `(G-Sat)` satisfies a bound against the SIGNATURE `[Self ↦ C](p̄ -> R)`, and
            // `find_fn` takes a name and a receiver and no arity.  While no interface could
            // declare one name twice that gap was invisible; now that `Subtractable` asks for a
            // two-operand `OpMin`, a type providing only the UNARY one answered the name and
            // satisfied the bound, and the monomorph then called it with one operand too many
            // and dropped the second — `diff(a, b)` computed `-a`, on both backends, with no
            // diagnostic.
            //
            // Compared on the VISIBLE count on both sides: a struct-returning function carries
            // a hidden return buffer that an interface declaration does not, so the raw counts
            // disagree by design.  The re-ask goes through `possible_with_signature` — the same
            // resolver `re_resolve_call` uses for the same question — so satisfaction and
            // monomorphisation cannot disagree about which definition a signature names.
            // `@FR-Op-Std`, C132 — a program's `fn Op…` meets no operator member: only the
            // stdlib's definitions, or the type's `operator` method (`@FR-Op-Bound`, above).
            if found != u32::MAX
                && method_suffix.starts_with("Op")
                && !self.data.backs_operator(found)
            {
                found = u32::MAX;
            }
            let want = Self::visible_arity(&self.data, child_nr);
            let raw_found = found;
            if found != u32::MAX && Self::visible_arity(&self.data, found) != want {
                found = self
                    .data
                    .possible_with_signature(&method_suffix, want, &concrete_type)
                    .unwrap_or(u32::MAX);
            }
            // `@FR-G-Sat` — the signature is `[Self ↦ C](p̄ -> R)`, and `p̄` is a parameter LIST,
            // not a count.  A member of the right arity whose parameters are other types does
            // not take the call the bound promises: `OpMin(self: W, o: integer)` satisfied
            // `Subtractable`, and the monomorph handed the `integer` parameter a record —
            // `-3` on the interpreter, a SIGSEGV or a panic for `<` over `text` and `scale`
            // over `text`.  A member of the
            // name's overload set that does take it is the one the monomorph binds
            // (`re_resolve_call` asks `Data::overload_with_params`, the same question).
            let mut misfit = None;
            if found != u32::MAX {
                let params = self.bound_params_at(child_nr, &concrete_type);
                // `@FR-G-Sat` asks for a CONCRETE function of the signature.  A template member
                // (`fn OpAdd<U>(self: W, o: U)`) is not one: the monomorph resolves the bound's
                // call to a definition and has no instantiation step, so the template itself
                // reached the bytecode — an internal compiler error on both backends.  A
                // concrete member of the set that takes the list still
                // satisfies; otherwise the refusal names the template.
                if self.data.def_type(found) == DefType::Generic {
                    if let Some(member) = self.data.overload_with_params(&method_suffix, &params) {
                        found = member;
                    } else {
                        // A diagnostic names the form, never its key (`@FR-Op-Name`).
                        let shown = Data::form_of_key(&method_suffix);
                        misfit = Some(format!(
                            "'{shown}' is a template, and a bound takes a concrete \
                             '{shown}' of its signature; declare one for '{}'",
                            concrete_type.source_name(&self.data)
                        ));
                        // Refused outright, `==` included: the type HAS an `OpEq`, which the
                        // concrete `a == b` instantiates, so a content comparison in the
                        // generic would answer differently from the concrete site.
                        out.extend(misfit.take());
                        continue;
                    }
                } else if !self.data.params_fit(found, &params) {
                    if let Some(member) = self.data.overload_with_params(&method_suffix, &params) {
                        found = member;
                    } else {
                        if !self.is_unrelated_free_for_default(child_nr, found, &params) {
                            misfit = self.param_misfit(
                                found,
                                &params,
                                Data::form_of_key(&method_suffix),
                            );
                        }
                        found = u32::MAX;
                    }
                }
            }
            if misfit.is_none() && found != u32::MAX {
                misfit = self.const_misfit(child_nr, found, &method_suffix);
            }
            if self.builtin_bound_satisfied(
                (child_nr, &method_suffix, want, raw_found, concrete_nr),
                &mut found,
                &mut misfit,
            ) {
                continue;
            }
            self.record_member_verdict(
                child_nr,
                found,
                concrete_nr,
                &concrete_type,
                method_suffix,
                misfit,
                &mut unoverridden_defaults,
                &mut out,
            );
        }
        if out.is_empty()
            && !unoverridden_defaults.is_empty()
            && let Some(cycle) = self.find_default_method_cycle(&unoverridden_defaults)
        {
            out.push(format!(
                "satisfies only through mutually recursive defaults ({cycle}) — implement at \
                 least one of them"
            ));
        }
        out
    }

    /// `@FR-G-Sat-Eq` (`@C91`) and `@FR-G-Sat-Print` — built-in structural
    /// satisfaction for `==` and `Printable`:
    /// - Every type satisfies `==`: one with no `OpEq` of its own is compared by content in the
    ///   monomorph (`content_eq_pending`).
    /// - Every type that `@FR-F-Render` formats out of the box (structs without a plain
    ///   `fn to_text`, enums, variants, `vector`) and any type defining
    ///   `operator to_text(self, spec: text) -> text` satisfies `Printable`; a plain `fn to_text`
    ///   still reaches `record_member_verdict` so `@FR-Op-Iface` reports that `operator` is needed.
    fn builtin_bound_satisfied(
        &self,
        (child_nr, method_suffix, want, raw_found, concrete_nr): (u32, &str, usize, u32, u32),
        found: &mut u32,
        misfit: &mut Option<String>,
    ) -> bool {
        if *found != u32::MAX {
            return false;
        }
        if method_suffix == "OpEq" && want == 2 && self.content_comparable(concrete_nr) {
            return true;
        }
        // `@FR-Op-EnumNum`, `@FR-Op-Bound`, `@C204` — a plain enum meets `Ordered` by its
        // declaration: a generic body's `<` is the enum's own, and its `<=>` the variant numbers'.
        if method_suffix.trim_start_matches('#') == "compare"
            && want == 2
            && self.data.def(child_nr).operator_form()
            && matches!(
                self.data.def(concrete_nr).returned().base(),
                Type::Enum(_, false, _)
            )
            && crate::keys::enum_declared_order_enabled()
        {
            return true;
        }
        if method_suffix != Data::TO_TEXT_KEY
            || want != 1
            || !self.data.def(child_nr).operator_form()
        {
            return false;
        }
        // The key finds only an `operator to_text` (`@FR-Op-Name`); a PLAIN `fn to_text` the
        // type declares is asked by its name, so `@FR-Op-Iface` still refuses it below rather
        // than the type passing as structurally printable.
        let raw_found = if raw_found == u32::MAX {
            self.data
                .def_nr(&self.data.method_key(concrete_nr, "to_text", 1))
        } else {
            raw_found
        };
        if raw_found == u32::MAX {
            self.structurally_printable(concrete_nr)
        } else if self.data.def(raw_found).operator_form() {
            true
        } else {
            *found = raw_found;
            *misfit = None;
            false
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_member_verdict(
        &self,
        child_nr: u32,
        found: u32,
        concrete_nr: u32,
        concrete_type: &Type,
        method_suffix: String,
        misfit: Option<String>,
        unoverridden_defaults: &mut Vec<(u32, String, u32)>,
        out: &mut Vec<String>,
    ) {
        let default_tmpl = self.data.interface_default_fn(child_nr);
        if let Some(msg) = misfit {
            out.push(msg);
        } else if found == u32::MAX && default_tmpl != u32::MAX {
            // `@FR-G-Default` — omitted member satisfied by the interface's default body.
            unoverridden_defaults.push((child_nr, method_suffix, default_tmpl));
        } else if self.data.def(child_nr).operator_form()
            && if found == u32::MAX {
                self.plain_method_of_form(&method_suffix, concrete_type)
            } else {
                !self.data.def(found).operator_form()
            }
        {
            // `@FR-Op-Iface` — a member written `operator` is met only by an `operator`
            // definition; a plain `fn` of the name is an ordinary method, which the operator's
            // key does not even find (`@FR-Op-Name`): name it, and the declaration to write.
            let shown = Data::form_of_key(&method_suffix);
            out.push(format!(
                "`{shown}` is a plain `fn`, and the interface asks for `operator {shown}`"
            ));
        } else if found == u32::MAX {
            out.push(self.missing_member(&method_suffix, child_nr, concrete_type));
        } else if let Some(msg) =
            self.return_type_mismatch(child_nr, found, concrete_nr, &method_suffix)
        {
            out.push(msg);
        }
    }

    /// `@FR-G-Default` (`@C80`) — detect a cycle in the call graph restricted to the defaulted
    /// members of an interface that `concrete_nr` left un-overridden.
    fn find_default_method_cycle(&self, defaults: &[(u32, String, u32)]) -> Option<String> {
        let n = defaults.len();
        let arities: Vec<usize> = defaults
            .iter()
            .map(|(child_nr, _, _)| Self::visible_arity(&self.data, *child_nr))
            .collect();
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (u, (_, _, tmpl_nr)) in defaults.iter().enumerate() {
            self.data.body(*tmpl_nr).code.walk(&mut |v| {
                if let crate::data::Value::Call(callee, _) = v
                    && (*callee as usize) < self.data.definitions.len()
                {
                    let cname = self.data.def(*callee).name();
                    for (w, (_, other_name, _)) in defaults.iter().enumerate() {
                        if Data::is_bound_stub_for(cname, other_name, arities[w])
                            && !adj[u].contains(&w)
                        {
                            adj[u].push(w);
                        }
                    }
                }
            });
        }
        let mut state = vec![0u8; n];
        let mut stack: Vec<usize> = Vec::new();
        fn dfs(
            u: usize,
            adj: &[Vec<usize>],
            defaults: &[(u32, String, u32)],
            state: &mut [u8],
            stack: &mut Vec<usize>,
        ) -> Option<String> {
            state[u] = 1;
            stack.push(u);
            for &w in &adj[u] {
                if state[w] == 1 {
                    let start = stack.iter().position(|&x| x == w).unwrap_or(0);
                    let mut names: Vec<&str> = stack[start..]
                        .iter()
                        .map(|&i| defaults[i].1.as_str())
                        .collect();
                    names.push(defaults[w].1.as_str());
                    return Some(names.join(" -> "));
                }
                if state[w] == 0
                    && let Some(found) = dfs(w, adj, defaults, state, stack)
                {
                    return Some(found);
                }
            }
            stack.pop();
            state[u] = 2;
            None
        }
        for i in 0..n {
            if state[i] == 0
                && let Some(cycle) = dfs(i, &adj, defaults, &mut state, &mut stack)
            {
                return Some(cycle);
            }
        }
        None
    }

    /// Check that the concrete type (identified by `concrete_nr`) implements every
    /// interface in `g_nr`'s bounds, and that each companion it binds to an associated type
    /// satisfies that type's declared bound.  Returns `true` if satisfied (or no bounds),
    /// `false` and a diagnostic per failure otherwise.
    ///
    /// Enforces @FR-G-Sat: satisfaction is STRUCTURAL and judged at the point of use — a
    /// type satisfies an interface exactly when the required methods are VISIBLE there.
    /// No `impl` declaration exists to consult, so having the methods IS satisfying, and
    /// [`Self::satisfaction_messages`] is the only thing that decides it.
    ///
    /// `assoc` is what [`Self::try_generic_instantiation`] already inferred for this
    /// monomorph — passed in rather than recomputed, so a companion the implementor cannot
    /// agree on is reported once, not once per place that asks.
    pub(super) fn check_satisfaction(
        &mut self,
        g_nr: u32,
        var_bindings: &[(u32, Type)],
        assoc: &[(u32, Type)],
    ) -> bool {
        let messages = self.satisfaction_messages(g_nr, var_bindings, assoc);
        for message in &messages {
            let msg =
                crate::diagnostics::diagnostic_format(Level::Error, format_args!("{message}"));
            let peek_pos = self.lexer.peek().position;
            self.lexer.pos_diagnostic(Level::Error, &peek_pos, &msg);
        }
        messages.is_empty()
    }

    /// `@FR-G-Mono` — an instance is what its hand-written twin would be, so a type the twin
    /// could not declare is refused where the variable is bound: a keyed collection as a vector
    /// element (@C114), a nullable tuple in a field or an element (@C119).  Reports the first of
    /// `types` that holds one; `true` where none does.
    pub(super) fn check_instance_shapes(&mut self, types: &[Type]) -> bool {
        let mut seen = std::collections::HashSet::new();
        let Some(part) = types
            .iter()
            .find_map(|tp| self.undeclarable_part(tp, false, &mut seen))
        else {
            return true;
        };
        if !self.refuse_keyed_vector_element(&part) {
            self.refuse_nullable_tuple(&part);
        }
        false
    }

    /// [`Self::check_instance_shapes`] of a type instance the program names or builds, reported
    /// where it is first met.  On pass 2: an error in pass 1 ends the parse there.
    pub(super) fn check_named_instance(&mut self, inst: u32) {
        if self.first_pass
            || inst == u32::MAX
            || self.data.is_open_instance(inst)
            || self.refused_shapes.contains(&inst)
        {
            return;
        }
        let named = self.data.def(inst).returned().clone();
        if !self.check_instance_shapes(&[named]) {
            self.refused_shapes.insert(inst);
        }
    }

    /// The part of `tp` no declaration can spell: the tuple of a stored `(…)?`, or a vector's
    /// keyed element.  `stored` is true inside a field or an element; a nullable tuple that is
    /// only passed or answered is no stored form.
    fn undeclarable_part(
        &self,
        tp: &Type,
        stored: bool,
        seen: &mut std::collections::HashSet<u32>,
    ) -> Option<Type> {
        match tp {
            Type::Optional(inner) => match inner.base() {
                Type::Tuple(_) if stored => Some((**inner).clone()),
                Type::Reference(d, _) if stored && self.data.is_tuple_def(*d) => {
                    Some(Type::Tuple(self.stored_tuple_elements(inner)))
                }
                _ => self.undeclarable_part(inner, stored, seen),
            },
            Type::RefVar(inner) | Type::Rewritten(inner) => {
                self.undeclarable_part(inner, stored, seen)
            }
            Type::Vector(elm, _) if crate::parser::vectors::is_keyed(elm.base()) => {
                Some((**elm).clone())
            }
            Type::Vector(elm, _) => self.undeclarable_part(elm, true, seen),
            Type::Tuple(members) => members
                .iter()
                .find_map(|m| self.undeclarable_part(m, stored, seen)),
            Type::Reference(d, _) | Type::Enum(d, _, _) => {
                let def = self.data.def(*d);
                let tuple = self.data.is_tuple_def(*d);
                if (def.instance_of == u32::MAX && !tuple)
                    || self.data.is_open_instance(*d)
                    || !seen.insert(*d)
                {
                    return None;
                }
                let variants = (0..self.data.definitions())
                    .filter(|v| {
                        matches!(tp.base(), Type::Enum(..)) && self.data.def(*v).parent == *d
                    })
                    .collect::<Vec<_>>();
                std::iter::once(*d).chain(variants).find_map(|r| {
                    self.data
                        .def(r)
                        .attributes()
                        .iter()
                        .find_map(|a| self.undeclarable_part(&a.typedef, !tuple || stored, seen))
                })
            }
            _ => None,
        }
    }

    /// Does the type `concrete_nr` satisfy every bound of the template `g_nr` — the question
    /// [`Self::check_satisfaction`] reports on, answered without reporting.  Selection asks it
    /// of each template member of an overload set (`D-Rank`: a template takes a call where its
    /// variables bind AND its bounds hold), and a template whose bounds fail is simply not a
    /// candidate there; the diagnostic belongs to the instantiation that goes ahead anyway.
    pub(crate) fn satisfies(&self, g_nr: u32, var_bindings: &[(u32, Type)]) -> bool {
        let (assoc, clashes) = self.infer_associated(g_nr, var_bindings);
        clashes.is_empty()
            && self
                .satisfaction_messages(g_nr, var_bindings, &assoc)
                .is_empty()
    }

    /// A type's name as a message shows it: a type-variable placeholder by the spelling its
    /// header wrote (`T`, not the `T#4` key a second variable spelled alike is minted under).
    pub(super) fn shown_type_name(&self, d_nr: u32) -> String {
        let name = self.data.def(d_nr).name();
        if self.data.is_type_var_placeholder(d_nr) {
            Data::type_var_spelling(name).to_string()
        } else {
            name.to_string()
        }
    }

    /// The bounds of the template `g_nr`'s variable `holder`: the variable's own, recorded on
    /// its placeholder (@PLN165 C2), or — for the first variable of a template whose
    /// placeholder carries none (`LOFT_NO_SEVERAL_VARS=1`, an image cached before) — the
    /// template's list, which is the first variable's.
    pub(super) fn var_bounds(&self, g_nr: u32, holder: u32, first: bool) -> Vec<u32> {
        let own = &self.data.definitions[holder as usize].bounds;
        if !own.is_empty() {
            self.data.expand_interface_bounds(own)
        } else if first {
            self.data
                .expand_interface_bounds(&self.data.definitions[g_nr as usize].bounds)
        } else {
            Vec::new()
        }
    }

    /// Every reason `concrete_nr` fails `g_nr`'s bounds and its associated types' bounds, as
    /// the words a diagnostic prints — empty when it satisfies them.  The one home of the
    /// judgement [`Self::check_satisfaction`] and [`Self::satisfies`] both read.
    #[expect(
        clippy::too_many_lines,
        reason = "each variable's binding judged against its own bounds and its associated types', in one place"
    )]
    pub(super) fn satisfaction_messages(
        &self,
        g_nr: u32,
        var_bindings: &[(u32, Type)],
        assoc: &[(u32, Type)],
    ) -> Vec<String> {
        let mut messages: Vec<String> = Vec::new();
        // Each variable's binding against ITS OWN bounds (@PLN165 C2): `<K: Named, V: Named>`
        // judges `V`'s type too, where the template's list held `K`'s alone and a `text`
        // bound to `V` passed unchecked — its stub then resolved to nothing and answered
        // empty, silently.
        let mut first_concrete = u32::MAX;
        for (i, (holder, bound)) in var_bindings.iter().enumerate() {
            let concrete_nr = self.data.type_def_nr(bound);
            if i == 0 {
                first_concrete = concrete_nr;
            }
            if concrete_nr == u32::MAX {
                continue; // can't check without a concrete type def_nr
            }
            // A tuple is spelled as the author wrote it, not as its synthetic `__tuple<…>`.
            let concrete_name = if matches!(bound.peel_link(), Type::Tuple(_)) {
                bound.source_name(&self.data)
            } else {
                self.shown_type_name(concrete_nr)
            };
            let bounds = self.var_bounds(g_nr, *holder, i == 0);
            // `@C177`, `@FR-G-Sat-Print` — the bound and the formatter ask one question: a
            // function value has no text rendering (a format of one is refused), so it is not
            // `Printable`, although its type is kept as an integer's.
            if matches!(bound.base(), Type::Function(..))
                && let Some(&p) = bounds
                    .iter()
                    .find(|&&b| self.data.def(b).name() == "Printable")
            {
                let shown = bound.source_name(&self.data);
                let iface_name = self.data.def(p).name();
                messages.push(format!(
                    "'{shown}' does not satisfy interface '{iface_name}': a function value has no \
                     text rendering"
                ));
                continue;
            }
            for &iface_nr in &bounds {
                let iface_name = self.data.def(iface_nr).name().to_string();
                let failures = self.satisfaction_failures(iface_nr, concrete_nr);
                let ok_here = failures.is_empty();
                for why in failures {
                    messages.push(format!(
                        "'{concrete_name}' does not satisfy interface '{iface_name}': {why}"
                    ));
                }
                // `@FR-G-Default` × `@FR-G-Companion` — if every method naming `Self.Assoc` was
                // defaulted and `concrete_nr` overrode none of them, no companion type was bound.
                if ok_here {
                    for child in self.data.children_of(iface_nr).collect::<Vec<u32>>() {
                        if self.data.def_type(child) == DefType::Struct
                            && self.has_unbound_defaulted_companion(&bounds, child, concrete_nr)
                        {
                            let ph_name = self.data.def(child).name();
                            let short = ph_name
                                .strip_prefix(&format!("{iface_name}."))
                                .unwrap_or(ph_name);
                            messages.push(format!(
                                "'{concrete_name}' does not satisfy interface '{iface_name}': \
                                 associated type '{short}' is unbound — implement a method naming \
                                 'Self.{short}'"
                            ));
                        }
                    }
                }
            }
            if bounds.len() > 1 && messages.is_empty() {
                self.check_conflicting_bound_defaults(
                    &bounds,
                    concrete_nr,
                    &concrete_name,
                    &mut messages,
                );
            }
        }
        if first_concrete == u32::MAX {
            return messages;
        }
        // The implementor an associated type was read off: the variable whose bounds declare
        // the interface that owns it (@PLN165 C3), the first variable's where none does.
        let implementor_of = |ph: u32| -> String {
            let iface = self.data.def(ph).parent;
            let owner = var_bindings
                .iter()
                .enumerate()
                .find(|(i, (holder, _))| self.var_bounds(g_nr, *holder, *i == 0).contains(&iface));
            let concrete = owner.map_or(first_concrete, |(_, (_, b))| self.data.type_def_nr(b));
            let concrete = if concrete == u32::MAX {
                first_concrete
            } else {
                concrete
            };
            self.shown_type_name(concrete)
        };
        // @PLN125 A2c — the bound declared on an associated type is a promise about the
        // COMPANION, and this is the only place it can be kept: `type Rows: Cursor` says a
        // generic may call `Cursor`'s methods on whatever `open` returns, and the template
        // was typed on exactly that promise.  Checked per monomorph, because the companion
        // is per implementor.
        //
        // The message names all four parties, because three of them are invisible at the
        // call site: the reader wrote `use_it(db)` and gets told about a type they never
        // mentioned, so it has to say how that type was reached.
        for (ph, companion) in assoc {
            let companion_nr = self.data.type_def_nr(companion);
            if companion_nr == u32::MAX {
                continue;
            }
            let ph_name = self.data.def(*ph).name().to_string();
            let companion_name = if matches!(companion.base(), Type::Tuple(_)) {
                companion.source_name(&self.data)
            } else {
                self.shown_type_name(companion_nr)
            };
            let concrete_name = implementor_of(*ph);
            let ph_bounds = self
                .data
                .expand_interface_bounds(&self.data.definitions[*ph as usize].bounds);
            for bound_nr in ph_bounds {
                let bound_name = self.data.def(bound_nr).name().to_string();
                for why in self.satisfaction_failures(bound_nr, companion_nr) {
                    messages.push(format!(
                        "'{concrete_name}' binds '{ph_name}' to '{companion_name}', which does \
                         not satisfy the declared bound '{bound_name}': {why}"
                    ));
                }
            }
        }
        messages
    }

    /// `@FR-G-Default` × `@FR-G-Companion` — true when at least one member of `iface_nr` names
    /// associated-type placeholder `ph`, every such member has a default body, and `concrete_nr`
    /// defines no concrete override for any of them (leaving `ph` with nothing to infer from).
    fn has_unbound_defaulted_companion(&self, bounds: &[u32], ph: u32, concrete_nr: u32) -> bool {
        let concrete_type = self.data.def(concrete_nr).returned().clone();
        let variant_type = (self.data.def_type(concrete_nr) == DefType::EnumValue)
            .then(|| Type::Reference(concrete_nr, crate::data::Deps::none()));
        let mut any_mentions = false;
        let all_children: Vec<u32> = bounds
            .iter()
            .flat_map(|&i| self.data.children_of(i))
            .collect();
        for child_nr in all_children {
            let Some(method) = Self::interface_method_name(&self.data, child_nr) else {
                continue;
            };
            let mentions = self.data.def(child_nr).returned().contains_def(ph)
                || self
                    .data
                    .def(child_nr)
                    .attributes()
                    .iter()
                    .any(|a| a.typedef.contains_def(ph));
            if !mentions {
                continue;
            }
            any_mentions = true;
            let found = variant_type
                .as_ref()
                .map(|v| self.data.find_fn(u16::MAX, &method, v))
                .filter(|d| *d != u32::MAX)
                .unwrap_or_else(|| self.data.find_fn(u16::MAX, &method, &concrete_type));
            if found != u32::MAX {
                return false;
            }
        }
        any_mentions
    }

    /// `@FR-G-Default` — when `<T: A + B>` binds to `concrete_nr` and two distinct bounds both
    /// provide a default for the same `(method, arity)` that `concrete_nr` left un-overridden,
    /// refuse rather than silently picking the first bound's body.
    fn check_conflicting_bound_defaults(
        &self,
        bounds: &[u32],
        concrete_nr: u32,
        concrete_name: &str,
        messages: &mut Vec<String>,
    ) {
        let concrete_type = self.data.def(concrete_nr).returned().clone();
        let variant_type = (self.data.def_type(concrete_nr) == DefType::EnumValue)
            .then(|| Type::Reference(concrete_nr, crate::data::Deps::none()));
        let mut seen: Vec<(String, usize, u32)> = Vec::new();
        for &iface_nr in bounds {
            for child_nr in self.data.children_of(iface_nr).collect::<Vec<u32>>() {
                let Some(method_suffix) = Self::interface_method_name(&self.data, child_nr) else {
                    continue;
                };
                if self.data.interface_default_fn(child_nr) == u32::MAX {
                    continue;
                }
                let want = Self::visible_arity(&self.data, child_nr);
                let params = self.bound_params_at(child_nr, &concrete_type);
                let found = variant_type
                    .as_ref()
                    .map(|v| self.data.find_fn(u16::MAX, &method_suffix, v))
                    .filter(|d| *d != u32::MAX)
                    .unwrap_or_else(|| self.data.find_fn(u16::MAX, &method_suffix, &concrete_type));
                let overridden = found != u32::MAX
                    && (self.data.params_fit(found, &params)
                        || self
                            .data
                            .overload_with_params(&method_suffix, &params)
                            .is_some());
                if overridden {
                    continue;
                }
                if let Some((_, _, prev_iface)) = seen
                    .iter_mut()
                    .find(|(m, a, prev)| *m == method_suffix && *a == want && *prev != iface_nr)
                {
                    // `@FR-G-Iface` — a sub-interface refining a superinterface's default overrides
                    // it rather than conflicting with it.
                    if self.data.interface_extends(*prev_iface, iface_nr) {
                        continue;
                    }
                    if self.data.interface_extends(iface_nr, *prev_iface) {
                        *prev_iface = iface_nr;
                        continue;
                    }
                    let b1 = self.data.def(*prev_iface).name();
                    let b2 = self.data.def(iface_nr).name();
                    messages.push(format!(
                        "'{concrete_name}' inherits conflicting default implementations of \
                         '{method_suffix}' from '{b1}' and '{b2}' — implement 'fn \
                         {method_suffix}(self: {concrete_name}, …)' to choose one"
                    ));
                } else {
                    seen.push((method_suffix, want, iface_nr));
                }
            }
        }
    }

    /// @PLN125 A2a — does the implementor's method return a DIFFERENT named type
    /// than the interface declares?  The message, or `None` when they agree.
    ///
    /// Satisfaction checked only that a method of the right name existed, so an
    /// implementor returning something else was accepted in silence. What saved
    /// most programs is not the check but a coincidence: the generic body is
    /// typed from the INTERFACE's return, so a field the interface's type lacks
    /// fails later with `Unknown field Rows.m` — a message about the wrong type,
    /// at the use site, blaming the caller. Give both structs the same field name
    /// and even that goes quiet.
    ///
    /// Deliberately narrow: it reports only when both sides name a struct or enum
    /// and the definitions DIFFER. That is the unambiguous case and it cannot
    /// false-positive on the two things that legitimately vary — dependency sets
    /// (`text["b"]` vs `text`) and integer ranges. A2c widens this to the
    /// associated-type bound, which is where the remaining shapes belong.
    ///
    /// `Self` in the interface's return substitutes to the concrete type first,
    /// so `fn mk(self: Self) -> Self` against `fn mk(self: A) -> A` agrees.
    /// The visible parameter types an interface member `iface_method` declares, at the
    /// implementor `concrete` (`[Self ↦ C]`).  A parameter typed by one of the interface's own
    /// ASSOCIATED types (`Self.X`) stands for whatever companion the implementor supplies, so
    /// it answers `Unknown` and asks nothing — as [`Self::return_type_mismatch`] leaves such a
    /// return unchecked.
    pub(super) fn bound_params_at(&self, iface_method: u32, concrete: &Type) -> Vec<Type> {
        let self_nr = self.data.def_nr("Self");
        let iface = self.data.def(iface_method).parent;
        self.data
            .def(iface_method)
            .attributes
            .iter()
            .filter(|a| !a.hidden)
            .map(|a| {
                let t = if self_nr == u32::MAX {
                    a.typedef.clone()
                } else {
                    Self::substitute_type(a.typedef.clone(), self_nr, concrete)
                };
                match t.peel_link() {
                    Type::Reference(d, _)
                        if iface != u32::MAX
                            && (self.data.def(*d).parent == iface
                                || self
                                    .data
                                    .interface_extends(iface, self.data.def(*d).parent))
                            && matches!(self.data.def_type(*d), DefType::Struct) =>
                    {
                        if matches!(t.base(), Type::RefVar(_)) {
                            Type::RefVar(Box::new(Type::Unknown(0)))
                        } else {
                            Type::Unknown(0)
                        }
                    }
                    _ => t,
                }
            })
            .collect()
    }

    /// The `(G-Sat)` refusal for a member whose parameter list does not take `params`: the
    /// first position that does not, named as the author wrote both types.
    /// Whether `concrete` has a PLAIN method named like the operator member `key` names —
    /// the `fn plus` an author wrote for `operator plus`, which the key does not reach.
    fn plain_method_of_form(&self, key: &str, concrete: &Type) -> bool {
        let name = Data::form_of_key(key);
        name != key && {
            let d = self.data.find_plain_method(u16::MAX, name, concrete);
            d != u32::MAX && !self.data.def(d).operator_form()
        }
    }

    /// `@FR-G-Sat` with binding.md `(Const-Value)` — a member's `const` is part of its signature:
    /// a generic body hands a `const` value to the member, so an implementation that takes the
    /// parameter plain would write through it.  Judged by the declaration, as every hand-off of
    /// a `const` value is (C124): a plain parameter is refused even where the body only reads.
    /// A scalar or `text` parameter takes its own copy and is not asked; an `operator`'s
    /// operands are read-only whatever they are declared.
    fn const_misfit(&self, member: u32, found: u32, key: &str) -> Option<String> {
        if self.data.def(found).operator_form() {
            return None;
        }
        let want = self
            .data
            .def(member)
            .attributes
            .iter()
            .filter(|a| !a.hidden);
        let have = self.data.def(found).attributes.iter().filter(|a| !a.hidden);
        let method = Data::form_of_key(key);
        want.zip(have)
            .enumerate()
            .find(|(_, (w, h))| {
                w.value_const && !h.value_const && Self::names_callers_value(&h.typedef)
            })
            .map(|(i, (_, h))| {
                // A struct enum's method dispatches to its variants' implementations: the
                // declaration to write is the variant's that takes the parameter plain.
                let tp = match h.typedef.peel_link().base() {
                    Type::Enum(e, true, _) => self
                        .data
                        .children_of(*e)
                        .filter(|&c| self.data.def_type(c) == DefType::EnumValue)
                        .map(|c| Type::Reference(c, crate::data::Deps::none()))
                        .find(|v| {
                            let d = self.data.find_fn(u16::MAX, key, v);
                            d != u32::MAX
                                && self
                                    .data
                                    .def(d)
                                    .attributes()
                                    .iter()
                                    .filter(|a| !a.hidden)
                                    .nth(i)
                                    .is_some_and(|a| !a.value_const)
                        })
                        .unwrap_or_else(|| h.typedef.clone()),
                    _ => h.typedef.clone(),
                };
                format!(
                    "`{method}` takes `{}` plain where the interface declares it `const` — \
                     declare `{}: const {}`",
                    h.name,
                    h.name,
                    tp.source_name(&self.data)
                )
            })
    }

    pub(super) fn param_misfit(&self, found: u32, params: &[Type], method: &str) -> Option<String> {
        let have = self.data.visible_params(found);
        have.iter()
            .zip(params)
            .find(|(h, w)| {
                !self.data.param_fits(h, w)
                    || (!w.is_unknown()
                        && !self.data.mentions_type_var(w)
                        && !self.data.mentions_type_var(h)
                        && matches!(h.base(), Type::RefVar(_))
                            != matches!(w.base(), Type::RefVar(_)))
            })
            .map(|(h, w)| {
                format!(
                    "'{method}' takes '{}' where the interface declares '{}'",
                    h.source_name(&self.data),
                    w.source_name(&self.data)
                )
            })
    }

    /// Does `tp` name one of the interface `iface_method` belongs to's ASSOCIATED types anywhere
    /// in it (`Self.Rows`, `vector<Self.Item>`)?  Such a type stands for whatever companion the
    /// implementor supplies, which `associated_bindings` matches; satisfaction asks nothing of
    /// it.
    pub(super) fn names_associated_type(&self, iface_method: u32, tp: &Type) -> bool {
        let iface = self.data.def(iface_method).parent;
        iface != u32::MAX
            && tp.any_node(&mut |t| {
                matches!(t.base(), Type::Reference(d, _)
                    if (self.data.def(*d).parent == iface
                        || self.data.interface_extends(iface, self.data.def(*d).parent))
                        && matches!(self.data.def_type(*d), DefType::Struct))
            })
    }

    pub(super) fn return_type_mismatch(
        &self,
        iface_method: u32,
        concrete_method: u32,
        concrete_nr: u32,
        method: &str,
    ) -> Option<String> {
        let self_nr = self.data.def_nr("Self");
        if self_nr == u32::MAX {
            return None;
        }
        let want_ref = self.data.def(iface_method).returned_ref;
        let got_ref = self.data.def(concrete_method).returned_ref;
        if want_ref != got_ref {
            // @FR-B-RefType-Return — place-returning `-> &T` and value-returning `-> T` do not
            // satisfy one another across an interface bound.
            let concrete_type = self.data.def(concrete_nr).returned().clone();
            let want = Self::substitute_type(
                self.data.def(iface_method).returned().clone(),
                self_nr,
                &concrete_type,
            );
            let got = self.data.def(concrete_method).returned().clone();
            let fmt_ret = |t: &Type, r: bool| {
                let base = if r && let Type::RefVar(inner) = t.base() {
                    inner.source_name(&self.data)
                } else {
                    t.source_name(&self.data)
                };
                if r {
                    format!("'&{base}'")
                } else {
                    format!("'{base}'")
                }
            };
            return Some(format!(
                "'{method}' returns {} but the interface declares {}",
                fmt_ret(&got, got_ref),
                fmt_ret(&want, want_ref)
            ));
        }
        let concrete_type = self.data.def(concrete_nr).returned().clone();
        let want = Self::substitute_type(
            self.data.def(iface_method).returned().clone(),
            self_nr,
            &concrete_type,
        );
        let got = self.data.def(concrete_method).returned().clone();
        let named = |t: &Type| match t.base() {
            Type::Reference(d, _) | Type::Enum(d, _, _) => Some(*d),
            _ => None,
        };
        let (Some(w), Some(g)) = (named(&want), named(&got)) else {
            // `@FR-G-Sat` — the return is part of the signature for every type, not only for a
            // named one: a `-> float` member met `-> integer` and the generic read the float's
            // bits as an integer.  A return typed by the interface's own associated
            // type asks nothing, as such a parameter does (`bound_params_at`).  A member whose
            // interface member returns nothing may return a value: the generic discards it.
            if matches!(want.base(), Type::Void) || self.names_associated_type(iface_method, &want)
            {
                return None;
            }
            return (!self.data.return_fits(&got, &want)).then(|| {
                let shown = |t: &Type| {
                    if matches!(t.base(), Type::Void) {
                        "nothing".to_string()
                    } else {
                        format!("'{}'", t.source_name(&self.data))
                    }
                };
                format!(
                    "'{method}' returns {} but the interface declares {}",
                    shown(&got),
                    shown(&want)
                )
            });
        };
        if w == g {
            return None;
        }
        // @PLN125 arc A step A2b — the interface declares `Self.X`, an ASSOCIATED type.
        // Its placeholder stands for whatever companion the implementor supplies, so at
        // this step any concrete return satisfies it: there is nothing yet that says which
        // type the companion is.  A2c is what binds the placeholder per monomorph and
        // checks the declared bound; until then the alternative is worse than unchecked —
        // every implementor would be rejected for returning something other than the
        // placeholder itself, which no type can be, so `Self.X` would be unwritable in the
        // very step that introduces it.
        //
        // This widens NOTHING that A2a narrowed: it applies only where the interface's
        // declared return is one of its own associated-type placeholders, which could not
        // be spelled before A2b.
        // The placeholder and the method stub are both children of the interface, so
        // "declared by the interface this method belongs to" is a parent comparison.
        let iface = self.data.def(iface_method).parent;
        if iface != u32::MAX
            && (self.data.def(w).parent == iface
                || self.data.interface_extends(iface, self.data.def(w).parent))
            && matches!(self.data.def_type(w), DefType::Struct)
        {
            return None;
        }
        Some(format!(
            "'{method}' returns '{}' but the interface declares '{}'",
            self.data.def(g).name(),
            self.data.def(w).name(),
        ))
    }

    /// The type a call's argument at `arg` is checked against — the callee's declared
    /// parameter — with, for a GENERIC callee, every type variable the arguments parsed so far
    /// (`types`) have bound replaced by what it bound to.  A short lambda takes its parameter
    /// types from this, so `my_map(a, |x| { x * 10 })` hands `x` the element type of `a`, as
    /// the built-in `map` and a concrete twin do; a variable no earlier argument binds stays
    /// as declared, and the lambda says it cannot infer it.
    pub(crate) fn callee_param_hint(&mut self, d_nr: u32, arg: usize, types: &[Type]) -> Type {
        let declared = self.data.attr_type(d_nr, arg);
        if self.data.def_type(d_nr) != DefType::Generic {
            return declared;
        }
        let Some(bindings) = Self::bind_template(&self.data, d_nr, types) else {
            return declared;
        };
        let mut known: Vec<(u32, Type)> = bindings
            .into_iter()
            .filter(|(_, b)| !b.is_unknown())
            .map(|(v, b)| (v, self.bound_by_answers(d_nr, v, b)))
            .collect();
        let (assoc, _) = self.infer_associated(d_nr, &known);
        known.extend(assoc);
        // Closed: `f: fn(Grid<T>) -> integer` at `T = integer` hands the lambda the call's
        // `Grid<integer>`, where a plain substitution left the open `Grid<T>` (@PLN165 D11).
        let hint = self.close_open(&declared, &known);
        // A callback's RETURN naming a variable no argument has bound yet — `U` in
        // `map_grid<T, U>(g: Grid<T>, f: fn(T) -> U)` — is the lambda's to declare: the hint
        // leaves it open, a short lambda's body gives it (loft#945, as for `map`'s callback),
        // and the call binds `U` from the lambda's type.
        if let Type::Function(params, ret, deps, consts) = hint.base() {
            let unbound: Vec<u32> = Self::template_vars(&self.data, d_nr)
                .into_iter()
                .filter(|v| !known.iter().any(|(h, _)| h == v))
                .collect();
            if unbound.iter().any(|v| self.data.type_mentions(ret, *v)) {
                return Type::Function(
                    params.clone(),
                    Box::new(Type::Unknown(0)),
                    deps.clone(),
                    *consts,
                );
            }
        }
        hint
    }

    /// The type variables of the template `g_nr`: the distinct placeholders its declared
    /// parameters mention, in the order they FIRST appear.  An interface's associated type
    /// (a placeholder whose parent is the interface) is not one — it is bound from the
    /// implementor, not from an argument ([`Self::associated_bindings`]).
    ///
    /// Read off the parameters rather than off the header, so a template loaded from a
    /// cached image answers the same as one parsed here.  Enforces @FR-G-Gen's
    /// `fn f<T>(x: …T…)` ellipsis: a variable may sit anywhere inside a parameter type, so
    /// the walk descends every former the keystone knows ([`Type::for_each_child`]) — a
    /// hand-rolled descent that knew only `vector<T>` once accepted `fn f<T>(x: T?, …)` at
    /// its declaration and reported it as *"Unknown function"* at every call.  The leaf is a
    /// type-var PLACEHOLDER, not any `Reference`, so a parameter that also names a concrete
    /// struct — `(P, T)` — answers with `T`.
    pub(crate) fn template_vars(data: &Data, g_nr: u32) -> Vec<u32> {
        // Through an open instance's arguments too (@PLN165 D5): `b: Box<T>` names `T`.
        let mut found: Vec<u32> = Vec::new();
        for a in data.def(g_nr).attributes().iter().filter(|a| !a.hidden) {
            data.placeholders_in(&a.typedef, &mut found);
        }
        found
            .into_iter()
            .filter(|d| {
                let parent = data.def(*d).parent;
                !((parent as usize) < data.definitions.len()
                    && data.def_type(parent) == DefType::Interface)
            })
            .collect()
    }

    /// What each of `g_nr`'s type variables binds to at a call whose argument types are
    /// `types` — [`Self::resolve_type_var`] over every (declared parameter, argument) pair,
    /// the first pair that relates deciding.  A variable no argument binds answers
    /// `Type::Unknown(0)`; `None` when the template has no variable at all.
    pub(crate) fn bind_template(
        data: &Data,
        g_nr: u32,
        types: &[Type],
    ) -> Option<Vec<(u32, Type)>> {
        let vars = Self::template_vars(data, g_nr);
        if vars.is_empty() {
            return None;
        }
        let params = data.def(g_nr).attributes();
        Some(
            vars.into_iter()
                .map(|v| {
                    let bound = params
                        .iter()
                        .zip(types)
                        .map(|(p, t)| Self::resolve_type_var(data, &p.typedef, v, t))
                        .find(|r| !r.is_unknown())
                        .unwrap_or(Type::Unknown(0));
                    // `@FR-C-Var` — a list or a generic struct the signature makes of `T` holds
                    // values of the enum; a `T` on its own is what the call hands it.
                    let held = params
                        .iter()
                        .map(|p| &p.typedef)
                        .chain([data.def(g_nr).returned()])
                        .any(|t| Self::holds_type_var(data, t, v));
                    let bound = if held {
                        Self::whole_element(data, bound)
                    } else {
                        bound
                    };
                    // …and so it is where a function the call is given answers another variant.
                    let bound =
                        if params.iter().zip(types).any(|(p, t)| {
                            Self::argument_gives_another(data, &p.typedef, v, &bound, t)
                        }) {
                            Self::whole_element(data, bound)
                        } else {
                            bound
                        };
                    (v, bound)
                })
                .collect(),
        )
    }

    /// Unify a template parameter type with a concrete argument type to extract
    /// what the type variable `tv_nr` resolves to.
    ///
    /// The binding half of @FR-G-Mono — *"a call `f(ā)` with concrete argument types C̄
    /// specialises f"* — and the read twin of the declaration check that @FR-G-Gen's
    /// `…T…` is satisfied.  Both descend `Type::for_each_child`, so a declaration the
    /// parser accepts is one an instantiation can reach.
    /// E.g. template `vector<T>` + concrete `vector<integer>` → `integer`.
    pub(super) fn resolve_type_var(
        data: &Data,
        template_tp: &Type,
        tv_nr: u32,
        concrete_tp: &Type,
    ) -> Type {
        Self::resolve_type_var_in(data, template_tp, tv_nr, concrete_tp, true)
    }

    /// What `T` is where the element of a template's `vector<T?>` meets an element of type
    /// `concrete_tp`: that type without its `?`, however the element spells it.
    fn element_binding_of(data: &Data, concrete_tp: &Type) -> Type {
        if let Some(payload) = data.nullable_struct_payload(concrete_tp)
            && data.is_nullable_wrapper(concrete_tp)
        {
            return Type::Reference(payload, crate::data::Deps::none());
        }
        match concrete_tp.base() {
            Type::Null | Type::Void | Type::Never => Type::Unknown(0),
            Type::Reference(c, _) if data.element_holder_var(*c).is_some() => Type::Reference(
                data.element_holder_var(*c).unwrap_or(*c),
                crate::data::Deps::none(),
            ),
            other => other.without_deps(),
        }
    }

    /// `@FR-L-Null-Tag` — the tag is how a list STORES the `S?` its author wrote, so a variable
    /// that names the list's element is `S?`; inside a template a `vector<U?>` holds `U`'s element
    /// holder, and the variable is `U?`.  `None` for an element stored as it is written.
    fn absent_element_of(data: &Data, held: &Type) -> Option<Type> {
        let record = if data.is_nullable_wrapper(held) {
            data.nullable_struct_payload(held)?
        } else if let Type::Reference(holder, _) = held.base() {
            data.element_holder_var(*holder)?
        } else {
            return None;
        };
        Some(Type::optional(Type::Reference(
            record,
            crate::data::Deps::none(),
        )))
    }

    /// What `T` is where the template names it alone and the argument is of type `concrete_tp`.
    fn whole_binding_of(data: &Data, concrete_tp: &Type) -> Type {
        match concrete_tp {
            // `null`, a call answering nothing and a value poisoned by its own report
            // name no type: they bind nothing, as in a literal's fields (D4).  A
            // short lambda answering only `null` bound `U` to `null` and minted
            // `Grid<null>`, whose element had no layout (@PLN165 D11).
            Type::Null | Type::Void | Type::Never => Type::Unknown(0),
            // A tuple a callback returns is delivered boxed (loft#1349); the variable is
            // the TUPLE the author wrote, whichever form the argument arrives in —
            // bound to the box on one pass and the tuple on the other, it minted two
            // `Grid<(integer, text)>` (@PLN165 D11).  A member `S?` is stored behind its tag and
            // is `S?` in that tuple (`@FR-L-Null-Tag`, loft#3712).
            Type::Reference(cd, _) if data.boxed_tuple(*cd).is_some() => {
                data.boxed_tuple(*cd).map_or(Type::Unknown(0), |t| {
                    data.untagged_members(&t).without_deps()
                })
            }
            other => other.without_deps(),
        }
    }

    /// `@FR-G-Mono` — what `template_tp` is paired with: a tuple a callback returns arrives boxed
    /// (loft#1349), while the parameter's `fn(T) -> (A, B)` keeps the tuple as written.
    fn written_answer<'a>(
        data: &Data,
        template_tp: &Type,
        concrete_tp: &'a Type,
    ) -> std::borrow::Cow<'a, Type> {
        if matches!(template_tp.base(), Type::Tuple(_))
            && let Type::Reference(c, _) = concrete_tp.base()
            && let Some(boxed) = data.boxed_tuple(*c)
        {
            return std::borrow::Cow::Owned(data.untagged_members(&boxed));
        }
        std::borrow::Cow::Borrowed(concrete_tp)
    }

    /// The members of a tuple, on the stack or stored; `None` for every other type.
    fn tuple_members_of(data: &Data, tp: &Type) -> Option<Vec<Type>> {
        match tp.base() {
            Type::Tuple(ts) => Some(ts.clone()),
            Type::Reference(c, _) if data.is_tuple_def(*c) => Some(
                data.def(*c)
                    .attributes()
                    .iter()
                    .map(|a| a.typedef.clone())
                    .collect(),
            ),
            _ => None,
        }
    }

    /// [`Parser::resolve_type_var`], told whether `concrete_tp` is a VALUE's type (a call's
    /// argument, a field value) or a part of one (an element, a member), where the storage
    /// spelling of a nullable record is the type's own: an instance's `vector<T?>` must name
    /// the `vector<__nullable<S>>` its twin declares.
    fn resolve_type_var_in(
        data: &Data,
        template_tp: &Type,
        tv_nr: u32,
        concrete_tp: &Type,
        value: bool,
    ) -> Type {
        // `Rewritten(T)` is a value-construction marker (e.g. `P { v: 99 }`
        // becoming an Insert sequence) that should not propagate into the
        // bound T — the type variable describes the data shape, not how
        // a particular argument got assembled.  Strip it before unifying.
        if let Type::Rewritten(inner) = concrete_tp {
            return Self::resolve_type_var_in(data, template_tp, tv_nr, inner, value);
        }
        // A `&` link is the same category as the `Rewritten` marker above: it records how
        // the argument is REACHED, not what it IS, and a type variable is bound to the data
        // shape.  @FR-C-Ref says a `&τ` is accepted wherever a `τ` is, so `vector<T>` must
        // unify with a `&vector<integer>` argument exactly as it does with a plain one —
        // without this, `zip_children` pairs `Vector` against `RefVar` and answers "these
        // two types do not relate", which surfaces as "Cannot resolve generic type
        // parameter from argument type" for `sum` / `min_of` / `max_of` and for EVERY
        // user-written generic over a collection.
        if let Type::RefVar(inner) = concrete_tp {
            return Self::resolve_type_var_in(data, template_tp, tv_nr, inner, value);
        }
        // `@FR-L-Null` — the synthetic `__nullable<S>` a nullable record field is stored as is
        // that field's STORAGE spelling of `S?`, and a type variable is bound to what the
        // author wrote.  Bound to the wrapper, `copy(st.opt)` minted a `__nullable<S>`
        // instance whose answer the caller read the payload of and never released — one
        // store per call — where the twin `keep(x: S?)` is clean (`@FR-G-Mono`).
        // `LOFT_NO_NULLABLE_WRAPPER_BIND=1` binds the wrapper again.
        if value
            && matches!(concrete_tp, Type::Enum(_, true, _))
            && data.is_nullable_wrapper(concrete_tp)
            && let Some(payload) = data.nullable_struct_payload(concrete_tp)
            && !crate::env_once!(std::env::var_os("LOFT_NO_NULLABLE_WRAPPER_BIND").is_some())
        {
            let spelled = Type::Optional(Box::new(Type::Reference(
                payload,
                crate::data::Deps::none(),
            )));
            return Self::resolve_type_var_in(data, template_tp, tv_nr, &spelled, value);
        }
        // @FR-F-ParamRef / @FR-G-Mono — a `&` parameter (`a: &T`, `v: &vector<T>`, `s: &T?`)
        // takes a place of the referent type, so the call argument arrives as `τ` while the
        // template parameter is `RefVar(…T…)`.  Peel the parameter's `&` link just like an
        // already-linked argument's above so `T` binds to the referent's data shape.
        if let Type::RefVar(inner) = template_tp.base() {
            return Self::resolve_type_var_in(data, inner, tv_nr, concrete_tp, value);
        }
        match template_tp {
            Type::RefVar(inner) => {
                Self::resolve_type_var_in(data, inner, tv_nr, concrete_tp, value)
            }
            // Same principle as the `Rewritten` strip above: the call-site
            // argument's dep list records what THAT expression borrows in the
            // CALLER's frame — not part of the data shape.  Bound verbatim, it
            // is baked into the instantiated def's attr/return types where the
            // indices are misread as callee attr deps: the instantiation's
            // return then claims to borrow its argument, so the caller never
            // frees the fresh store the method's `__retbuf` delivered (one
            // record leaked per call).
            Type::Reference(d, _) if *d == tv_nr => Self::whole_binding_of(data, concrete_tp),
            // The element of a `vector<T?>` binds `T` to what the argument's element may lack.
            Type::Reference(d, _) if data.element_holder_var(*d) == Some(tv_nr) => {
                Self::element_binding_of(data, concrete_tp)
            }
            // A `T?` template against an argument that is not spelled `Optional`.
            // @PLN25 gives `τ?` and `τ` one runtime layout and `Type::optional`
            // normalises the wrapper away for a scalar, so a nullable `integer`
            // argument arrives as `Integer(nullable)` rather than as
            // `Optional(Integer)` — the same shape, one spelling apart.  Peel the
            // template and unify against the base; the nullability of the binding is
            // the template's to state, not the argument's to carry.
            Type::Optional(inner) if !matches!(concrete_tp, Type::Optional(_)) => {
                Self::resolve_type_var_in(data, inner, tv_nr, concrete_tp.base(), value)
            }
            // An OPEN instance (@PLN165 D5) against an instance of the same template pairs
            // their recorded arguments: `Box<T>` against `Box<integer>` binds `T` to
            // `integer`.  The arguments live in `Data`, where the keystone pairing below
            // does not look.  A generic enum's instance is an `Enum` (@PLN165 D8).
            // An open TUPLE (loft#1868) against a tuple — stack or stored — pairs its members.
            Type::Reference(o, _)
                if data.is_open_instance(*o) && data.def(*o).instance_of == u32::MAX =>
            {
                let Some(members) = Self::tuple_members_of(data, concrete_tp) else {
                    return Type::Unknown(0);
                };
                data.def(*o)
                    .instance_args
                    .iter()
                    .zip(&members)
                    .map(|(t, a)| Self::resolve_type_var_in(data, t, tv_nr, a, false))
                    .find(|r| !r.is_unknown())
                    .unwrap_or(Type::Unknown(0))
            }
            // `@FR-C-Var`, `@FR-G-Type` — a VARIANT of an instance (`o = Yes { v: 5 }` is
            // `Opt<integer>`'s `Yes`) satisfies its enum, so against an open `Opt<T>` it binds
            // through that enum's arguments, as an annotated `o: Opt<integer>` does.  Read as
            // itself it related to nothing, and `has(o)` was refused ("cannot tell what T is")
            // though the literal's field names T (@PLN236 P2-G1).
            // `LOFT_NO_VARIANT_TYPE_BIND=1` reads the variant alone again.
            Type::Reference(o, _) | Type::Enum(o, _, _)
                if data.is_open_instance(*o)
                    && data.def(*o).instance_of != u32::MAX
                    && let Type::Reference(c, deps) = concrete_tp.base()
                    && data.def_type(*c) == DefType::EnumValue
                    && data.def(*c).parent != u32::MAX
                    && data.def(data.def(*c).parent).instance_of == data.def(*o).instance_of
                    && !crate::env_once!(
                        std::env::var_os("LOFT_NO_VARIANT_TYPE_BIND").is_some()
                    ) =>
            {
                let parent = Type::Enum(data.def(*c).parent, true, deps.clone());
                Self::resolve_type_var_in(data, template_tp, tv_nr, &parent, value)
            }
            Type::Reference(o, _) | Type::Enum(o, _, _)
                if data.is_open_instance(*o)
                    && data.def(*o).instance_of != u32::MAX
                    && matches!(concrete_tp.base(), Type::Reference(c, _) | Type::Enum(c, _, _)
                        if data.def(*c).instance_of == data.def(*o).instance_of) =>
            {
                let (Type::Reference(c, _) | Type::Enum(c, _, _)) = concrete_tp.base() else {
                    return Type::Unknown(0);
                };
                data.def(*o)
                    .instance_args
                    .iter()
                    .zip(&data.def(*c).instance_args)
                    .map(|(t, a)| Self::resolve_type_var_in(data, t, tv_nr, a, false))
                    .find(|r| !r.is_unknown())
                    .unwrap_or(Type::Unknown(0))
            }
            Type::Vector(elem, _)
                if matches!(elem.as_ref(), Type::Reference(d, _) if *d == tv_nr)
                    && let Type::Vector(held, _) = concrete_tp.base()
                    && let Some(absent) = Self::absent_element_of(data, held) =>
            {
                absent
            }
            // Every other former descends through the keystone pairing, so a type
            // variable under a `(T, U)`, a `fn(T) -> T`, an `iterator<T>`, a `T?` or
            // a `vector<T>` is found the same way.  `None` is "these two types do not
            // relate", which is what an unbindable argument is.
            _ => match template_tp.zip_children(&Self::written_answer(
                data,
                template_tp,
                concrete_tp,
            )) {
                Some(pairs) => pairs
                    .into_iter()
                    .map(|(t, c)| Self::resolve_type_var_in(data, t, tv_nr, c, false))
                    .find(|r| !r.is_unknown())
                    .unwrap_or(Type::Unknown(0)),
                None => Type::Unknown(0),
            },
        }
    }
}
