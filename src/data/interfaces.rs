// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, interfaces and type variables

//! The spelling that identifies a type, and what a generic body is parsed against: the stub of
//! each bound, an interface's default methods, and the holder that stands for a type variable.

use super::{Data, DefType, KeyKind, MAIN_SOURCE, STD_SOURCE, Type, is_collection, made_key};

impl Data {
    /// What distinguishes one binding of a type variable from another in an instance's key.
    ///
    /// A collection keeps its element (a `vector`'s type def is the bare `vector`, which
    /// erases it); an integer keeps its range and a forced width (every
    /// `Integer(_)` resolves to the one `integer` def); any other type
    /// is its def's name.  `(C-Int)` admits a widening for CONVERSION, which is why this is not
    /// the conversion predicate: identity is exactly what one instance per distinct
    /// instantiation (`@FR-G-Mono`) is keyed by.
    #[must_use]
    pub fn identity_spelling(&self, tp: &Type) -> String {
        if !crate::keys::element_key_enabled() {
            return self.identity_spelling_erasing(tp);
        }
        // @PLN165 B1 — the whole type, all the way down: a width inside a vector, the `?`
        // of a nullable binding (`Pt` and `Pt?` are two instantiations), a function type's
        // signature (its type DEF is the `i32` its value is stored as, so a function type
        // shared a key with `i32`).
        let rec = |t: &Type| self.identity_spelling(t);
        match tp {
            Type::Integer(spec) => {
                // schema-key — the width is part of which type this is.
                let named = tp.name(self);
                match spec.forced_size {
                    Some(n) => format!("{named}s{n}"),
                    None => named,
                }
            }
            Type::Optional(inner) => format!("{}?", rec(inner)),
            Type::Rewritten(inner) => rec(inner),
            Type::RefVar(inner) => format!("&{}", rec(inner)),
            Type::Vector(elm, _) if !matches!(elm.base(), Type::Unknown(_)) => {
                format!("vector<{}>", rec(elm))
            }
            Type::Iterator(elm, _, keeps) => format!("iterator<{}{}>", rec(elm), keeps.render()),
            // A tuple is spelled `__tuple<…>` from its MEMBERS, boxed or not, whether or not
            // its synthetic struct is registered yet: read off the registry, a key spelled
            // `(integer, text)` before the struct existed and `__tuple<…>` after, and one type
            // minted two instances (@PLN165 D11).  Each member by its own identity, as any
            // other former's: by the registry's member NAMES, `(ma::Fill, integer)` and
            // `(mb::Fill, integer)` were one key.
            Type::Tuple(elems) => Self::tuple_identity(elems.iter().map(rec)),
            Type::Reference(t, _) if self.def(*t).name.starts_with("__tuple<") => {
                Self::tuple_identity(self.def(*t).attributes.iter().map(|a| rec(&a.typedef)))
            }
            // A keyed collection names its element by the element's identity, its keys as the
            // schema key does.
            Type::Sorted(e, key, _) => format!("sorted<{},{key:?}>", self.declared_identity(*e)),
            Type::Hash(e, key, _) => format!("hash<{},{key:?}>", self.declared_identity(*e)),
            Type::Index(e, key, _) => format!("index<{},{key:?}>", self.declared_identity(*e)),
            Type::Radix(e, key, _) => format!("spatial<{},{key:?}>", self.declared_identity(*e)),
            Type::Trie(e, key, _) => format!("trie<{}[{key}]>", self.declared_identity(*e)),
            Type::Function(params, ret, _, consts) => {
                let p: Vec<String> = params
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        if consts.is(i) {
                            format!("const {}", rec(t))
                        } else {
                            rec(t)
                        }
                    })
                    .collect();
                let amp = if consts.ret_ref() { "&" } else { "" };
                let c_pre = if consts.ret_const() { "const " } else { "" };
                let r_inner = if consts.ret_ref()
                    && let Type::RefVar(inner) = ret.base()
                {
                    rec(inner)
                } else {
                    rec(ret)
                };
                format!("fn({}) -> {c_pre}{amp}{r_inner}", p.join(", "))
            }
            _ => self.identity_spelling_erasing(tp),
        }
    }

    /// [`Self::identity_spelling`] with each of a template's type variables written as its
    /// label in `vars` (`$0:Ordered`) — a template's key up to renaming (@PLN165 B2).
    pub(super) fn identity_with_vars(&self, tp: &Type, vars: &[(u32, String)]) -> String {
        let rec = |t: &Type| self.identity_with_vars(t, vars);
        match tp {
            Type::Reference(d, _) | Type::Enum(d, _, _) => {
                if let Some((_, label)) = vars.iter().find(|(v, _)| v == d) {
                    return label.clone();
                }
                self.identity_spelling(tp)
            }
            Type::Optional(inner) => format!("{}?", rec(inner)),
            Type::Rewritten(inner) => rec(inner),
            Type::RefVar(inner) => format!("&{}", rec(inner)),
            Type::Vector(elm, _) if !matches!(elm.base(), Type::Unknown(_)) => {
                format!("vector<{}>", rec(elm))
            }
            Type::Iterator(elm, _, keeps) => format!("iterator<{}{}>", rec(elm), keeps.render()),
            Type::Tuple(elems) => {
                format!("({})", elems.iter().map(rec).collect::<Vec<_>>().join(", "))
            }
            Type::Function(params, ret, _, consts) => {
                let amp = if consts.ret_ref() { "&" } else { "" };
                let c_pre = if consts.ret_const() { "const " } else { "" };
                let r_inner = if consts.ret_ref()
                    && let Type::RefVar(inner) = ret.base()
                {
                    rec(inner)
                } else {
                    rec(ret)
                };
                format!(
                    "fn({}) -> {c_pre}{amp}{r_inner}",
                    params.iter().map(rec).collect::<Vec<_>>().join(", "),
                )
            }
            _ => self.identity_spelling(tp),
        }
    }

    /// A tuple's identity, boxed or not: `__tuple<…>` over its members' identities.
    fn tuple_identity(members: impl Iterator<Item = String>) -> String {
        format!("__tuple<{}>", members.collect::<Vec<_>>().join(","))
    }

    /// The identity spelling before @PLN165 B1 — an instance's key as A5 minted it, which
    /// erased a `τ?`'s nullability and a function type's signature.  `LOFT_NO_ELEMENT_KEY=1`.
    fn identity_spelling_erasing(&self, tp: &Type) -> String {
        if is_collection(tp.base()) {
            tp.name(self) // schema-key — the instance's identity; @FR-G-Mono wants the element
        } else if let Type::Integer(spec) = tp.base() {
            // schema-key — a forced WIDTH is part of which instance this is.
            let named = tp.name(self);
            match spec.forced_size {
                Some(n) => format!("{named}s{n}"),
                None => named,
            }
        } else {
            let nr = self.type_def_nr(tp);
            if nr == u32::MAX {
                tp.name(self)
            } else {
                self.declared_identity(nr)
            }
        }
    }

    /// Definition `nr` as an instance key names it (`@FR-G-Key`: each bound type by its full
    /// identity, and one key per template): the bare name for the standard library's and the
    /// program's own, `<library>::<name>` for a library's.  A name is unique only within its
    /// source — two libraries may each declare a `Fill`, or a private `pick<T>` —
    /// and the instance lookup is program-wide, so a bare name let the second module's call
    /// reach the first module's instance: refused as "expected vector<Fill>, got vector<Fill>"
    /// at a type, and answered by the other module's body at a template.  The label is the
    /// source's program-independent name ([`Self::source_label`]), the one `lib_ids::fn_key`
    /// keys a library artifact by, so an instance is named alike in every program that loads
    /// the library.  A name spelled from other types (`__tuple<…>`, a generic type's instance,
    /// a type variable's `T#4`) is minted by whichever source named it first, so its source is
    /// no part of its identity, and it stays bare — as `lib_ids::TypeNames` keys it.
    #[must_use]
    pub fn declared_identity(&self, nr: u32) -> String {
        let def = self.def(nr);
        let name = def.name();
        if matches!(def.source, STD_SOURCE | MAIN_SOURCE) || name.contains(['<', '#']) {
            name.to_string()
        } else {
            format!("{}::{name}", self.source_label(def.source))
        }
    }

    /// The internal name of a BOUND-METHOD STUB for `holder` — a generic's type variable, or an
    /// interface's associated type.
    ///
    /// Deliberately NOT `t_<LEN><holder>_<method>`, which is a CONCRETE type's method spelling.
    /// A type variable and a struct of the same name mangle identically under that scheme and
    /// share one namespace, so a bound declaring a method as common as `to_text` or `op ==`
    /// took that method away from every struct spelling the variable's name: the struct's own
    /// declaration was refused as a redefinition, and a value of it resolved to the stub.
    ///
    /// The marker AND the arity sit INSIDE the length-counted portion, so the
    /// `t_<LEN><Type>_<method>` readers (`api_surface::method_name`, the `OpIndex` refusal,
    /// `re_resolve_call`'s name extraction) still split it correctly and read the METHOD name
    /// unchanged.  Putting the arity after the method instead was measured and is wrong: nine
    /// sites strip `t_` and take what follows the first underscore, so the monomorphiser looked
    /// for a concrete `sizer#1`, found nothing, and a one-method `Sizable` answered garbage
    /// while the stdlib's `sum<T: Addable>` panicked.  The arity is part of the KEY and never
    /// part of the NAME.
    ///
    /// The key carries the ARITY because `formal/interfaces.md` `(G-Iface)` calls an interface
    /// a set of SIGNATURES, and a name is not a signature.  `-` desugars to `OpMin` at both
    /// arities, so a name-only key let a bound set hold only one of unary negation and binary
    /// subtraction — no built-in bound could offer `a - b`, and an interface declaring both was
    /// refused (`D-gen-4`).  It is the SAME pair `has_bound_for_method` compares at
    /// the use site, and the visible count on both sides: a stub carries hidden parameters (a
    /// return buffer) that an interface method does not, so the raw counts disagree by design
    /// (loft#1299).
    ///
    /// ⚠ One home, because several sites construct or look this up, and a stub minted under one
    /// spelling and sought under another is not an error — it is silently unresolvable, which
    /// reads as *"the bound does not supply that method."*  That is why the arity goes in the
    /// KEY rather than into a second lookup: a caller that forgot to pass it would not fail.
    #[must_use]
    pub fn bound_stub_name(holder: &str, method: &str, arity: usize) -> String {
        let h = format!("{holder}{}{arity}", Self::HOLDER_MARK);
        Self::mangle_method(&h, method)
    }

    /// Is `name` a bound-method stub ([`Self::bound_stub_name`]) for `method` at `arity`, of
    /// any holder?
    #[must_use]
    pub fn is_bound_stub_for(name: &str, method: &str, arity: usize) -> bool {
        // Compared piece by piece: this is asked of every two-operand call a monomorph's
        // body makes, and a `format!` per call is what the front end's allocation pin counts.
        name.starts_with("t_")
            && name
                .strip_suffix(method)
                .and_then(|r| r.strip_suffix('_'))
                .and_then(|r| r.strip_suffix(char::from_digit(arity as u32, 10)?))
                .is_some_and(|r| r.ends_with(Self::HOLDER_MARK))
    }

    /// Prefix of a compiler-synthesised generic default-method template (`@FR-G-Default`):
    /// `n___iface_dflt_<LEN><Interface>_<arity>_<method>`.  Lives in `definitions` as an
    /// ordinary `DefType::Generic` over `Self#N: Interface` so no serialized `Definition`
    /// field or IR-store schema change is needed.
    pub const IFACE_DEFAULT_PREFIX: &'static str = "n___iface_dflt_";

    #[must_use]
    pub fn iface_default_fn_name(iface_name: &str, arity: usize, method: &str) -> String {
        format!(
            "{}{}{iface_name}_{arity}_{method}",
            Self::IFACE_DEFAULT_PREFIX,
            iface_name.len()
        )
    }

    /// Parse `n___iface_dflt_<LEN><Interface>_<arity>_<method>` into `(iface_name, arity, method)`.
    #[must_use]
    pub fn parse_iface_default_fn(name: &str) -> Option<(&str, usize, &str)> {
        let rest = name.strip_prefix(Self::IFACE_DEFAULT_PREFIX)?;
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let iface_len: usize = rest[..digits].parse().ok()?;
        let after_len = rest.get(digits..)?;
        let iface_name = after_len.get(..iface_len)?;
        let after_iface = after_len.get(iface_len..)?.strip_prefix('_')?;
        let (arity_str, method) = after_iface.split_once('_')?;
        let arity: usize = arity_str.parse().ok()?;
        Some((iface_name, arity, method))
    }

    /// `@FR-G-Default` — the synthesised `DefType::Generic` default body for interface member
    /// stub `child_nr` (`__iface_<d_nr>#<arity>_<method>`), or `u32::MAX` when bodyless.
    #[must_use]
    pub fn interface_default_fn(&self, child_nr: u32) -> u32 {
        if (child_nr as usize) >= self.definitions.len() {
            return u32::MAX;
        }
        let iface_nr = self.def(child_nr).parent;
        if (iface_nr as usize) >= self.definitions.len()
            || self.def_type(iface_nr) != DefType::Interface
        {
            return u32::MAX;
        }
        let Some(rest) = self.def(child_nr).name().strip_prefix("__iface_") else {
            return u32::MAX;
        };
        let Some((_, after_hash)) = rest.split_once('#') else {
            return u32::MAX;
        };
        let Some((arity_s, method)) = after_hash.split_once('_') else {
            return u32::MAX;
        };
        let Ok(arity) = arity_s.parse::<usize>() else {
            return u32::MAX;
        };
        // C23-R7 — the default's template is the compiler's: filed under its made key.
        let key = made_key(
            &Self::iface_default_fn_name(self.def(iface_nr).name(), arity, method),
            true,
        )
        .into_owned();
        let src = self.def(iface_nr).source;
        let d = self.source_nr(src, &key);
        if d == u32::MAX {
            self.any_source_nr(&key)
        } else {
            d
        }
    }

    /// `@FR-G-Default` — the default-method template backing bound stub `stub_nr`
    /// (`t_<LEN><holder>#g<arity>_<method>`), or `u32::MAX` when no bound supplies a default.
    #[must_use]
    pub fn bound_stub_default_fn(&self, stub_nr: u32) -> u32 {
        if (stub_nr as usize) >= self.definitions.len()
            || !Self::is_bound_stub_name(self.def(stub_nr).name())
        {
            return u32::MAX;
        }
        let Some(first) = self.def(stub_nr).attributes.first() else {
            return u32::MAX;
        };
        let holder_nr = self.type_def_nr(first.typedef.base());
        if holder_nr == u32::MAX || (holder_nr as usize) >= self.definitions.len() {
            return u32::MAX;
        }
        let Some(k) =
            Self::split_key(self.def(stub_nr).name()).filter(|k| k.kind == KeyKind::Method)
        else {
            return u32::MAX;
        };
        let method = k.rest;
        let arity = self
            .def(stub_nr)
            .attributes
            .iter()
            .filter(|a| !a.hidden)
            .count();
        let expanded = self.expand_interface_bounds(&self.def(holder_nr).bounds);
        for &iface_nr in &expanded {
            if expanded.iter().any(|&other| {
                other != iface_nr && self.interface_extends(other, iface_nr) && {
                    let other_key = format!("__iface_{other}#{arity}_{method}");
                    let oc = match self.source_nr(self.def(other).source, &other_key) {
                        u32::MAX => self.any_source_nr(&other_key),
                        found => found,
                    };
                    oc != u32::MAX && self.interface_default_fn(oc) != u32::MAX
                }
            }) {
                continue;
            }
            let stub_key = format!("__iface_{iface_nr}#{arity}_{method}");
            let child_nr = match self.source_nr(self.def(iface_nr).source, &stub_key) {
                u32::MAX => self.any_source_nr(&stub_key),
                found => found,
            };
            if child_nr != u32::MAX {
                let dflt = self.interface_default_fn(child_nr);
                if dflt != u32::MAX {
                    return dflt;
                }
            }
        }
        u32::MAX
    }

    /// `@FR-G-Iface` — transitive closure of interface bounds `roots` (each interface visited
    /// before its superinterfaces, deduplicated and cycle-safe).
    #[must_use]
    pub fn expand_interface_bounds(&self, roots: &[u32]) -> Vec<u32> {
        let mut out: Vec<u32> = Vec::new();
        fn visit(data: &Data, iface_nr: u32, out: &mut Vec<u32>) {
            if (iface_nr as usize) >= data.definitions.len()
                || data.def_type(iface_nr) != DefType::Interface
                || out.contains(&iface_nr)
            {
                return;
            }
            out.push(iface_nr);
            for &sup in &data.definitions[iface_nr as usize].bounds {
                visit(data, sup, out);
            }
        }
        for &r in roots {
            visit(self, r, &mut out);
        }
        out
    }

    /// True when interface `sub` transitively extends `target` (`sub != target`).
    #[must_use]
    pub fn interface_extends(&self, sub: u32, target: u32) -> bool {
        sub != target && self.expand_interface_bounds(&[sub]).contains(&target)
    }

    /// `@FR-G-Default` × `@C98` — every default-method template for `method_name` whose owning
    /// `interface` is visible at the call site.  Under bare `use lib;`, `lib`'s interfaces are
    /// not bound in the caller's scope, so their default methods do not hijack unqualified calls.
    #[must_use]
    pub fn visible_iface_defaults(
        &self,
        call_source: u16,
        own_only: bool,
        method_name: &str,
    ) -> Vec<u32> {
        let caller_src = if own_only && call_source != u16::MAX {
            call_source
        } else {
            self.source
        };
        let mut out = Vec::new();
        for &d_nr in &self.iface_default_defs {
            let def = &self.definitions[d_nr as usize];
            if def.def_type != DefType::Generic {
                continue;
            }
            let Some((iface_name, _, m_name)) = Self::parse_iface_default_fn(&def.name) else {
                continue;
            };
            if m_name != method_name {
                continue;
            }
            let iface_nr = self.source_nr(def.source, iface_name);
            if iface_nr == u32::MAX || self.def_type(iface_nr) != DefType::Interface {
                continue;
            }
            let visible = if own_only {
                def.source == caller_src
                    && (self.def(iface_nr).pub_visible || self.source == caller_src)
            } else {
                def.source == caller_src
                    || def.source == STD_SOURCE
                    || self.def_names.get(iface_name, caller_src) == Some(iface_nr)
                    || self
                        .ambiguous
                        .get(&(iface_name.to_string(), caller_src))
                        .is_some_and(|v| v.contains(&iface_nr))
                    || self.applied.iter().any(|imp| {
                        imp.into_source == caller_src
                            && imp.lib_source == def.source
                            && imp
                                .name
                                .as_ref()
                                .is_some_and(|(orig, _)| orig == iface_name)
                    })
            };
            if visible {
                out.push(d_nr);
            }
        }
        out
    }

    /// Is `name` taken by a definition in ANY source?
    ///
    /// [`Self::def_nr`] answers for the CURRENT source plus the stdlib, which is the right
    /// question when resolving a name the source wrote.  It is the wrong one when MINTING an
    /// internal name that has to be unique program-wide: a second type-variable placeholder
    /// is registered as a store structure under `__typevar_<name>`, and that registry has no
    /// source in its key — so two libraries each picking the first name their own source had
    /// free registered the same structure twice and aborted the compiler.
    #[must_use]
    pub fn name_taken_anywhere(&self, name: &str) -> bool {
        self.def_names.contains_name(name)
    }

    /// Does some generic header declare a type variable spelled `spelling`?  An undefined
    /// type of that spelling is then a variable named outside its header, and its message
    /// says so (`Parser::type_var_out_of_scope`).
    #[must_use]
    pub fn is_type_var_spelling(&self, spelling: &str) -> bool {
        self.type_var_bound_keys.keys().any(|d| {
            (*d as usize) < self.definitions.len()
                && Self::type_var_spelling(self.definitions[*d as usize].name()) == spelling
        })
    }

    /// The placeholder a header spelling `<T>` (or `<T: Ordered>`) already names, read off the
    /// DATA rather than off the parser that minted it.
    ///
    /// `Parser::type_var_holders` answers this while one parser mints and then uses a
    /// placeholder.  A parser that CONTINUES another's Data — a prepared or cached stdlib —
    /// has an empty map, and fell back to the def the bare spelling resolves to: `T` is the
    /// stdlib's BOUNDED `<T: Ordered>` holder since `sort` was declared, so an unbounded
    /// program `<T>` could not reuse it and minted `T#4`, and its `vector<T#4>` then would not
    /// convert to the stdlib `reduce`'s `vector<T#3>` — *"expected vector<T>, got vector<T>"*.
    /// The bound key each holder carries (`type_var_bound_keys`) travels with the Data, so the
    /// same question is answerable there: the lowest-numbered holder of this SPELLING whose
    /// bounds match.
    #[must_use]
    pub fn holder_for_spelling(&self, spelling: &str, bounds_key: &str) -> Option<u32> {
        self.type_var_bound_keys
            .iter()
            .filter(|(d, key)| {
                key.as_str() == bounds_key
                    && (**d as usize) < self.definitions.len()
                    && self.definitions[**d as usize].def_type == DefType::Struct
                    && Self::type_var_spelling(self.definitions[**d as usize].name()) == spelling
            })
            .map(|(d, _)| *d)
            .min()
    }

    /// The spelling a type-variable placeholder was DECLARED under.
    ///
    /// Two generic headers may both write `T` while binding different variables
    /// (`formal/interfaces.md` `(G-Gen)`), so the second's placeholder is minted under an
    /// internal name — `T#2` — that the source cannot write.  A DIAGNOSTIC has to name the
    /// variable the reader wrote, so every message that prints a placeholder's name goes
    /// through here; the internal name stays the key everything else looks up.
    #[must_use]
    pub fn type_var_spelling(name: &str) -> &str {
        name.split_once('#').map_or(name, |(base, _)| base)
    }

    /// Is this mangled name a bound-method STUB?  Exact, by the marker
    /// [`Self::bound_stub_name`] mints — not inferred from the shape of whatever def the type
    /// name happens to resolve to.
    #[must_use]
    pub fn is_bound_stub_name(name: &str) -> bool {
        name.starts_with("t_") && name.contains(Self::HOLDER_MARK)
    }

    /// `@FR-G-Iface` — true when `d_nr` is an `interface` member declaration/default template or
    /// a bound-holder dispatch stub (`t_<LEN><Holder>\x01_…`), neither of which is a concrete
    /// runtime-callable function for a hosted C library unit.
    #[must_use]
    pub fn is_interface_or_bound_stub(&self, d_nr: u32) -> bool {
        let def = self.def(d_nr);
        Self::is_bound_stub_name(def.name())
            || (def.parent != u32::MAX && matches!(self.def_type(def.parent), DefType::Interface))
    }

    /// Mark `d_nr` as a bound HOLDER, so every method key for it takes the stub spelling.
    ///
    /// ⚠ A DURABLE flag and not a structural test.  `is_type_var_placeholder` is the natural
    /// reading and does not survive the two passes: an interface's ASSOCIATED type keyed as
    /// concrete on pass 1 and as a holder on pass 2, so its stubs were minted under two names.
    pub fn mark_bound_holder(&mut self, d_nr: u32) {
        if let Some(d) = self.definitions.get_mut(d_nr as usize) {
            d.bound_holder = true;
        }
    }
}
