// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, functions by name and receiver

//! How a function is found by what it is called with: the key of a receiver and its overloads, a
//! name's mangling, declaring one ([`Data::add_fn`]) and choosing among the candidates of a call.

use super::{
    Argument, Data, DefType, Deps, KeyKind, KeyParts, MAIN_SOURCE, OPERATORS, STD_SOURCE, Type,
    made_key, op_family_member,
};
use crate::diagnostics::{Level, diagnostic_format};
use crate::lexer::Lexer;

impl Data {
    /// The definition key [`Self::add_fn`] registers a function under.
    ///
    /// A METHOD — one whose first parameter is named `self` or `both` — is keyed by its
    /// RECEIVER as well as its name (`t_<LEN><Type>_<name>`), so two types may each carry
    /// a `scale`; everything else is `n_<name>`.  `None` only when the receiver's type is
    /// unknown, which `add_fn` diagnoses.
    ///
    /// A caller that has to FIND a definition `add_fn` made must ask here rather than
    /// spell `n_<name>` itself.  A default value lowered into a function of its own takes
    /// the earlier parameters it reads, so a default inside a method may be a method too
    /// — and looking for the plain key missed it, leaving the pass-1 body (which could
    /// not resolve a name declared later in the file) to reach codegen unrepaired
    /// (loft#1086).
    /// The type definition a method's RECEIVER names — what the method is a method OF —
    /// whatever spelling declares it.  `u32::MAX` when the definition takes no receiver.
    ///
    /// Nullability is not part of that name.  `fn_key` keys `t_<τ>_m` and `t_<τ?>_m` apart so
    /// the two are distinct OVERLOADS (@PLN25), and `find_fn` reaches the `τ?` one from a
    /// dense receiver when no dense one is declared — so the methods of `τ` and the methods
    /// of `τ?` are ONE set, and every site that enumerates it must see both spellings
    /// (@FR-F-Recv).  The variant dispatcher is that enumeration: asked bare, a
    /// `fn area(self: Square?)` was no implementation of `Square` at all, so the arm was
    /// never emitted and a dispatch on that variant answered another variant's bytes.
    #[must_use]
    pub fn receiver_def_nr(&self, d_nr: u32) -> u32 {
        match self
            .def(d_nr)
            .attributes()
            .first()
            .map(|a| a.typedef.peel_link())
        {
            Some(Type::Reference(nr, _)) => *nr,
            _ => u32::MAX,
        }
    }

    /// The key spelling of one TYPE: its def's name, `?`-suffixed for a nullable one — what
    /// a definition's parameter contributes to its key, and what a call's argument is matched
    /// against.  `None` for a type with no def to name (a `Function`).
    #[must_use]
    pub(crate) fn type_spelling(&self, tp: &Type) -> Option<String> {
        let tn = self.type_def_nr(tp);
        (tn != u32::MAX).then(|| Self::sig_type_name(&self.key_type_name(tn), tp))
    }

    /// The one answer to *"which type is this, for a key or a rank?"* — [`Self::identity_spelling`],
    /// or with `LOFT_NO_ELEMENT_KEY=1` the erasing [`Self::type_spelling`] (@PLN165 B1).  `None`
    /// only in the erasing form, for a type with no def to name.
    #[must_use]
    pub(crate) fn key_identity(&self, tp: &Type) -> Option<String> {
        if crate::keys::element_key_enabled() {
            Some(self.identity_spelling(tp))
        } else {
            self.type_spelling(tp)
        }
    }

    /// Every DECLARED parameter's spelling joined with `#` — the FULL spelling a definition
    /// is keyed by when its name has several (`Disp-Key`, @PLN162).  `#` is the separator
    /// [`Self::bound_stub_name`] already relies on: no identifier can contain it, and the
    /// native emitter flattens it.  Hidden parameters (a return buffer) are not part of a
    /// signature and are skipped.  Each type is its [`Self::key_identity`], so
    /// `vector<integer>` and `vector<text>` are two keys, as `u8` and `u16` are (@PLN165 B1);
    /// `None` only under `LOFT_NO_ELEMENT_KEY=1`, for a parameter with no spelling.
    #[must_use]
    pub(crate) fn full_spelling<'a>(
        &self,
        params: impl Iterator<Item = &'a Type>,
    ) -> Option<String> {
        let params: Vec<&Type> = params.collect();
        // @PLN165 B2 — a TEMPLATE's parameters are keyed up to renaming its variables: each is
        // written as its position among the variables in order of first appearance, with its
        // bound set (`$0:Ordered`), so `f<T>(v: vector<T>)` and `f<U>(v: vector<U>)` are one key
        // — the redefinition they are — while `f<T: A>` and `f<T: B>` are two.
        let mut vars: Vec<(u32, String)> = Vec::new();
        for tp in &params {
            tp.any_node(&mut |t| {
                if let Type::Reference(d, _) = t.base()
                    && (*d as usize) < self.definitions.len()
                    && self.is_type_var_placeholder(*d)
                    && !vars.iter().any(|(v, _)| v == d)
                {
                    let bounds = self.type_var_bound_keys.get(d).cloned().unwrap_or_default();
                    let label = if bounds.is_empty() {
                        format!("${}", vars.len())
                    } else {
                        format!("${}:{bounds}", vars.len())
                    };
                    vars.push((*d, label));
                }
                false
            });
        }
        let mut parts = Vec::new();
        for tp in params {
            if vars.is_empty() {
                parts.push(self.key_identity(tp)?);
            } else {
                parts.push(self.identity_with_vars(tp, &vars));
            }
        }
        Some(parts.join("#"))
    }

    /// Does the author's overload set `routines` own its dispatch over the enum `e_nr`, so that
    /// @F20 synthesises no enum-level dispatcher for it (@PLN162)?  It does when the set
    /// carries a definition RECEIVING the enum (`hit(e: Entity, …)`, dense or `Entity?`) —
    /// `Disp-Fallback`'s most general type, the author's to write — or a FREE definition
    /// (keyed `f_…`), which is no method and gets no `x.f(…)` spelling; a dispatcher
    /// synthesised beside either would be the same signature twice, or a method spelling for
    /// a name that has none.  And it does when the set dispatches PAST its receiver
    /// ([`Self::dispatches_past_receiver`]).  A `self`/`both` set with none of these keeps
    /// @F20's runtime dispatch.
    #[must_use]
    pub fn overload_set_owns_dispatch(&self, routines: &[u32], e_nr: u32) -> bool {
        routines.iter().any(|&r| {
            self.def(r).name.starts_with("f_")
                || self
                    .visible_params(r)
                    .first()
                    .is_some_and(|t| matches!(t.base(), Type::Enum(e, _, _) if *e == e_nr))
        }) || self.dispatches_past_receiver(routines, e_nr)
    }

    /// Does the overload set `routines` hold two definitions on ONE variant of `e_nr` that
    /// differ in a later parameter (`hits(self: Circle, b: Circle)` beside `hits(self: Circle,
    /// b: Rect)`)?  Such a set dispatches past its receiver, which @F20's one-arm-per-variant
    /// dispatcher cannot say: it kept one definition per variant, took the later parameters
    /// from those, and bound the method spelling to the result — so `a.hits(b)` was refused
    /// on argument 2 while `hits(a, b)` dispatched, and a declaration order that kept arms
    /// with different later parameters refused the whole set (@FR-F-Recv).  The
    /// `self: V` / `self: V?` pair is ONE definition per variant for this question, and so is
    /// a pair differing only in a later parameter's nullability, so neither is compared.
    #[must_use]
    pub fn dispatches_past_receiver(&self, routines: &[u32], e_nr: u32) -> bool {
        let mut seen: Vec<(u32, Option<String>)> = Vec::new();
        for &r in routines {
            let params = self.visible_params(r);
            let Some(Type::Reference(v, _)) = params.first().map(|t| t.base()) else {
                continue;
            };
            if self.def(*v).def_type != DefType::EnumValue || self.def(*v).parent != e_nr {
                continue;
            }
            let rest = self.full_spelling(params[1..].iter().map(|t| t.base()));
            if seen.iter().any(|(sv, sr)| sv == v && *sr != rest) {
                return true;
            }
            seen.push((*v, rest));
        }
        false
    }

    /// The definitions of `name`'s overload set — the routines its bare `Dynamic` dispatcher
    /// carries — or none when the name is no set.
    pub(crate) fn overload_routines(&self, name: &str) -> Vec<u32> {
        self.set_members(self.def_nr(name))
    }

    /// The same of the set `name` names in the file of definition `d` ([`Self::def_nr_seen_by`]).
    pub(crate) fn overload_routines_seen_by(&self, d: u32, name: &str) -> Vec<u32> {
        self.set_members(self.def_nr_seen_by(d, name))
    }

    /// The members of overload set `main`; none when it is no set.
    pub(crate) fn set_members(&self, main: u32) -> Vec<u32> {
        if main == u32::MAX || self.def(main).def_type != DefType::Dynamic {
            return Vec::new();
        }
        self.def(main)
            .attributes
            .iter()
            .filter_map(|a| match a.typedef.base() {
                Type::Routine(r) => Some(*r),
                _ => None,
            })
            .collect()
    }

    /// The parameter types a caller writes for `d_nr` — its hidden buffers left out.
    /// `@FR-Disp-Hint` — does the call `name(receiver, …)` (either spelling) reach an overload set
    /// in which SEVERAL members take `receiver`?  Then no single definition may steer how the
    /// arguments parse: an untyped `|x|` lambda, or a literal needing a width, would be typed by
    /// whichever member is asked — the first declared — and the call would then select that
    /// member because of the type the hint gave it.  A set whose members take DIFFERENT receivers
    /// keeps the receiver's own member as its hint: the receiver is typed before the arguments
    /// are read (`F-Recv`), so it already names one definition.
    #[must_use]
    pub fn receiver_shared_in_set(&self, name: &str, receiver: &Type) -> bool {
        let source = self.receiver_overload_source(name, receiver);
        let main = self.source_nr(source, name);
        if main == u32::MAX || self.def(main).def_type != DefType::Dynamic {
            return false;
        }
        let receiver = match receiver.base() {
            Type::RefVar(inner) => inner.base().clone(),
            other => other.clone(),
        };
        self.def(main)
            .attributes
            .iter()
            .filter_map(|a| match a.typedef.base() {
                Type::Routine(r) => Some(*r),
                _ => None,
            })
            .filter(|&r| {
                self.visible_params(r)
                    .first()
                    .is_some_and(|p| self.param_fits(&receiver, p))
            })
            .count()
            > 1
    }

    pub(crate) fn visible_params(&self, d_nr: u32) -> Vec<&Type> {
        self.def(d_nr)
            .attributes
            .iter()
            .filter(|p| !p.hidden)
            .map(|p| &p.typedef)
            .collect()
    }

    /// The full spelling of a registered definition's declared parameters.
    #[must_use]
    pub(super) fn def_full_spelling(&self, d_nr: u32) -> Option<String> {
        self.full_spelling(
            self.def(d_nr)
                .attributes
                .iter()
                .filter(|a| !a.hidden)
                .map(|a| &a.typedef),
        )
    }

    /// `Disp-Key` (@PLN162): make `fn_name` an OVERLOAD SET — the bare `Dynamic` dispatcher
    /// exists, the way a `both` name always registers one, and carries `incumbent` as an
    /// attribute labelled by its spelling.  A free incumbent is re-keyed from `n_<name>` to
    /// its full spelling, so the name offers no parse hint (`Disp-Hint`) and the sites that
    /// read `n_<name>` as THE definition find none, exactly as they do for a `both` name.
    /// The `self`/`both` METHODS named `fn_name` that source `source` declares, on any
    /// receiver — what a free generic of the name joins in one overload set (@PLN165 B4).
    fn methods_named(&self, fn_name: &str, source: u16) -> Vec<u32> {
        (0..self.definitions.len() as u32)
            .filter(|&d| {
                let def = &self.definitions[d as usize];
                def.source == source
                    && matches!(def.def_type, DefType::Function | DefType::Generic)
                    && def
                        .attributes
                        .first()
                        .is_some_and(|a| a.name == "self" || a.name == "both")
                    && Self::split_key(&def.name)
                        .is_some_and(|k| k.kind == KeyKind::Method && k.rest == fn_name)
                    && !Self::is_bound_stub_name(&def.name)
            })
            .collect()
    }

    pub(crate) fn admit_overload_set(&mut self, lexer: &mut Lexer, fn_name: &str, incumbent: u32) {
        let mut main = self.def_nr(fn_name);
        if main == u32::MAX {
            main = self.add_def(fn_name, lexer.pos(), DefType::Dynamic);
        }
        let carried = self
            .def(main)
            .attributes
            .iter()
            .any(|a| matches!(a.typedef.base(), Type::Routine(r) if *r == incumbent));
        if carried {
            return;
        }
        let label = if self.def(incumbent).name.starts_with("t_") {
            // A method keeps its `t_<sig0>_<name>` key; its label is that receiver spelling —
            // unless it was moved to its FULL spelling to make room for a receiver-only
            // overload (loft#1811), whose label the receiver spelling then is.
            let receiver = self
                .def(incumbent)
                .attributes
                .first()
                .and_then(|a| self.type_spelling(&a.typedef))
                .unwrap_or_default();
            if self.def(incumbent).name == Self::mangle_method(&receiver, fn_name) {
                receiver
            } else {
                self.def_full_spelling(incumbent).unwrap_or(receiver)
            }
        } else {
            let Some(full) = self.def_full_spelling(incumbent) else {
                return;
            };
            let old = self.def(incumbent).name.clone();
            let src = self.def(incumbent).source;
            let new = Self::mangle_free_overload(&full, fn_name);
            self.def_names.remove(&old, src);
            self.def_names.insert(&new, src, incumbent);
            self.definitions[incumbent as usize].name = new;
            full
        };
        let a_nr = self.add_attribute(lexer, main, &label, Type::Routine(incumbent));
        self.definitions[main as usize].attributes[a_nr].mutable = false;
        self.definitions[main as usize].attributes[a_nr].constant = true;
    }

    /// Rename the label `member` carries in `fn_name`'s overload set to `label` — nothing when
    /// it is no member yet (loft#1811).
    fn relabel_overload(&mut self, fn_name: &str, member: u32, label: &str) {
        let main = self.def_nr(fn_name);
        if main == u32::MAX || self.def(main).def_type != DefType::Dynamic {
            return;
        }
        let Some(a_nr) = self
            .def(main)
            .attributes
            .iter()
            .position(|a| matches!(a.typedef.base(), Type::Routine(r) if *r == member))
        else {
            return;
        };
        let old = self.def(main).attributes[a_nr].name.clone();
        let def = &mut self.definitions[main as usize];
        def.attr_names.remove(&old);
        def.attr_names.insert(label.to_string(), a_nr);
        def.attributes[a_nr].name = label.to_string();
    }

    /// The refusal of a definition whose name `winner` already holds.  A program's function
    /// under a standard-library FREE function's name (`n_…`) says so — that name is reserved for
    /// the standard library, whatever the parameters — rather than reading as a duplicate of the
    /// program's own.  Every other collision keeps naming where the first definition is
    /// (loft#863), a standard-library METHOD set among them: @C95 refuses a free function there
    /// only for the method's own first-parameter type, so "reserved whatever the parameters"
    /// would be false for it.
    fn redefinition_text(&self, lexer: &Lexer, winner: u32, fn_name: &str) -> String {
        // An operator's key reads as its form (`@FR-Op-Name`).
        let name = Self::form_of_key(fn_name.strip_prefix("n_").unwrap_or(fn_name));
        let at = &self.def(winner).position;
        // …and an operator function the stdlib keeps under its own `Op…` name (`OpNot`).
        if (self.def(winner).name.starts_with("n_") || self.def(winner).is_operator())
            && crate::file_access::is_stdlib_source(at.file.as_str())
            && !crate::file_access::is_stdlib_source(lexer.pos().file.as_str())
        {
            format!(
                "`{name}` is a standard-library function, and its name is reserved for it: a program cannot define its own `{name}` (the standard library's is at {at}); choose another name"
            )
        } else {
            format!("Cannot redefine '{name}' (already defined at {at})")
        }
    }

    /// One overload as a reader sees it, `name(τ₁, τ₂)` over its declared parameters — the
    /// ONE rendering both call spellings' diagnostics use.
    #[must_use]
    pub fn overload_signature(&self, fn_name: &str, r: u32) -> String {
        self.overload_signature_as(fn_name, r, false)
    }

    /// [`Self::overload_signature`], each parameter with its name where the call gives names.
    pub fn overload_signature_as(&self, fn_name: &str, r: u32, named: bool) -> String {
        let params: Vec<String> = self
            .def(r)
            .attributes
            .iter()
            .filter(|p| !p.hidden)
            .map(|p| {
                let tp = p.typedef.source_name(self);
                if named {
                    format!("{}: {tp}", p.name)
                } else {
                    tp
                }
            })
            .collect();
        // A TEMPLATE member (@PLN165 B3) is named with its header, the way its author wrote
        // it — `show<T: Named>(T)` — so a refusal naming it says which definition it means.
        let mut vars: Vec<String> = Vec::new();
        if self.def_type(r) == DefType::Generic {
            for p in self.def(r).attributes.iter().filter(|p| !p.hidden) {
                p.typedef.any_node(&mut |t| {
                    if let Type::Reference(d, _) = t.base()
                        && (*d as usize) < self.definitions.len()
                        && self.is_type_var_placeholder(*d)
                    {
                        let spelled = Self::type_var_spelling(self.def(*d).name());
                        let bounds = self.type_var_bound_keys.get(d).cloned().unwrap_or_default();
                        let label = if bounds.is_empty() {
                            spelled.to_string()
                        } else {
                            format!("{spelled}: {}", bounds.replace('+', " + "))
                        };
                        if !vars.contains(&label) {
                            vars.push(label);
                        }
                    }
                    false
                });
            }
        }
        if vars.is_empty() {
            format!("{fn_name}({})", params.join(", "))
        } else {
            format!("{fn_name}<{}>({})", vars.join(", "), params.join(", "))
        }
    }

    #[must_use]
    pub fn fn_key(&self, fn_name: &str, arguments: &[Argument]) -> Option<String> {
        let is_self = !arguments.is_empty() && arguments[0].name == "self";
        let is_both = !arguments.is_empty() && arguments[0].name == "both";
        if !is_self && !is_both {
            return Some(format!("n_{fn_name}"));
        }
        let type_nr = self.referent_def_nr(&arguments[0].typedef);
        if type_nr == u32::MAX {
            return None;
        }
        // @PLN25 — the signature key is NULLABILITY-AWARE: a `τ?` receiver/`both`
        // param appends `?` so `min(τ)` and `min(τ?)` are DISTINCT overloads. The
        // `type_def_nr` peel still governs LAYOUT (Optional shares the base's
        // storage); this only distinguishes the def KEY. Gate-OFF no `Optional`
        // exists, so the name is the base — byte-identical.
        // NOT routed through `bound_stub_name` for a holder receiver, though the two spellings
        // then differ: `Self` is itself marked a bound holder, so every interface method
        // declaration would be renamed and no interface would resolve at all (measured — a
        // one-method `Sizable` answered garbage and the stdlib's `sum<T: Addable>` panicked).
        // A DECLARATION keyed here is a concrete function; only the stubs a BOUND mints are
        // keyed per signature (`formal/interfaces.md` `(G-Iface)`).
        let sig = Self::sig_type_name(&self.key_type_name(type_nr), &arguments[0].typedef);
        Some(Self::mangle_method(&sig, fn_name))
    }

    /// The marker that separates a bound HOLDER's method namespace from a concrete type's
    /// (loft#1153).  `#` cannot occur in a loft identifier, so no user type can produce it, and
    /// `opt::names::rust_fn_ident` maps it before any name is emitted.
    pub(super) const HOLDER_MARK: &'static str = "#g";

    /// The largest parameter count (receiver included) a bound-method stub is probed for.
    /// `find_fn` has no arity to offer, so it sweeps this range; the `param-count` advice
    /// already calls eight REQUIRED parameters too many, so a bound method beyond it is not a
    /// shape the language encourages.
    pub(crate) const MAX_BOUND_ARITY: usize = 9;

    /// The ONE spelling of a method's definition key: `t_<LEN><spelling>_<method>`, `LEN` the
    /// length of `spelling` (`CODE.md` § naming).  `spelling` is whatever keys the receiver — a
    /// type's name, `Name?` for a nullable receiver ([`Self::sig_type_name`]), `Name#<arity>`
    /// for a bound holder's stub ([`Self::bound_stub_name`]) — and every site that mints or
    /// seeks such a key spells it here, so a key minted under one spelling is sought under the
    /// same one.  @PLN162 `Disp-Key` widens what the spelling carries; this is where it changes.
    /// Two PREFIX builders stay apart on purpose, because they enumerate a type's keys rather
    /// than name one: the `t_4Self_` scan in `parser/mod.rs` and the REPL's completion prefix.
    #[must_use]
    pub fn mangle_method(spelling: &str, method: &str) -> String {
        Self::assert_spelling_decodes(spelling);
        format!("t_{}{}_{method}", spelling.len(), spelling)
    }

    /// What [`Self::split_key`] relies on to find where `LEN` ends: the length-counted part
    /// never begins with a digit.  A real `assert!`, because `debug_assert!` is compiled out of
    /// this crate — a spelling that broke it would decode to the wrong name in silence.
    fn assert_spelling_decodes(spelling: &str) {
        assert!(
            !spelling.starts_with(|c: char| c.is_ascii_digit()),
            "a definition key's spelling may not begin with a digit: {spelling:?}"
        );
    }

    /// The ONE decoder of a length-counted definition key (@FR-G-Key) — `t_<LEN><spelling>_<rest>` (a
    /// method), `f_<LEN><spelling>_<rest>` (a free member of an overload set) or
    /// `i_<LEN><spelling>_<rest>` (an instance of a generic) — and the inverse of
    /// [`Self::mangle_method`], [`Self::mangle_free_overload`] and [`Self::mangle_instance`].  `LEN` is read as
    /// EVERY leading digit, so a spelling of 100 characters or more decodes like a short one.
    /// `None` for a key of any other shape (`n_…`, an operator, a type), for a `LEN` that runs
    /// past the key, and for a spelling not followed by the `_` separator.
    #[must_use]
    pub fn split_key(name: &str) -> Option<KeyParts<'_>> {
        let (kind, body) = if let Some(body) = name.strip_prefix("t_") {
            (KeyKind::Method, body)
        } else if let Some(body) = name.strip_prefix("i_") {
            (KeyKind::Instance, body)
        } else {
            (KeyKind::FreeOverload, name.strip_prefix("f_")?)
        };
        let digits = body.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let len: usize = body[..digits].parse().ok()?;
        let after = &body[digits..];
        let spelling = after.get(..len)?;
        let rest = after.get(len..)?.strip_prefix('_')?;
        Some(KeyParts {
            kind,
            spelling,
            rest,
        })
    }

    /// The key of a FREE definition that belongs to an overload set (`Disp-Key`, @PLN162):
    /// `f_<LEN><full spelling>_<name>`.  Its own prefix, because `t_` MEANS "a method" to every
    /// reader of a key — the method-receiver hint, the method-path guard, the borrowed-view
    /// rule — and a free overload is not one: it has no receiver and no `x.f(…)` spelling.
    #[must_use]
    pub fn mangle_free_overload(spelling: &str, name: &str) -> String {
        Self::assert_spelling_decodes(spelling);
        format!("f_{}{}_{name}", spelling.len(), spelling)
    }

    /// The key of an INSTANCE of a generic (`D-Key`, @PLN165, @FR-G-Key): `i_<LEN><spelling>_<template>`,
    /// `spelling` every bound type's [`Self::identity_spelling`] joined with `#` in the order the
    /// template's variables first appear, `template` the template's own key.  Its own kind,
    /// because an instance is not a method on its first bound type — keyed as one
    /// (`t_3Cat_count_of`), it took a real method `count_of` on `Cat` for itself — and the
    /// template's key in it keeps two templates of one name from sharing an instance.  The key
    /// keeps its readable characters; the native emitter makes it an identifier.
    #[must_use]
    pub fn mangle_instance(spelling: &str, template: &str) -> String {
        Self::assert_spelling_decodes(spelling);
        format!("i_{}{}_{template}", spelling.len(), spelling)
    }

    /// The full method key for `method` on the definition `type_nr` — the ONE spelling every
    /// site must use, whether `type_nr` is a concrete type or a bound holder.
    ///
    /// `arity` is the number of parameters INCLUDING the receiver.  It reaches the key only for
    /// a bound HOLDER, whose stubs are keyed per signature ([`Self::bound_stub_name`]); a
    /// concrete type's methods keep the `t_<LEN><Type>_<method>` spelling `CODE.md` documents,
    /// because those are resolved by `find_fn` against the argument TYPES and never by name
    /// alone.
    #[must_use]
    pub fn method_key(&self, type_nr: u32, method: &str, arity: usize) -> String {
        let d = &self.definitions[type_nr as usize];
        if d.bound_holder {
            return Self::bound_stub_name(&d.name, method, arity);
        }
        let n = self.key_type_name(type_nr);
        Self::mangle_method(&n, method)
    }

    /// The definition a receiver's methods belong to: the template of an instance of a
    /// generic struct (@PLN165 D6), the receiver's own definition otherwise.
    #[must_use]
    pub fn method_family(&self, type_nr: u32) -> u32 {
        match self.definitions.get(type_nr as usize) {
            Some(d) if d.instance_of != u32::MAX => d.instance_of,
            _ => type_nr,
        }
    }

    /// The definition whose `pub` and file decide a type's visibility (@FR-F-Visible): the
    /// template of an instance of a generic type, the type itself otherwise.  An instance is
    /// minted wherever it is first spelled, so its own `pub_visible` says only whether a `pub`
    /// item's parse minted it.
    #[must_use]
    pub fn visibility_def(&self, type_nr: u32) -> u32 {
        match self.definitions.get(type_nr as usize) {
            Some(d) if d.instance_of != u32::MAX => d.instance_of,
            _ => type_nr,
        }
    }

    /// The name that KEYS a method on `type_nr`: a concrete type's own name, or a bound
    /// holder's marked spelling.
    #[must_use]
    fn key_type_name(&self, type_nr: u32) -> String {
        let d = &self.definitions[type_nr as usize];
        // @PLN165 D6 — a method of a generic struct is keyed on the TEMPLATE, as a `vector<τ>`
        // receiver keys on `vector` (loft#1539): `fn at<T>(self: Grid<T>)` is `t_4Grid_at`, and
        // a call on a `Grid<integer>` looks there.  A concrete `fn at(self: Grid<integer>)`
        // beside it then shares the key and the two form one overload set, ranked as a
        // concrete member beside a template is (arc B).
        if d.instance_of != u32::MAX {
            return self.key_type_name(d.instance_of);
        }
        if d.bound_holder {
            format!("{}{}", d.name, Self::HOLDER_MARK)
        } else {
            d.name.clone()
        }
    }

    /**
    Add a new function to the definitions.
    # Panics
    When the return type cannot be parsed.
    */
    #[expect(
        clippy::too_many_lines,
        reason = "one declaration against all others of its name: each check reads the key and the receiver worked out at the top"
    )]
    pub fn add_fn(&mut self, lexer: &mut Lexer, fn_name: &str, arguments: &[Argument]) -> u32 {
        let is_self = !arguments.is_empty() && arguments[0].name == "self";
        let is_both = !arguments.is_empty() && arguments[0].name == "both";
        let mut name = self.fn_key(fn_name, arguments).unwrap_or_else(|| {
            diagnostic!(
                lexer,
                Level::Error,
                "Unknown type on fn '{fn_name}' argument '{}'",
                arguments[0].name
            );
            String::new()
        });
        // `@FR-Op-Home` (@C206) — an operator on a built-in left operand and a type of this source
        // is keyed by the pair and takes no slot on the built-in type: the stdlib's own
        // operators there are neither met nor joined (`builtin_left_operator` finds it).
        let builtin_left = is_self
            && fn_name.starts_with('#')
            && self
                .builtin_left_operand(
                    &fn_name[1..],
                    &arguments
                        .iter()
                        .filter(|a| !a.name.starts_with("__"))
                        .map(|a| &a.typedef)
                        .collect::<Vec<_>>(),
                )
                .is_some();
        if builtin_left
            && let Some(full) = self.full_spelling(
                arguments
                    .iter()
                    .filter(|a| !a.name.starts_with("__"))
                    .map(|a| &a.typedef),
            )
        {
            name = Self::mangle_method(&full, fn_name);
        }
        // @PLN102 @C97 — a LIBRARY (source ≥ 2, i.e. not the stdlib prelude and not the user's
        // MAIN program) defines its public symbols MODULE-SCOPED: they live under the library's
        // own source and are reached as `lib::name`, never injected into the global namespace.
        // So a library name that exists only in the STDLIB is NOT a redefinition — the two
        // coexist (`shapes::clamp` beside the stdlib `clamp`), which is what lets the stdlib grow
        // without breaking a shipped lib.  Only a clash within the library's OWN source is a real
        // redefinition.  The stdlib (STD_SOURCE) and the user's MAIN program keep the global-scope
        // check (a MAIN top-level def that a stdlib method would silently shadow is a @C95 error).
        let scoped = self.source != STD_SOURCE && self.source != MAIN_SOURCE;
        // `@FR-F-Std` (C23-R6): the stdlib's private items are not in the MAIN program's
        // namespace, so a program's definition under one of their names collides with nothing.
        let own = |data: &Self, nm: &str| -> u32 {
            if scoped {
                data.source_nr(data.source, nm)
            } else {
                data.written_nr(nm)
            }
        };
        // `@FR-F-Hide` — an overload set that a wildcard brought in, with a member of these very
        // parameters, is hidden by the file's own function.
        if !(is_both || is_self)
            && self.source != STD_SOURCE
            && let Some(set) = self.def_names.get(fn_name, self.source)
            && self.def(set).def_type == DefType::Dynamic
            && let Some(full) = self.full_spelling(arguments.iter().map(|a| &a.typedef))
        {
            for own in self.hide_overload_set(fn_name, &full) {
                self.admit_overload_set(lexer, fn_name, own);
            }
        }
        let o_nr = own(self, fn_name);
        // A `Dynamic` def under the bare name is the DISPATCHER a `both:`/`self` function registers
        // its type-overloads against — so a same-named def is not always a redefinition. It is when
        // the bare name is a concrete def (struct/enum/plain fn), or when a plain FREE fn whose
        // first-arg type already HAS a method would be silently shadowed by it: a call `name(x, …)`
        // resolves to the method `t_<sig>_<name>` (the fn's canonical internal name), never the free
        // `n_<name>`. Turn that silent shadow into a clear error (owner 2026-07-15). It is NOT a
        // redefinition when a new `both:`/`self` overload registers on the dispatcher
        // (`abs(integer)`/`abs(single)`/`abs(float)`; a same-type duplicate is caught by the mangled
        // check below), nor when a free fn merely shares a name with a method on another receiver
        // type (`scale(integer,…)` beside `scale(self: Vec,…)`) — arg-type dispatch keeps it live.
        // @FR-F-OneBody — one name has ONE body per receiver type, whichever spelling calls it:
        // `x.doit()` and `doit(x)` must not reach two different functions.  The method key a
        // first parameter of type `tp` gives this name:
        let receiver_key = |data: &Self, tp: &Type| -> Option<String> {
            let tn = data.referent_def_nr(tp);
            (tn != u32::MAX).then(|| {
                Self::mangle_method(&Self::sig_type_name(&data.key_type_name(tn), tp), fn_name)
            })
        };
        // A plain function declared after a `self`/`both` method on its first parameter's type.
        // This used to be refused only when the name also had a bare-name definition — which a
        // `both` method registers and a `self` method does not — so `fn doit(self: Pt)` followed
        // by `fn doit(p: Pt)` compiled, and `doit(p)` silently ran the method.
        // `@FR-N-Shape` — `τ` and `τ?` are one receiver for this question: `(F-Recv)` sends a
        // call to whichever of `m(τ)` / `m(τ?)` is declared, so a plain `m(p: P?)` beside
        // `fn m(self: P)` was reached by neither spelling, dead in silence.  Both method keys
        // are asked; a `self`/`self` pair over `τ` and `τ?` never reaches this test.
        let nullability_twin = |tp: &Type| -> Type {
            if tp.link_nullable() {
                tp.peel_link().clone()
            } else {
                Type::optional(tp.peel_link().clone())
            }
        };
        let shadowed_method = if is_both || is_self {
            None
        } else {
            arguments.first().and_then(|a| {
                [a.typedef.clone(), nullability_twin(&a.typedef)]
                    .iter()
                    .filter_map(|tp| receiver_key(self, tp))
                    .map(|key| own(self, &key))
                    .find(|m| *m != u32::MAX)
            })
        };
        let shadows_a_method = shadowed_method.is_some();
        // …and the other order (@C123): a `self`/`both` method declared after a plain function of its
        // name whose first parameter has the method's receiver type, as a single free
        // definition (`n_<name>`) or as a member of the name's overload set (`f_…`).  Nothing
        // asked this, so the later method took every call and the function went dead in silence.
        let shadowed_free = if is_both || is_self {
            arguments
                .first()
                .and_then(|a| receiver_key(self, &a.typedef))
                .and_then(|key| {
                    let mut candidates = vec![own(self, &format!("n_{fn_name}"))];
                    if o_nr != u32::MAX && self.def(o_nr).def_type == DefType::Dynamic {
                        candidates.extend(self.def(o_nr).attributes.iter().filter_map(|a| {
                            match a.typedef.base() {
                                Type::Routine(r) => Some(*r),
                                _ => None,
                            }
                        }));
                    }
                    candidates.into_iter().find(|&d| {
                        d != u32::MAX
                            && self.def(d).attributes.first().is_some_and(|p| {
                                p.name != "self"
                                    && p.name != "both"
                                    && [p.typedef.clone(), nullability_twin(&p.typedef)]
                                        .iter()
                                        .any(|tp| {
                                            receiver_key(self, tp).as_deref() == Some(key.as_str())
                                        })
                            })
                    })
                })
        } else {
            None
        };
        // `Disp-Key` (@PLN162): the name's bare dispatcher — an overload set, from ANY source
        // visible bare, a `use`d library's included — already carrying a definition with this
        // FULL parameter spelling is the same collision `shadows_a_method` names for a method,
        // and an imported single free `n_<name>` names for itself: two definitions of one
        // signature, and a bare call reaching the imported one while this one sat unreachable
        // in silence (measured: `hit(f: Fire)` beside `use shapes` exporting `hit(Fire)` /
        // `hit(Ice)` answered the library's body).  A definition of ANOTHER spelling joins the
        // dispatch instead, kept live by its argument types — as a free function beside a
        // stdlib `both` set always was.
        let carried_spelling = (o_nr != u32::MAX && self.def(o_nr).def_type == DefType::Dynamic)
            .then(|| self.full_spelling(arguments.iter().map(|a| &a.typedef)))
            .flatten()
            .and_then(|full| {
                self.def(o_nr)
                    .attributes
                    .iter()
                    .find_map(|a| match a.typedef.base() {
                        Type::Routine(r) if self.def_full_spelling(*r).as_ref() == Some(&full) => {
                            Some(*r)
                        }
                        _ => None,
                    })
            });
        if let Some(other) = shadowed_method.or(shadowed_free) {
            let bare = fn_name.strip_prefix("n_").unwrap_or(fn_name);
            diagnostic!(
                lexer,
                Level::Error,
                "Cannot redefine '{bare}' (already defined at {}) — a name has one body per \
                 receiver type, and `x.{bare}(…)` and `{bare}(x, …)` would reach different \
                 functions; declare it once as a `self` method, which takes both spellings, or \
                 rename one",
                self.def(other).position
            );
        } else if o_nr != u32::MAX
            && (self.def(o_nr).def_type != DefType::Dynamic || carried_spelling.is_some())
            // `@FR-Op-Std` — a program's `self` method spelled for an operator the stdlib
            // implements as a free function (`fn OpNot(self: D)` beside `OpNot(v1: boolean)`)
            // is an ordinary method under its own key, said where it is written by the
            // retired-operator warning; it takes no name of the stdlib's.
            && !(is_self
                && self.source != STD_SOURCE
                && self.def(o_nr).source == STD_SOURCE
                && self.def(o_nr).is_operator())
        {
            let text = self.redefinition_text(lexer, carried_spelling.unwrap_or(o_nr), fn_name);
            diagnostic!(lexer, Level::Error, "{text}");
        }
        // loft#940 — the @C97 residual on the FREE-function side, and the only silent corner of
        // the three. `find_fn` resolves the METHOD spelling `t_<sig>_<name>` before the free
        // `n_<name>`, and it reaches that spelling through the STDLIB row from every source —
        // so a library's `fn f(x: τ, …)` is unreachable by its bare name not just from the
        // consumer that imported it, but from the library's own other modules and from the
        // declaring file itself. @C97 keeps the DEFINITION legal on purpose (module-scoped, so
        // the stdlib can grow without breaking a shipped library) and `mylib::f` still reaches
        // it; what it left unsaid is that the bare name now belongs to the stdlib. The MAIN
        // spelling of this clash is the @C95 error above and the `both:`/`self` spelling is the
        // shared-attribute-table error below — this corner only needed a voice.
        if scoped
            && !shadows_a_method
            && !(is_both || is_self)
            && crate::keys::shadowed_by_method_lint_enabled()
            && let Some(arg) = arguments.first()
        {
            let tn = self.referent_def_nr(&arg.typedef);
            if tn != u32::MAX {
                let sig = Self::sig_type_name(&self.key_type_name(tn), &arg.typedef);
                let m_nr = self.def_nr(&Self::mangle_method(&sig, fn_name));
                if m_nr != u32::MAX {
                    // The package short-name for the qualified-call fix line. `use_names`
                    // may hold an alias beside the real name for one source, so take the
                    // lexicographic minimum rather than whichever the hash order offers —
                    // a diagnostic that changes wording run to run is not a contract.
                    let lib = self
                        .use_names
                        .iter()
                        .filter(|(_, s)| **s == self.source)
                        .map(|(n, _)| n.clone())
                        .min()
                        .unwrap_or_default();
                    diagnostic!(
                        lexer,
                        Level::Warning,
                        code = "shadowed-by-method",
                        "`{fn_name}` is also a method on `{sig}` (defined at {}), and a call \
                         `{fn_name}(<{sig}>, …)` resolves the method — so this function is \
                         unreachable by its bare name, here and in anything that imports it",
                        self.def(m_nr).position
                    );
                    lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Conditional,
                        title: format!("rename it — the bare name `{fn_name}` is taken"),
                        condition: Some(
                            "the two are different functions, so callers want to say which"
                                .to_string(),
                        ),
                        edit: None,
                        concept: "module-scoped names",
                        concept_ref: "@F16",
                    });
                    lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Conditional,
                        title: if lib.is_empty() {
                            format!("call it qualified — `<package>::{fn_name}(…)`")
                        } else {
                            format!("call it qualified — `{lib}::{fn_name}(…)`")
                        },
                        condition: Some(
                            "the name is deliberate and every call site can spell the package"
                                .to_string(),
                        ),
                        edit: None,
                        concept: "qualified calls",
                        concept_ref: "@F16",
                    });
                }
            }
        }
        // @C97: a library's mangled name is scoped to its own source.  A made function's
        // incumbent is a made one (C23-R7).
        let mut d_nr = if self.minting_made {
            self.def_names
                .get(&made_key(&name, true), self.source)
                .unwrap_or(u32::MAX)
        } else {
            own(self, &name)
        };
        // `Disp-Key` (@PLN162): a second definition of a name whose parameter types differ
        // from the incumbent's is an OVERLOAD, not a redefinition.  It is keyed by its full
        // parameter spelling, and the name's bare `Dynamic` dispatcher carries every overload
        // the way a `both` name always has.  Within ONE source only: a MAIN definition under
        // a stdlib name stays the refusal below (@C95), and a library's names stay module-scoped
        // (@C97).  The same spelling twice is the redefinition it always was.
        let mut overload_label: Option<String> = None;
        // @PLN165 B4 — a `self` method that joins a free generic's set after registering.
        let mut join_as_method = false;
        // @PLN165 B2 — a TEMPLATE is a member too: an incumbent that is one (`Generic`, set
        // right after it registered), or a newcomer whose parameters name a type variable.
        let generic_members = crate::keys::generic_member_enabled();
        let newcomer_is_template = arguments.iter().any(|a| self.mentions_type_var(&a.typedef));
        let incumbent_joins = |data: &Self, d: u32| match data.def(d).def_type {
            DefType::Function => generic_members || !newcomer_is_template,
            DefType::Generic => generic_members,
            _ => false,
        };
        // `@FR-Disp-Key` — "a consumer's definition of ANOTHER spelling joins" a library's set.
        // A `use`d library's dispatcher is bound under this source's own name table (the
        // import binds it bare); the stdlib's is reached only through the stdlib fallback and
        // keeps the refusal of @C95.  Without this a lone consumer member registered beside the
        // set as a plain `n_<name>` that selection never ranked — `hit(b)` with `b: u8`
        // answered the library's `hit(integer)` in silence — and a third definition re-read
        // every body against that `n_`.
        let library_set = o_nr != u32::MAX
            && self.def(o_nr).def_type == DefType::Dynamic
            && self.def(o_nr).source != STD_SOURCE
            && self.def(o_nr).source != self.source
            && !crate::file_access::is_stdlib_source(lexer.pos().file.as_str());
        if d_nr != u32::MAX
            && incumbent_joins(self, d_nr)
            && (self.def(d_nr).source == self.source
                || (library_set && self.def(d_nr).source == self.def(o_nr).source))
            && let Some(full) = self.full_spelling(arguments.iter().map(|a| &a.typedef))
            && self.def_full_spelling(d_nr).as_ref() != Some(&full)
        {
            let key = if is_self || is_both {
                Self::mangle_method(&full, fn_name)
            } else {
                Self::mangle_free_overload(&full, fn_name)
            };
            // A newcomer whose parameters are the receiver ALONE spells its full key as the
            // receiver key the incumbent method holds — `OpMin(self: V)` after
            // `OpMin(self: V, o: V)`.  The incumbent then moves to ITS full spelling, where
            // `get_fn` looks for a longer method first on pass 2, and the newcomer takes the
            // receiver key it would have held declared first: both orders make one set
            // (loft#1811).  The receiver slot keeps the incumbent — membership, not choice.
            if (is_self || is_both)
                && own(self, &key) == d_nr
                && key == self.def(d_nr).name
                && let Some(inc_full) = self.def_full_spelling(d_nr)
            {
                let moved = Self::mangle_method(&inc_full, fn_name);
                if own(self, &moved) == u32::MAX {
                    let src = self.def(d_nr).source;
                    self.def_names.remove(&key, src);
                    self.def_names.insert(&moved, src, d_nr);
                    self.definitions[d_nr as usize].name = moved;
                    // Already a member (a third definition): its label in the set was the
                    // receiver spelling the newcomer is about to take, so it moves too.
                    self.relabel_overload(fn_name, d_nr, &inc_full);
                }
            }
            if own(self, &key) == u32::MAX {
                self.admit_overload_set(lexer, fn_name, d_nr);
                // `@FR-F-Recv` / `@FR-Disp-Applicable` — `m(τ)` and `m(τ?)` are one receiver's
                // two spellings, and the set decides between them only if it carries both: the
                // `τ?` twin has a key of its own, so no collision admits it, and left outside
                // the set a `τ?` receiver ranked the dense member LOSSY and ran it with
                // `self == null`.  A `both` twin is a member already.
                if is_self || is_both {
                    let twin = self
                        .def(d_nr)
                        .attributes
                        .first()
                        .and_then(|a| receiver_key(self, &nullability_twin(&a.typedef)))
                        .map_or(u32::MAX, |k| own(self, &k));
                    if twin != u32::MAX
                        && self.def(twin).source == self.def(d_nr).source
                        && incumbent_joins(self, twin)
                    {
                        self.admit_overload_set(lexer, fn_name, twin);
                    }
                }
                name = key;
                overload_label = Some(full);
                d_nr = u32::MAX;
            }
        } else if d_nr == u32::MAX
            && !(is_self || is_both)
            // The stdlib PRELUDE never joins — by its FILE, not its source id: a REPL or
            // live-reload shadow session parses the user's program under source 0 as well,
            // and keyed on the id a third overload there registered as a fresh `n_<name>`,
            // the first overload's pass-2 body then read *Unknown variable* for its own
            // parameter, and every program with three overloads lost its watcher
            // (measured, @PLN162 step 14).
            && !crate::file_access::is_stdlib_source(lexer.pos().file.as_str())
            && o_nr != u32::MAX
            && self.def(o_nr).def_type == DefType::Dynamic
            && (self.def(o_nr).source == self.source || library_set)
            && let Some(full) = self.full_spelling(arguments.iter().map(|a| &a.typedef))
        {
            // A FREE definition of a name that is already an overload set of this source — a
            // third definition, or a free one beside a `both` — joins under its full
            // spelling: its `n_<name>` key is gone, so it has nowhere else to be.  A `self` /
            // `both` definition has its own receiver key and joins only when that collides
            // (above); the stdlib never overloads a free name, and its keys are the native
            // registry's, so it never joins.  A dispatcher of ANOTHER source, the stdlib's
            // `abs` say, is not joined either: a free `abs(Q)` beside it registers as `n_abs`,
            // exactly as before.
            let key = Self::mangle_free_overload(&full, fn_name);
            if own(self, &key) == u32::MAX {
                name = key;
                overload_label = Some(full);
            }
        } else if d_nr == u32::MAX
            && generic_members
            && crate::keys::method_in_set_enabled()
            && !crate::file_access::is_stdlib_source(lexer.pos().file.as_str())
            && (o_nr == u32::MAX
                || (self.def(o_nr).def_type == DefType::Dynamic
                    && self.def(o_nr).source == self.source))
        {
            // @PLN165 B4 — a free GENERIC beside a same-named `self`/`both` METHOD of this
            // source is one overload set, in either declaration order: before, the method was
            // found by its receiver key and the generic never asked, so `describe(sq)` reached
            // a two-parameter method and was refused for its missing argument while the
            // one-parameter generic took it.  The method keeps its `t_` key (both spellings of
            // a call still reach it — `@FR-F-OneBody`); the generic joins under its full
            // spelling.  A method on the generic's own pattern stays `@FR-F-OneBody`'s refusal,
            // reported above.
            if !(is_self || is_both) && newcomer_is_template {
                let methods = self.methods_named(fn_name, self.source);
                if !methods.is_empty()
                    && let Some(full) = self.full_spelling(arguments.iter().map(|a| &a.typedef))
                {
                    let key = Self::mangle_free_overload(&full, fn_name);
                    if own(self, &key) == u32::MAX {
                        for m in methods {
                            self.admit_overload_set(lexer, fn_name, m);
                        }
                        name = key;
                        overload_label = Some(full);
                    }
                }
            } else if is_self || is_both {
                let t = own(self, &format!("n_{fn_name}"));
                if t != u32::MAX
                    && self.def(t).def_type == DefType::Generic
                    && self.def(t).source == self.source
                {
                    self.admit_overload_set(lexer, fn_name, t);
                    join_as_method = is_self;
                }
            }
        }
        // `@FR-F-Recv` — the other order: a `self` method whose receiver's nullability twin is
        // already a member of this source's set joins it under its own receiver key, as the
        // twin would have admitted it had the set formed after both.
        if is_self
            && d_nr == u32::MAX
            && overload_label.is_none()
            && !join_as_method
            && (generic_members || !newcomer_is_template)
            && o_nr != u32::MAX
            && self.def(o_nr).def_type == DefType::Dynamic
            && self.def(o_nr).source == self.source
            && let Some(twin) = arguments
                .first()
                .and_then(|a| receiver_key(self, &nullability_twin(&a.typedef)))
                .map(|k| own(self, &k))
            && twin != u32::MAX
            && self
                .def(o_nr)
                .attributes
                .iter()
                .any(|a| matches!(a.typedef.base(), Type::Routine(r) if *r == twin))
        {
            join_as_method = true;
        }
        // @PLN253 P2 — a function a cycle peer placed from its header names before this file
        // declares it is a stub (`DefType::Unknown`, no attributes) under the function's key:
        // the declaration adopts it, in place, as a struct declaration adopts a type's stub, so
        // the peer's calls name the function this file defines.
        let mut adopted = u32::MAX;
        if d_nr != u32::MAX
            && self.def(d_nr).def_type == DefType::Unknown
            && self.def(d_nr).attributes.is_empty()
            && self.def(d_nr).name.starts_with("n_")
        {
            adopted = d_nr;
            d_nr = u32::MAX;
        }
        // The duplicate this check reports, which the type's slot below must not report again.
        let mut reported_duplicate = false;
        if d_nr != u32::MAX {
            // Name WHERE the winner lives, exactly as the shadowing branch above does.
            // Without it a stdlib collision read as a bare "Cannot redefine 'sum'", which
            // does not say that `sum` is the stdlib's rather than a duplicate of the
            // reader's own (loft#863).
            // A METHOD colliding with a stdlib method of its receiver type is reported by the
            // type's slot below, which names the stdlib and the type (`` `negate` is a stdlib
            // method on `float` ``); saying "Cannot redefine" here as well was one mistake, two
            // refusals (loft#2086).  Only when that slot holds this very def, so the slot's
            // report is certain.
            let slot_reports = (is_self || is_both)
                && self.def(d_nr).source == STD_SOURCE
                && arguments.first().is_some_and(|a| {
                    let t = self.method_family(self.referent_def_nr(&a.typedef));
                    t != u32::MAX && {
                        let at = self.attr(t, fn_name);
                        at != usize::MAX
                            && matches!(self.def(t).attributes[at].typedef.base(),
                                Type::Routine(r) if *r == d_nr)
                    }
                });
            if !slot_reports {
                let text = self.redefinition_text(lexer, d_nr, fn_name);
                diagnostic!(lexer, Level::Error, "{text}");
                reported_duplicate = true;
            }
            // Report and CONTINUE, under a name nothing can reach.  Answering `u32::MAX`
            // here made `parse_function` return `false` — "this was not a function" —
            // with the lexer parked between the parameter list and the `->`, so the
            // top-level loop resumed there and reported `Syntax error: unexpected '->'`
            // against a signature that is perfectly well formed.  The shadowing branch
            // above never had that second message because it falls through to the
            // registration below, and this is the same fall-through: the rest of the
            // definition parses into a def no call can name (`#dup` cannot be spelled in
            // loft), the real error stands alone, and the winner keeps the real name so
            // calls still resolve to it.  The program is refused either way.
            let mut shadow = format!("{name}#dup");
            let mut seq = 2;
            while self.def_nr(&shadow) != u32::MAX {
                shadow = format!("{name}#dup{seq}");
                seq += 1;
            }
            name = shadow;
        }
        d_nr = if adopted == u32::MAX {
            self.add_def(&name, lexer.pos(), DefType::Function)
        } else {
            let def = &mut self.definitions[adopted as usize];
            def.position = *lexer.pos();
            def.def_type = DefType::Function;
            self.note_stub_adopted(adopted);
            adopted
        };
        for a in arguments {
            let a_nr = self.add_attribute(lexer, d_nr, &a.name, a.typedef.clone());
            self.set_attr_value(d_nr, a_nr, a.default.clone());
            self.definitions[d_nr as usize].attributes[a_nr].name_made = a.name_made;
            // C124 — the `const` of a parameter is also a fact about the SIGNATURE, read at every
            // call: a value-const value reaches only a `const` parameter.  Carried on
            // `value_const`, never on `mutable`/`constant` (the note below), because a native
            // declaration has no variable table to carry it and the store serialises this one.
            self.definitions[d_nr as usize].attributes[a_nr].value_const = a.constant;
            // Note: Argument.constant (the `const` keyword on a parameter) is enforced at the
            // parser level via Variable.const_param — NOT by setting Attribute.mutable = false
            // here. Setting mutable = false for a user-defined function parameter would cause
            // the bytecode generator to skip pushing the argument value onto the stack, breaking
            // all calls to the function. Attribute.constant/mutable semantics are only correct
            // for operator definitions (add_op), where non-mutable params are bytecode constants.
        }
        if (is_self || is_both) && !builtin_left {
            // A method of a generic struct is a member of the TEMPLATE, where it is keyed
            // (`key_type_name`, @PLN165 D6): every instance, open or concrete, reaches it there.
            let type_nr = self.method_family(self.referent_def_nr(&arguments[0].typedef));
            let existing = self.attr(type_nr, fn_name) != usize::MAX;
            // @FR-F-Recv — `m(τ)` and `m(τ?)` are TWO definitions: the mangled key carries the
            // `?` (@PLN25), so they never collide there.  They do collide HERE, because a `τ?`
            // receiver peels to the base type and the two share one attribute slot.
            //
            // The slot carries the method's NAME — membership, and what every enumeration site
            // reads — never the choice between the two overloads; that choice is `find_fn`'s,
            // and both call spellings ask it.  So the pair is admitted in EITHER order and the
            // DENSE definition owns the slot whenever one exists, which is the definition
            // `one_implementation_per_variant` prefers.
            //
            // Keying the collision on "is the new one Optional" instead made the same two
            // declarations one method or two depending on which was written first: dense-first
            // was accepted, nullable-first was refused as a redefinition.  A true
            // duplicate — the same nullability twice — is caught by the mangled-name check
            // above, and the two arms below are what that check's own reporting leaves.
            let new_is_optional = arguments[0].typedef.link_nullable();
            let existing_is_optional = existing && {
                let attr_idx = self.attr(type_nr, fn_name);
                match &self.def(type_nr).attributes[attr_idx].typedef {
                    Type::Routine(nr) => self
                        .def(*nr)
                        .attributes
                        .first()
                        .is_some_and(|a| a.typedef.link_nullable()),
                    _ => false,
                }
            };
            if existing && new_is_optional != existing_is_optional {
                // The two nullabilities of one method.  Give the slot to the dense one, which
                // is this definition exactly when the nullable one got there first.
                if !new_is_optional {
                    let attr_idx = self.attr(type_nr, fn_name);
                    self.definitions[type_nr as usize].attributes[attr_idx].typedef =
                        Type::Routine(d_nr);
                }
            } else if existing && (new_is_optional || reported_duplicate) {
                // The same nullability twice, already reported above; nothing to add.
            } else if existing && overload_label.is_some() {
                // An overload of the slot's method (`Disp-Key`): the slot keeps the incumbent
                // — membership, and the method-path hint — and the dispatcher below carries
                // both, which is where a call's argument types choose.
            } else if existing {
                // The receiver type already carries a member of this name.  Unlike a free
                // function (which @C97 module-scopes to its library), a method lives in the
                // type's SHARED, global attribute table, and `x.name(…)` can resolve to only
                // one thing — so a colliding method can't be module-scoped (the @C97 residual).
                // Name the type and point at the fix; when the clash is with the stdlib, say so.
                let tname = self.def(type_nr).name.clone();
                let attr_idx = self.attr(type_nr, fn_name);
                let existing_rt = match &self.def(type_nr).attributes[attr_idx].typedef {
                    Type::Routine(nr) => *nr,
                    _ => u32::MAX,
                };
                if existing_rt != u32::MAX
                    && self.def(existing_rt).source == STD_SOURCE
                    && fn_name.starts_with('#')
                {
                    // `@FR-Op-Name` — an operator is reached by its form, which can back only
                    // one definition per type; named as written, never by its key.
                    let form = Self::form_of_key(fn_name);
                    // `@FR-Op-Home` (@C206) — a two-operand form on a built-in `self` is written
                    // only for a struct or enum of this package on the right; say so.
                    let pair = if matches!(
                        form,
                        "compare" | "plus" | "minus" | "times" | "divided_by" | "remainder"
                    ) && !matches!(
                        arguments[0].typedef.base(),
                        Type::Reference(..) | Type::Enum(..)
                    ) {
                        format!(
                            "; a built-in `self` takes a definition only where the other operand is a struct or enum of this package (`operator {form}(self: {tname}, other: MyType)`)"
                        )
                    } else {
                        String::new()
                    };
                    diagnostic!(
                        lexer,
                        Level::Error,
                        "`{form}` is a stdlib operator on `{tname}` — the form it backs can't be two things; drop yours (the stdlib already provides it){pair}",
                    );
                } else if existing_rt != u32::MAX && self.def(existing_rt).source == STD_SOURCE {
                    diagnostic!(
                        lexer,
                        Level::Error,
                        "`{fn_name}` is a stdlib method on `{tname}` — a type's methods are global, so `x.{fn_name}(…)` can't be two things; rename yours, or drop it (the stdlib already provides it)",
                    );
                } else if existing_rt != u32::MAX {
                    diagnostic!(
                        lexer,
                        Level::Error,
                        "cannot redefine method `{}` on `{tname}` (already defined at {})",
                        Self::form_of_key(fn_name),
                        self.def(existing_rt).position
                    );
                } else {
                    diagnostic!(
                        lexer,
                        Level::Error,
                        "cannot redefine field `{fn_name}` on `{tname}`"
                    );
                }
                // Report and CONTINUE, as the free-function collision above does: the def is
                // registered under its own key and simply takes no slot on the type, so the
                // rest of the definition parses and the error stands alone.  `u32::MAX` made
                // `parse_function` answer "not a function" with the lexer before `->`, and the
                // top level reported `Syntax error: unexpected '->'` (loft#2086).
                return d_nr;
            } else if self.def(d_nr).source != STD_SOURCE
                && Self::answered_by_form(fn_name, &arguments[0].typedef)
            {
                // A standard method no declaration carries: the parser answers it by its form, so
                // it left no member to collide with.  Accepted, the program that merely had this
                // library on its path called this one instead (loft#2972).
                let tname = self.def(type_nr).name.clone();
                diagnostic!(
                    lexer,
                    Level::Error,
                    "`{fn_name}` is a stdlib method on `{tname}` — a type's methods are global, so `x.{fn_name}(…)` can't be two things; rename yours, or drop it (the stdlib already provides it)",
                );
                return d_nr;
            } else {
                let a_nr = self.add_attribute(lexer, type_nr, fn_name, Type::Routine(d_nr));
                self.definitions[type_nr as usize].attributes[a_nr].mutable = false;
                self.definitions[type_nr as usize].attributes[a_nr].constant = true;
            }
        }
        if join_as_method {
            self.admit_overload_set(lexer, fn_name, d_nr);
        }
        if is_both || overload_label.is_some() {
            let mut main = self.def_nr(fn_name);
            if main == u32::MAX {
                main = self.add_def(fn_name, lexer.pos(), DefType::Dynamic);
            }
            let sig = if let Some(full) = overload_label {
                // An overload is labelled by its full spelling, the key it lives under.
                full
            } else {
                let type_nr = self.referent_def_nr(&arguments[0].typedef);
                assert_ne!(
                    type_nr,
                    u32::MAX,
                    "Unknown type {}: {:?} at {}",
                    arguments[0].name,
                    arguments[0].typedef,
                    lexer.pos()
                );
                // @PLN25 — key the dispatcher attribute by the nullability-aware sig name so a
                // `min(τ?)` overload lives beside `min(τ)` on the `Dynamic` def.
                let base = self.key_type_name(type_nr);
                Self::sig_type_name(&base, &arguments[0].typedef)
            };
            let a_nr = self.add_attribute(lexer, main, &sig, Type::Routine(d_nr));
            self.definitions[main as usize].attributes[a_nr].mutable = false;
            self.definitions[main as usize].attributes[a_nr].constant = true;
        }
        d_nr
    }

    /// @PLN25 — the nullability-aware signature type-name used to KEY an overload: a `τ?`
    /// receiver / `both` param appends `?` (so `min(τ)` and `min(τ?)` are distinct def keys),
    /// else the base type name. The `type_def_nr` peel still governs LAYOUT (Optional shares
    /// the base's storage); this only distinguishes the def KEY. Gate-OFF no `Optional` is
    /// constructed, so the result is always the base name — byte-identical.
    #[must_use]
    fn sig_type_name(base: &str, typedef: &Type) -> String {
        if typedef.link_nullable() {
            format!("{base}?")
        } else {
            base.to_string()
        }
    }

    #[must_use]
    pub fn get_fn(&self, fn_name: &str, arguments: &[Argument]) -> u32 {
        let is_self = !arguments.is_empty() && arguments[0].name == "self";
        let is_both = !arguments.is_empty() && arguments[0].name == "both";
        if is_self || is_both {
            let type_nr = self.referent_def_nr(&arguments[0].typedef);
            let base = self.key_type_name(type_nr);
            let sig = Self::sig_type_name(&base, &arguments[0].typedef);
            let struct_source = self.definitions[type_nr as usize].source;
            let lookup = |nm: &str| {
                let d = self.source_nr(struct_source, nm);
                // Method defined outside the struct's source file (e.g., user extends a
                // library type). Fall back to the current parse source.
                if d == u32::MAX {
                    self.source_nr(self.source, nm)
                } else {
                    d
                }
            };
            // `Disp-Key` (@PLN162): an overload of a method lives under its FULL parameter
            // spelling; that key is asked first, so a second `m(self: τ, …)` reaches its own
            // def on pass 2 and not the incumbent's.  With one parameter the two keys are one —
            // except where the receiver's key names a FAMILY (`vector` for `vector<integer>`,
            // the template `Grid` for `Grid<T>`, @PLN165 D6), so it is asked whenever it differs.
            if let Some(full) = self.full_spelling(arguments.iter().map(|a| &a.typedef))
                && (arguments.len() > 1 || full != sig)
            {
                let d_nr = lookup(&Self::mangle_method(&full, fn_name));
                if d_nr != u32::MAX {
                    return d_nr;
                }
            }
            let d_nr = lookup(&Self::mangle_method(&sig, fn_name));
            // @PLN25 — a `τ?` receiver falls back to the base (non-null) overload when no
            // `τ?` overload exists, so a nullable value still reaches the plain method
            // (preserves the pre-nullability-key dispatch; inert when sig == base).
            if d_nr == u32::MAX && sig != base {
                lookup(&Self::mangle_method(&base, fn_name))
            } else {
                d_nr
            }
        } else {
            // The definition being declared: the source's own first (`@FR-F-Std` — a program's
            // `fn` under a private stdlib name is its own, not the stdlib's).
            let d_nr = self.written_nr(&format!("n_{fn_name}"));
            if d_nr != u32::MAX {
                return d_nr;
            }
            // `Disp-Key` (@PLN162): a free definition that joined an overload set was re-keyed
            // to its full parameter spelling, in its own source.
            let Some(full) = self.full_spelling(arguments.iter().map(|a| &a.typedef)) else {
                return u32::MAX;
            };
            let key = Self::mangle_free_overload(&full, fn_name);
            let scoped = self.source_nr(self.source, &key);
            if scoped == u32::MAX {
                self.def_nr(&key)
            } else {
                scoped
            }
        }
    }

    /// loft#850 — can `d_nr` be the method of `type_nr`, judged by the receiver it declares
    /// rather than by the name it is filed under?
    ///
    /// The `t_<len><Name>_<fn>` key carries a type's NAME, so it stops telling one type from
    /// another the moment two packages in one graph both declare that name. The definition
    /// itself still knows: its first parameter is the `self`/`both` receiver.
    ///
    /// Answers "yes" whenever the candidate does not demonstrably belong to a DIFFERENT
    /// type — a candidate with no parameters, or whose receiver names no def (a generic
    /// still carrying its type variable, a forward-reference stub, a `Function` receiver),
    /// makes no claim to contradict, and rejecting it would refuse dispatch that works
    /// today. Only a receiver that resolves to some other def is a mismatch.
    #[must_use]
    fn method_receives(&self, d_nr: u32, type_nr: u32) -> bool {
        if d_nr == u32::MAX {
            return false;
        }
        let Some(receiver) = self.def(d_nr).attributes.first() else {
            return true;
        };
        let declared = self.referent_def_nr(&receiver.typedef);
        // @PLN165 D6 — the instances of one generic struct are one receiver family, as every
        // `vector<τ>` is `vector`: `fn at<T>(self: Grid<T>)` receives a `Grid<integer>`.
        declared == u32::MAX
            || declared == type_nr
            || self.method_family(declared) == self.method_family(type_nr)
    }

    /// The definitions `fn_name` could resolve to for a receiver of type `tp`, as a SET, in
    /// the order [`Self::find_fn`]'s ladder tries them.  The walk stops at the first rung that
    /// yields anything, and a rung's yield is a set:
    ///
    /// - a receiver with no def (an unknown type, a `Function`) yields the free `n_<name>`;
    /// - a bound HOLDER yields every stub carrying the name, one per arity — and TWO of them
    ///   is the one ambiguity the language already refuses here, because this entry point has
    ///   no arity to offer (a method call's arguments are not parsed when its receiver is
    ///   resolved; the operator paths, which read the arity off the syntax, ask
    ///   [`Self::bound_stub_name`] directly); none falls to the free `n_<name>`;
    /// - a concrete receiver yields the method under its OWN nullability spelling first and
    ///   the other second (@FR-F-Recv), each sought in the caller's scope and then in the
    ///   type's own source when the scope's answer is foreign (loft#850) — one definition,
    ///   the first spelling that resolves;
    /// - then the free `n_<name>`; then the built-in operator whose first parameter is `tp`.
    ///
    /// @PLN162 `Disp-Select` chooses from this set by applicability and specificity.  Today
    /// selection is "exactly one", so [`Self::find_fn`] answers that and every caller is
    /// unchanged; the set is the concept the later steps widen.
    #[must_use]
    pub fn candidates(&self, source: u16, fn_name: &str, tp: &Type) -> Vec<u32> {
        let free = || -> Vec<u32> {
            let d_nr = self.source_nr(source, &format!("n_{fn_name}"));
            if d_nr == u32::MAX {
                Vec::new()
            } else {
                vec![d_nr]
            }
        };
        if matches!(tp, Type::Unknown(_)) {
            return free();
        }
        // loft#824 — dispatch on the REFERENT of a `&τ` parameter, not on the reference.
        // `type_def_nr` answers `reference` for `RefVar(τ)`, which is right for LAYOUT (the
        // slot holds a pointer) and wrong for the receiver a method hangs off: `len(v)`
        // resolved `t_6vector_len` for `v: vector<T>` and NOTHING for `v: &vector<T>`, while
        // the method spelling `v.len()` worked on both because `parse_field` peels the
        // wrapper before it looks. Peeling here gives the two spellings one answer. It can
        // only ADD resolutions: no type named `reference` declares a method, so every name
        // this now resolves used to fall through to the `n_` global lookup below unchanged.
        // (`type_def_nr` already peels `RefVar(Reference(_))`, so `&Struct` receivers have
        // always dispatched this way — this is the same rule for the other referents.)
        let tp = match tp {
            Type::RefVar(inner) => inner.as_ref(),
            other => other,
        };
        let mut type_nr = self.type_def_nr(tp);
        if type_nr == u32::MAX {
            // No method dispatch for types like Function; fall back to n_ global.
            return free();
        }
        // @FR-F-Recv — a VARIANT's value is a value of its enum, so a method declared on the
        // enum answers `m(v)` as it answers `v.m()` (the field path's Plan-19 fallback): where
        // the variant declares no `m` of its own, its enum is the receiver.  Asked only here,
        // the free spelling reported an unknown function the method spelling reached.
        // "Its own" in either nullability spelling (`m(self: Tri?)` is the variant's too), which
        // is what the spelling loop below tries — asked of the dense one alone, an enum's
        // generated dispatcher reached ITSELF for such a variant.
        if self.def_type(type_nr) == DefType::EnumValue {
            let parent = self.definitions[type_nr as usize].parent;
            let base = self.key_type_name(type_nr);
            let declares_own = [base.clone(), format!("{base}?")]
                .iter()
                .any(|sp| self.source_nr(source, &Self::mangle_method(sp, fn_name)) != u32::MAX);
            if parent != u32::MAX && self.def_type(parent) == DefType::Enum && !declares_own {
                type_nr = parent;
            }
        }
        // A bound HOLDER's stubs are keyed per SIGNATURE (`bound_stub_name`), and this entry point has
        // no arity to offer, so every arity the language admits is probed — `Walkable::children`
        // included.  Where a bound set declares one name at two arities the yield has two
        // members, and nothing here can choose.
        if self.definitions[type_nr as usize].bound_holder {
            let holder = &self.definitions[type_nr as usize].name;
            let stubs: Vec<u32> = (1..=Self::MAX_BOUND_ARITY)
                .map(|arity| self.source_nr(source, &Self::bound_stub_name(holder, fn_name, arity)))
                .filter(|&d_nr| d_nr != u32::MAX)
                .collect();
            if !stubs.is_empty() {
                return stubs;
            }
            return free();
        }
        let base = self.key_type_name(type_nr);
        let sig = Self::sig_type_name(&base, tp);
        // loft#850 — the mangled key spells the receiver's NAME, and a name is not a type.
        // Two packages may each declare a `Thing`, and both then register their methods
        // under `t_5Thing_go`; whichever import landed first owns that key in the caller's
        // name table. Asking by name alone therefore answers with the OTHER package's
        // method, whose `self` is a different def — reported downstream as the
        // unactionable `expected Thing, got Thing`, or, when a free function of the same
        // name was the right answer all along, by never reaching it.
        //
        // So each candidate is CHECKED against the receiver it must accept, and a
        // rejected one is looked up again in the type's OWN source, which is where the
        // right package's method lives. `method_receives` only rejects a demonstrably
        // foreign receiver, so a generic or stub candidate resolves exactly as before.
        // @FR-F-Recv — the receiver's OWN nullability is tried first and the other second.
        // A `τ?` receiver reaches `m(τ?)` when it is declared and falls back to `m(τ)` with
        // the `(N-Store)` warning; a `τ` receiver reaches `m(τ)` when it is declared and
        // falls back to `m(τ?)` for free, because `(N-Intro)` widens a present value into a
        // nullable slot at no cost.
        //
        // BOTH directions, not one.  With only `m(τ?)` declared, `x.area()` on a dense `x`
        // answered through the attribute table while the free `area(x)` asked here and was
        // refused as an unknown function — the two spellings of one call disagreeing in the
        // other direction, and a fallback list that named only
        // the nullable receiver's could not see it.
        //
        // The type's own source is consulted ONLY to replace a candidate this scope
        // answered with and that turned out to be foreign — never as a second place to
        // find a method the caller's scope does not have. That distinction is the whole
        // of loft#853: EVERY type has an own source, and for a builtin it is the stdlib,
        // so searching it unconditionally let a stdlib method on `text` outrank a
        // library's free function of the same name. `regex::split(pattern, input)` — a
        // free `fn split(text, text)` — resolved to the stdlib's `split(self: text,
        // separator: character)` and the published library stopped compiling, which the
        // freeze forbids. No candidate here means nothing to disambiguate, so the search
        // falls through to the free function below, as it did before loft#850.
        let optional = format!("{base}?");
        let spellings: [&String; 2] = if sig == base {
            [&base, &optional]
        } else {
            [&sig, &base]
        };
        let own_source = self.definitions[type_nr as usize].source;
        for spelling in spellings {
            let key = Self::mangle_method(spelling, fn_name);
            let d_nr = self.source_nr(source, &key);
            if d_nr == u32::MAX {
                continue;
            }
            if self.method_receives(d_nr, type_nr) {
                return vec![d_nr];
            }
            let own = self.source_nr(own_source, &key);
            if self.method_receives(own, type_nr) {
                return vec![own];
            }
        }
        let found = free();
        if !found.is_empty() {
            return found;
        }
        let dispatcher = self.enum_dispatcher(source, fn_name, type_nr);
        if dispatcher != u32::MAX {
            return vec![dispatcher];
        }
        // I9-prim: fall back to the `possible` operator map for built-in types.
        // Built-in operators use `add_op` (e.g. `OpLtInt`) rather than the method-style
        // `t_7integer_OpLt` convention.  Search `possible[fn_name]` for an operator whose
        // first parameter matches `tp`.
        if let Some(ops) = self.possible.get(fn_name) {
            for &op_nr in ops {
                if !self.def(op_nr).attributes.is_empty() && self.attr_type(op_nr, 0).is_equal(tp) {
                    return vec![op_nr];
                }
            }
        }
        Vec::new()
    }

    /// Is `d_nr` a function the compiler wrote to choose between the functions of one name: the
    /// dispatcher of an enum's method (`@FR-Disp-Trigger`), or a specialisation of an overload
    /// set (`Parser::build_specialisation`), whose parameters no author named?
    #[must_use]
    pub fn is_written_dispatcher(&self, d_nr: u32) -> bool {
        let def = self.def(d_nr);
        def.def_type == DefType::Function
            && (def.synthetic == Some("enum_dispatcher")
                || (def.name.contains("__dyn_") || def.name.contains("__sel_"))
                    && def.attributes.iter().any(|a| !a.hidden)
                    && def.attributes.iter().all(|a| a.name_made || a.hidden))
    }

    /// `@FR-F-Recv` — the dispatcher enum `e_nr` carries for the method `fn_name` of its variants,
    /// which `x.m()` reads off the enum's own table: `m(x)` reaches it wherever a variant's `m` is
    /// in scope.  It is made after the files that import the variants have bound their names, so
    /// no import brings it (loft#3422).  `u32::MAX` for none.
    fn enum_dispatcher(&self, source: u16, fn_name: &str, e_nr: u32) -> u32 {
        if self.def_type(e_nr) != DefType::Enum {
            return u32::MAX;
        }
        let a_nr = self.attr(e_nr, fn_name);
        if a_nr == usize::MAX {
            return u32::MAX;
        }
        let Type::Routine(d_nr) = *self.attr_type(e_nr, a_nr).base() else {
            return u32::MAX;
        };
        let in_scope = self.children_of(e_nr).any(|v| {
            let base = self.key_type_name(v);
            [base.clone(), format!("{base}?")]
                .iter()
                .any(|sp| self.source_nr(source, &Self::mangle_method(sp, fn_name)) != u32::MAX)
        });
        if in_scope && self.def(d_nr).synthetic == Some("enum_dispatcher") {
            d_nr
        } else {
            u32::MAX
        }
    }

    /// The argument types as DISPATCHED: `(F-Recv)`'s argument clause — a `both`/`self`
    /// overload pair takes uniform nullability, so when ANY argument is nullable every
    /// position is asked for as `τ?`, and null propagates regardless of position and of
    /// spelling (@PLN25 F1b(b); D-call-21 closed the method spelling).  An empty list stays
    /// empty: a call without arguments has no receiver ([`Self::select`]).  A
    /// `null` literal stays `Null` in every position: an overload set RANKS it (it fits a
    /// `τ?` member as it is, loft#2081), and the ladder ([`Self::select`]) reads a leading
    /// `null` as no receiver itself.
    #[must_use]
    pub fn routed_types(&self, types: &[Type]) -> Vec<Type> {
        let types = self.held_types(types);
        if types.iter().any(|t| matches!(t, Type::Optional(_))) {
            types
                .iter()
                .map(|t| {
                    if matches!(t, Type::Optional(_) | Type::Null) {
                        t.clone()
                    } else {
                        Type::optional(t.base().clone())
                    }
                })
                .collect()
        } else {
            types
        }
    }

    /// The argument types as the call HOLDS them, before any is lifted to `τ?` beside a nullable
    /// one ([`Self::routed_types`]).  `@FR-L-Null-Which` — a tagged `__nullable<S>` is a slot's
    /// spelling of `S?` (a vector element, a field linking one, `@C182`): the call is chosen by
    /// the `S?` its read gives.
    #[must_use]
    pub fn held_types(&self, types: &[Type]) -> Vec<Type> {
        types
            .iter()
            .map(|t| {
                self.tagged_pointer_type(t)
                    .map_or_else(|| t.clone(), |(_, p)| p)
            })
            .collect()
    }

    /// The definition a call resolves to by today's LADDER, given EVERY argument's type with
    /// the receiver first — the entry point for a name with no overload set, and the fallback
    /// when selection over one decided nothing (`parser::dispatch`).  The receiver is
    /// `types[0]` as routed ([`Self::routed_types`]), and [`Self::candidates`] over it must
    /// yield exactly one.
    #[must_use]
    pub fn select(&self, source: u16, fn_name: &str, types: &[Type]) -> u32 {
        let mut routed = self.routed_types(types);
        // No argument, or a `null` literal first, has no receiver: the ladder asks for the free
        // `n_<name>`.
        if routed.is_empty() {
            routed.push(Type::Unknown(0));
        } else if routed[0] == Type::Null {
            routed[0] = Type::Unknown(0);
        }
        match self.candidates(source, fn_name, &routed[0]).as_slice() {
            [one] => *one,
            _ => u32::MAX,
        }
    }

    /// The struct `S` a tagged `__nullable<S>` enum `syn` carries in its `Some` payload, or
    /// `None` for any other definition.
    #[must_use]
    pub fn nullable_payload_struct(&self, syn: u32) -> Option<u32> {
        if !self.def(syn).name.starts_with("__nullable<") {
            return None;
        }
        let some_d = self.variant_of(syn, "Some");
        if some_d == u32::MAX {
            return None;
        }
        let payload_attr = self.attr(some_d, "payload");
        if payload_attr == usize::MAX {
            return None;
        }
        match self.attr_type(some_d, payload_attr) {
            Type::Reference(struct_d, _) => Some(struct_d),
            _ => None,
        }
    }

    /// `@FR-L-Null-Which` — for a tagged `__nullable<S>` type, its enum and the pointer `S?`
    /// a read through its tag gives (with `tp`'s deps); `None` for any other type.
    #[must_use]
    pub fn tagged_pointer_type(&self, tp: &Type) -> Option<(u32, Type)> {
        let Type::Enum(syn, true, _) = tp else {
            return None;
        };
        let struct_d = self.nullable_payload_struct(*syn)?;
        let pointer = Type::Optional(Box::new(
            Type::Reference(struct_d, Deps::none()).with_deps_of(tp),
        ));
        Some((*syn, pointer))
    }

    /// The definition a BARE call `name(arg, …)` reaches: [`Self::select`] over the argument
    /// types as parsed.
    #[must_use]
    pub fn select_fn(&self, source: u16, fn_name: &str, types: &[Type]) -> u32 {
        self.select(source, fn_name, types)
    }

    /// The definition a METHOD call `x.m(arg, …)` reaches: [`Self::select`] with `dispatch`
    /// — the receiver's type carrying its nullability (`@FR-F-Recv`) — standing in for
    /// `types[0]`, which is the peeled receiver the call is emitted with.
    #[must_use]
    pub fn select_method(
        &self,
        source: u16,
        fn_name: &str,
        dispatch: &Type,
        types: &[Type],
    ) -> u32 {
        let mut with_receiver: Vec<Type> = Vec::with_capacity(types.len().max(1));
        with_receiver.push(dispatch.clone());
        with_receiver.extend_from_slice(types.get(1..).unwrap_or(&[]));
        self.select(source, fn_name, &with_receiver)
    }

    /// The ONE definition `fn_name` resolves to for a receiver of type `tp`, or `u32::MAX`
    /// when [`Self::candidates`] yields none — or more than one, which nothing here can
    /// choose between (a bound holder carrying the name at two arities).
    #[must_use]
    pub fn find_fn(&self, source: u16, fn_name: &str, tp: &Type) -> u32 {
        match self.candidates(source, fn_name, tp).as_slice() {
            [one] => *one,
            _ => u32::MAX,
        }
    }

    #[must_use]
    pub fn is_value_struct(&self, d_nr: u32) -> bool {
        self.value_structs.contains(&d_nr)
    }

    /// `@FR-L-CapScalar` (@C198) — is `tp`, an attribute of a closure record, a value struct
    /// held INLINE: the record's own copy (`Reference` with no deps), or the tagged slot of a
    /// `V?` (`__nullable<V>`)?  A shared capture is a `Reference` with the share marker.
    #[must_use]
    pub fn inline_value_capture(&self, tp: &Type) -> bool {
        // `@FR-N-Shape`: a `τ?` is τ's own layout, so the wrapper is peeled first.
        match tp.base() {
            Type::Enum(syn, true, _) => self
                .nullable_payload_struct(*syn)
                .is_some_and(|d| self.is_value_struct(d)),
            _ => matches!(tp.base(), Type::Reference(d, deps)
                if self.is_value_struct(*d) && deps.is_empty()),
        }
    }

    /// @PLN99 Arc A completion — resolve ONLY a user-defined operator METHOD
    /// (`t_<len><Type>_<fn>`, under either nullability, `@FR-F-Recv`), and NOTHING ELSE: no
    /// `n_<fn>` global, no `possible`-map / built-in fallback.  `call_op` calls this
    /// BEFORE its built-in `possible` loop so a first-grade struct's OWN operator wins
    /// over built-in reference-identity (`==`) and conversion-coercion (`a - b` when a
    /// `T → integer` conversion exists).  Returns `u32::MAX` when the type has no such
    /// method — the caller then runs the built-in loop unchanged (integer/float/text
    /// operators live in `possible`, never as `t_` methods, so they are unaffected).
    #[must_use]
    pub fn find_op_method(&self, source: u16, fn_name: &str, tp: &Type) -> u32 {
        self.find_plain_method(source, &Self::op_key(fn_name), tp)
    }

    /// A method of `tp`'s type under exactly `fn_name` — for an operator form the PLAIN method
    /// a program wrote, which `(Op-Mark)`'s hint names; `find_op_method` asks for the operator.
    #[must_use]
    pub fn find_plain_method(&self, source: u16, fn_name: &str, tp: &Type) -> u32 {
        let type_nr = self.referent_def_nr(tp);
        if type_nr == u32::MAX {
            return u32::MAX;
        }
        // `@FR-F-Recv` — the receiver's own nullability first, then the other, as a call
        // `a.m(b)` finds its method: a `τ` operand reaches `operator ⊕(self: τ?)` for free
        // (`(N-Intro)`), and a `τ?` one falls back to `self: τ`.
        let base = self.key_type_name(type_nr);
        let sig = Self::sig_type_name(&base, tp);
        let other = if sig == base {
            format!("{base}?")
        } else {
            base
        };
        for spelling in [&sig, &other] {
            let d_nr = self.source_nr(source, &Self::mangle_method(spelling, fn_name));
            if d_nr != u32::MAX {
                return d_nr;
            }
        }
        u32::MAX
    }

    /**
    Add a new operator
    # Panics
    When operators are not scanned correctly.
    */
    pub fn add_op(&mut self, lexer: &mut Lexer, fn_name: &str, arguments: &[Argument]) -> u32 {
        let d_nr = self.add_def(fn_name, lexer.pos(), DefType::Function);
        for a in arguments {
            let a_nr = self.add_attribute(lexer, d_nr, &a.name, a.typedef.clone());
            self.definitions[d_nr as usize].attributes[a_nr].mutable = !a.constant;
            self.definitions[d_nr as usize].attributes[a_nr].constant = a.constant;
            self.definitions[d_nr as usize].attributes[a_nr].name_made = a.name_made;
            self.set_attr_value(d_nr, a_nr, a.default.clone());
        }
        if self.def(d_nr).is_operator() {
            for op in OPERATORS {
                if op_family_member(&self.def(d_nr).name, op) {
                    if !self.possible.contains_key(*op) {
                        self.possible.insert((*op).to_string(), Vec::new());
                    }
                    self.possible.get_mut(*op).unwrap().push(d_nr);
                }
            }
        }
        d_nr
    }
}

#[cfg(test)]
mod key_decoder_tests {
    use super::{Data, DefType, KeyKind};
    use crate::lexer::Position;

    fn def_named(key: &str) -> String {
        let mut d = Data::new();
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        let nr = d.add_def(key, &pos, DefType::Function);
        d.def(nr).original_name()
    }

    /// A key whose spelling is 100 characters or more decodes like a short one — the free
    /// overload of @PLN165 probe a1 is 121 characters, and the two-digit reader answered
    /// part of its spelling for the name.
    /// A method is shown on the type of its receiver: the types of a form's other parameters
    /// and the marks of a type variable are the key's alone.
    #[test]
    fn a_method_is_shown_on_its_receiver() {
        for (key, shown) in [
            ("t_6D#text_show", "D.show"),
            ("t_17D#vector<integer>_#minus", "D.minus"),
            ("t_6T#7#g2_show", "T.show"),
            ("t_9vector<K>_show", "vector<K>.show"),
        ] {
            assert_eq!(
                crate::data::Definition::reader_name_of_key(key),
                shown,
                "{key}"
            );
        }
    }

    #[test]
    fn a_key_over_ninety_nine_characters_decodes_to_its_name() {
        let spelling = [
            "AVeryLongStructureNameNumberOneForTheKey",
            "AVeryLongStructureNameNumberTwoForTheKey",
            "AVeryLongStructureNameNumberThreeForKey",
        ]
        .join("#");
        assert!(spelling.len() >= 100);
        let key = Data::mangle_free_overload(&spelling, "pick");
        assert_eq!(def_named(&key), "pick");
        let parts = Data::split_key(&key).expect("a minted key decodes");
        assert_eq!(parts.kind, KeyKind::FreeOverload);
        assert_eq!(parts.spelling, spelling);
        assert_eq!(parts.rest, "pick");
        let method = Data::mangle_method(&spelling, "go_far");
        assert_eq!(def_named(&method), "go_far");
    }

    /// The short forms, a spelling that holds the separator, and the shapes that are no
    /// length-counted key at all.
    #[test]
    fn every_key_form_decodes_through_one_reader() {
        assert_eq!(def_named("t_4text_starts_with"), "starts_with");
        assert_eq!(def_named("t_11main_vector_len"), "len");
        assert_eq!(def_named("f_10Rock#Paper_beat"), "beat");
        assert_eq!(def_named("n_plain"), "plain");
        assert_eq!(def_named("i_8integer@_n_pick"), "pick");
        assert_eq!(def_named("i_10integer@tl_n_pick@st1"), "pick");
        assert!(Data::split_key("n_plain").is_none());
        assert!(Data::split_key("t_x_nolen").is_none());
        assert!(Data::split_key("t_9short_x").is_none());
        assert!(Data::split_key("t_4textXlen").is_none());
    }

    /// The encoder refuses the one spelling the decoder cannot read back.
    #[test]
    #[should_panic(expected = "may not begin with a digit")]
    fn a_spelling_that_begins_with_a_digit_is_refused_at_the_encoder() {
        let _ = Data::mangle_method("9lives", "x");
    }
}
