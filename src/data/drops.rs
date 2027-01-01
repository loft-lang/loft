// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, what a release runs

//! What happens when a value ends: its drop and copy hooks, the cascade that releases its members,
//! and which types own a droppable or hold a generator.

use super::{
    Attribute, Data, DefType, Deps, RETIRED, STD_SOURCE, ScopedSpan, Type, Value, made_key,
};
use crate::program_fills::Holds;
use std::collections::{HashMap, HashSet};

impl Data {
    /// @PLN125 arc B — the scope-end hook declared for a type, or `u32::MAX` when it has
    /// none.
    ///
    /// The lookup is keyed to the source that defines the TYPE, not to whichever source is
    /// current. `def_nr` searches `self.source` and the stdlib, and both askers run AFTER
    /// parsing — by then the current source is the main program — so a hook declared in a
    /// library was reachable only when @PLN102 @C97 had also injected it into the global
    /// namespace, which happens for a `pub` function and not for a private one. The effect
    /// was a hook the compiler VALIDATED (`check_drop_signature` accepts it) and then never
    /// called anywhere, including inside its own package: a `#c` handle a cursor was written
    /// to release stayed open, silently. A drop belongs to its type, so the type's source is
    /// the one place to ask.
    ///
    /// One home for the fact, because the two askers must agree: the emitter puts the call
    /// in, and the never-read lint stays quiet for a binding held only for its drop. If they
    /// disagreed, one of the two would be wrong about the same declaration.
    #[must_use]
    pub fn drop_hook_nr(&self, type_def: u32) -> u32 {
        if type_def == u32::MAX || type_def as usize >= self.definitions.len() {
            return u32::MAX;
        }
        let key = Self::mangle_method(&self.def(type_def).name, Self::DROP_KEY);
        self.type_hook(type_def, &key)
    }

    /// The implicit method `key` (a drop or copy hook, or a cascade) OF THIS TYPE: the one in
    /// the type's own source, else one declared elsewhere — the program's own source or the
    /// stdlib — whose `self` is this type (`operator drop(self: lib::T)` in the program).
    ///
    /// `@FR-Op-Hook`: a hook belongs to the type its `self` names.  The key is spelled from the
    /// type's bare NAME, so a lookup by key alone also answers for every other type of that
    /// name — a program's `Material` beside a library's (loft#2888).  A candidate is kept only
    /// when [`Self::hook_takes`] says its `self` is the type asked about.  No call site can
    /// check this instead: a hook is called implicitly, where no argument check runs.
    #[must_use]
    pub fn type_hook(&self, type_def: u32, key: &str) -> u32 {
        let nr = self.source_nr(self.def(type_def).source, key);
        let nr = if nr == u32::MAX { self.def_nr(key) } else { nr };
        if nr == u32::MAX || self.hook_takes(nr, type_def) {
            nr
        } else {
            u32::MAX
        }
    }

    /// Does the function `f` take a value of `type_def` as its `self` — the type itself, the
    /// template of a generic instance (`method_family`), or a variant's enum?
    ///
    /// Only a `self` that is a record or an enum is matched: those are the definitions two
    /// sources can each declare under one name.  Any other `self` — a collection's cascade
    /// takes `vector<T>`, which `type_def_nr` maps to the generic `vector` def — answers yes,
    /// as does a function without parameters (no hook has that shape; the declaration checks,
    /// `check_drop_signature`, refuse one), so neither is held to a match it cannot state.
    #[must_use]
    pub fn hook_takes(&self, f: u32, type_def: u32) -> bool {
        let Some(first) = self.def(f).attributes.first() else {
            return true;
        };
        let takes = self.type_def_nr(&first.typedef);
        if takes == u32::MAX
            || !matches!(
                self.def_type(takes),
                DefType::Struct | DefType::Enum | DefType::EnumValue
            )
        {
            return true;
        }
        takes == type_def
            || takes == self.method_family(type_def)
            || (self.def_type(type_def) == DefType::EnumValue
                && takes == self.def(type_def).parent())
    }

    /// Is `d_nr` a function a drop site calls: a type's own `OpDrop` hook, its `OpDropAll` cascade,
    /// or the skip-capable `OpDropAllExcept`?  The reverse of [`Self::drop_hook_nr`],
    /// [`Self::drop_cascade_nr`] and [`Self::drop_cascade_except_nr`], spelled with the same method
    /// names they mangle.
    #[must_use]
    pub fn is_drop_function(&self, d_nr: u32) -> bool {
        if d_nr == u32::MAX || d_nr as usize >= self.definitions.len() {
            return false;
        }
        let def = self.def(d_nr);
        def.def_type == DefType::Function
            && [Self::DROP_SUFFIX, "_OpDropAll", "_OpDropAllExcept"]
                .iter()
                .any(|m| def.name.ends_with(m))
    }

    /// Is `d_nr` a cascade the compiler synthesizes — a type's `OpDropAll`, `OpDropAllExcept` or
    /// `OpCopyAll` — rather than a hook the program wrote?  A cascade walks the record's own
    /// members where they live: each one it binds is a walk position, released or filled in
    /// place, never a value of its own (`@FR-H-DropOnce`).
    #[must_use]
    pub fn is_synthesized_cascade(&self, d_nr: u32) -> bool {
        if d_nr == u32::MAX || d_nr as usize >= self.definitions.len() {
            return false;
        }
        let def = self.def(d_nr);
        def.def_type == DefType::Function
            && ["_OpDropAll", "_OpDropAllExcept", "_OpCopyAll"]
                .iter()
                .any(|m| def.name.ends_with(m))
    }

    /// Is `d_nr` the cascade of a record that closures of several files share
    /// (`Definition::is_program_record`)?  What it releases is a fact of them all.
    #[must_use]
    pub fn is_cascade_of_program_record(&self, d_nr: u32) -> bool {
        self.is_synthesized_cascade(d_nr)
            && self.def(d_nr).attributes.first().is_some_and(|a| {
                let t = self.type_def_nr(a.typedef.base());
                (t as usize) < self.definitions.len() && self.def(t).is_program_record()
            })
    }

    /// Is `d_nr` the cascade of a type no file declares — the `__nullable<S>` a `S?` field
    /// is stored as or one of its two variants, a tuple's record, a generic type's instance, the
    /// captures of a lambda in a generic's instance?  Whichever file names such a
    /// type first makes it, so its cascade is no one file's (@PLN249 B10c): a file built apart
    /// writes its own copy.
    #[must_use]
    pub fn is_cascade_of_spelled_type(&self, d_nr: u32) -> bool {
        let spelled = |t: u32| {
            (t as usize) < self.definitions.len() && {
                let def = self.def(t);
                def.name.contains('<') || def.synthetic == Some("closure_instance")
            }
        };
        self.is_synthesized_cascade(d_nr)
            && self.def(d_nr).attributes.first().is_some_and(|a| {
                let t = self.type_def_nr(a.typedef.base());
                spelled(t)
                    || ((t as usize) < self.definitions.len()
                        && self.def(t).def_type == DefType::EnumValue
                        && spelled(self.def(t).parent))
            })
    }

    /// Does this program declare ANY `OpDrop`?
    ///
    /// The cheap gate in front of the whole cascade: with no hook anywhere, no type can own
    /// a droppable, so every walk below would answer `false` and every synthesis step would
    /// produce nothing. That is the overwhelmingly common program, and it should not pay for
    /// a feature it does not use.
    #[must_use]
    pub fn any_drop_hook(&self) -> bool {
        self.definitions
            .iter()
            .any(|d| d.def_type == DefType::Function && d.name.ends_with(Self::DROP_SUFFIX))
    }

    /// @PLN139 — the function that releases everything a value of this type owns: the
    /// synthesized CASCADE when the type has members to release, else the type's own hook.
    ///
    /// This is what a drop site calls. The two-level answer is why the cascade is only
    /// synthesized for types that actually own a member (`Parser::synth_drop_cascades`): a
    /// type whose drop is just its own hook keeps calling that hook directly, so a program
    /// that owns no containers is byte-identical to one compiled before the cascade existed.
    /// `@FR-H-Drop` / D-heap-13 — the per-element `vector<T>` DEF (the `DefType::Vector`
    /// [`Self::vector_def`] mints beside the wrapper), or `u32::MAX` where this program never
    /// built one — then no binding of that type exists to release.
    ///
    /// The DROP sites' own narrow question, and deliberately not [`Type::heap_def_nr`]
    /// widened: that predicate's `Reference | Enum` pattern is written out across the parser,
    /// the scope pass, both backends and the hoist, so widening IT moves all of them at once
    /// (`formal/heap-history.md` D-heap-13 records the count).
    ///
    /// Found by the element's DEFINITION, in whichever source recorded it: the passes that ask
    /// run with the program's source current, where a library's `vector<Ch>` has no name and a
    /// program's own `Ch` has the same one.  Of several (each source records its own) the first,
    /// which is one type and one release; one that says its element goes before one only a
    /// layout named, since a release walks the element.
    #[must_use]
    pub fn collection_def_nr(&self, elem: &Type) -> u32 {
        let bare = Type::Vector(Box::new(elem.without_deps()), Deps::none());
        let find = |name: &str| {
            self.def_names
                .every(name)
                .filter(|&d| self.def_type(d) == DefType::Vector && self.is_vector_of(d, elem))
                .min_by_key(|&d| (!matches!(self.def(d).returned.base(), Type::Vector(..)), d))
        };
        find(&bare.name(self))
            .or_else(|| find(&self.apart_vector_name(elem)))
            .unwrap_or(u32::MAX)
    }

    /// Is `d`, a definition named as a vector of `elem` is, the vector of that very type — and
    /// not of another one of its name?  One made for a layout alone ([`Self::check_vector`])
    /// says its element as its parent.
    pub(super) fn is_vector_of(&self, d: u32, elem: &Type) -> bool {
        match self.def(d).returned.base() {
            Type::Vector(held, _) => {
                Self::element_definition(held) == Self::element_definition(elem)
            }
            _ => self.def(d).parent == self.type_def_nr(elem),
        }
    }

    /// The one definition an element of type `t` is spelled from, past `?` and nested vectors:
    /// a record, an enum or a keyed collection's record.
    fn element_definition(t: &Type) -> Option<u32> {
        match t.base() {
            Type::Vector(inner, _) => Self::element_definition(inner),
            Type::Enum(d, _, _)
            | Type::Reference(d, _)
            | Type::Sorted(d, _, _)
            | Type::Index(d, _, _)
            | Type::Radix(d, _, _)
            | Type::Trie(d, _, _)
            | Type::Hash(d, _, _) => Some(*d),
            _ => None,
        }
    }

    /// The name of a vector of `elem` where another type of the element's name has the plain
    /// one: the definition's identity behind it, as [`Self::vector_wrapper_name`] does.
    pub(super) fn apart_vector_name(&self, elem: &Type) -> String {
        let mut name = Type::Vector(Box::new(elem.without_deps()), Deps::none()).name(self);
        if let Some(d) = Self::element_definition(elem) {
            name.push('#');
            name.push_str(&self.declared_identity(d));
        }
        name
    }

    /// The definition key of `type_def`'s synthesized drop cascade —
    /// `t_<LEN><spelling>_<method>`, for `OpDropAll` or `OpDropAllExcept`.
    ///
    /// ONE home for the name, so the parser's mint
    /// ([`Parser::drop_cascade_name`](crate::parser::Parser::drop_cascade_name)) and every
    /// lookup here spell the same key; two homes could only drift.
    ///
    /// An enum VARIANT is qualified by its enum (`E::Some`). A variant's name is unique only
    /// WITHIN its enum — that is what [`Self::variant_of`] exists to say — so a bare `Some`
    /// names no one type. Every `τ?` lowers to a `__nullable<τ>` whose variant is `Some`, so
    /// two droppable types used as nullable FIELDS mint the same cascade key twice, and the
    /// second trips the dual-definition guard.
    #[must_use]
    pub fn drop_cascade_key(&self, type_def: u32, method: &str) -> String {
        let def = self.def(type_def);
        if self.def_type(type_def) == DefType::EnumValue
            && def.parent() != u32::MAX
            && (def.parent() as usize) < self.definitions.len()
        {
            let owner = self.def(def.parent()).name();
            return Self::mangle_method(&format!("{owner}::{}", def.name()), method);
        }
        Self::mangle_method(def.name(), method)
    }

    /// Every lambda whose closure record has a drop cascade, paired with that cascade: the
    /// arms `OpDropFnRef` dispatches over (`@FR-L-CapOwn`, loft#1609).  A fn-ref's run-time
    /// `d_nr` names the lambda; a lambda absent here has nothing to drop.
    #[must_use]
    pub fn closure_drops(&self) -> Vec<(u32, u32)> {
        (0..self.definitions())
            .filter_map(|d| {
                let record = self.def(d).closure_record();
                if record == u32::MAX {
                    return None;
                }
                let cascade = self.drop_cascade_nr(record);
                (cascade != u32::MAX).then_some((d, cascade))
            })
            .collect()
    }

    /// Does any lambda's closure record have a drop cascade?  Gates `OpDropFnRef`, which is
    /// a no-op in a program where [`Self::closure_drops`] is empty.
    #[must_use]
    pub fn any_closure_drop(&self) -> bool {
        (0..self.definitions()).any(|d| {
            let record = self.def(d).closure_record();
            record != u32::MAX && self.drop_cascade_nr(record) != u32::MAX
        })
    }

    /// Does anything in this program RELEASE on a value's death — a drop hook, or a closure
    /// record's cascade over the stores it adopted (`@FR-L-CapOwn`)?  The gate of the rules
    /// that judge a copy and a move ((H-Copy-Refuse), (H-Spent)): both kinds of release are
    /// owned, and a copy of either releases it twice.
    #[must_use]
    pub fn any_release(&self) -> bool {
        self.any_drop_hook() || self.any_closure_drop()
    }

    /// Take definition `d` out of the name index and rename it `<name>`[`RETIRED`], so no
    /// lookup by its old name — a fresh one, or the index a cached program rebuilds from
    /// names — finds it again.  The definition itself stays where it is: code that already
    /// calls it keeps a valid target.
    pub fn retire_def_name(&mut self, d: u32) {
        debug_assert!(!self.definitions[d as usize].name.ends_with(RETIRED));
        let name = self.definitions[d as usize].name.clone();
        let source = self.definitions[d as usize].source;
        let made = self.definitions[d as usize].made;
        self.def_names.remove(&made_key(&name, made), source);
        self.def_names.remove(&made_key(&name, made), STD_SOURCE);
        self.definitions[d as usize].name = format!("{name}{RETIRED}");
        let renamed = self.definitions[d as usize].name.clone();
        self.def_names
            .insert_if_absent(&made_key(&renamed, made), source, d);
    }

    /// The name definition `d` was declared under — its name, less the suffix a retirement
    /// added.  What two parses of one program agree on, when only one of them ran the pass
    /// that retired it (a live-reload shadow session parses and stops).
    #[must_use]
    pub fn def_identity(&self, d: u32) -> &str {
        let name = &self.def(d).name;
        name.strip_suffix(RETIRED).unwrap_or(name)
    }

    /// `@FR-H-Drop` — the release function a scope end runs on a variable of type `tp`: a
    /// record's cascade (a struct-enum binding is a heap record with a discriminator at its
    /// head), a collection's own cascade over its elements, `u32::MAX` for a type whose end
    /// runs no hook.  The collection's is the COLLECTION's def (`collection_def_nr`), not the
    /// wrapper record's: a `vector<T>` binding's address is the wrapper record's on `--native`
    /// alone, and a collection cascade walks `self`, so one IR releases on both backends.
    /// The scope pass emits it (`scopes::drops::drop_hook`) and the store records ask it
    /// (`hook_skipped`), so a release the one emits is the release the other expects.
    #[must_use]
    pub fn release_cascade_nr(&self, tp: &Type) -> u32 {
        match tp.base() {
            Type::Reference(d, _) | Type::Enum(d, true, _) => self.drop_cascade_nr(*d),
            Type::Vector(elem, _) => self.drop_cascade_nr(self.collection_def_nr(elem)),
            _ => u32::MAX,
        }
    }

    #[must_use]
    pub fn drop_cascade_nr(&self, type_def: u32) -> u32 {
        if type_def == u32::MAX || type_def as usize >= self.definitions.len() {
            return u32::MAX;
        }
        let key = self.drop_cascade_key(type_def, "OpDropAll");
        let nr = self.type_hook(type_def, &key);
        if nr != u32::MAX {
            return nr;
        }
        self.drop_hook_nr(type_def)
    }

    /// The skip-capable variant of the cascade —
    /// `t_<LEN><Type>_OpDropAllExcept(self, skip, depth, at)` releases everything the type owns
    /// EXCEPT the member the PATH `(skip, depth)` names: `skip` byte offsets from this
    /// record, `depth` levels below it.  Both, because a member at offset 0 of a nested
    /// record shares its owner's address.  An ELEMENT has no byte path from its owner (it
    /// lives in its vector's record): `at` names it by reference, and each element walk of the
    /// record's own vector members skips the element equal to it — the null reference, and a
    /// path of depth 0, where nothing is skipped that way.
    ///
    /// `(H-Drop)`'s responsibility clause, field-grained: a closure that took a record's store
    /// over through one member (`@FR-L-CapOwn`, @C180, `capture_takeover`) runs that member's
    /// hooks at its own release, so the record's end releases every OTHER member.  A struct
    /// whose cascade releases a member has one (`Parser::synth_drop_cascades`); `u32::MAX` for
    /// any other type, and the take-over then leaves the record a borrow.
    #[must_use]
    pub fn drop_cascade_except_nr(&self, type_def: u32) -> u32 {
        if type_def == u32::MAX || type_def as usize >= self.definitions.len() {
            return u32::MAX;
        }
        let key = self.drop_cascade_key(type_def, "OpDropAllExcept");
        self.type_hook(type_def, &key)
    }

    /// Does this type have a SYNTHESIZED drop cascade (as opposed to only its own hook)?
    ///
    /// The question stage C asks before treating a copy into a container as a MOVE: a source
    /// may only stop dropping when something else has taken over. While the cascade covers
    /// fields but not yet enum payloads or collection elements (@PLN139 stages D/E), this is
    /// what keeps the two halves in step — a container the cascade cannot yet release does
    /// not take ownership, so its source keeps dropping and nothing is silently leaked.
    #[must_use]
    pub fn has_drop_cascade(&self, type_def: u32) -> bool {
        if type_def == u32::MAX || type_def as usize >= self.definitions.len() {
            return false;
        }
        let key = self.drop_cascade_key(type_def, "OpDropAll");
        self.type_hook(type_def, &key) != u32::MAX
    }

    /// @PLN139 stage A — does dropping a value of this type require doing ANYTHING?
    ///
    /// True when the type declares `OpDrop` itself, or when it transitively OWNS a member
    /// that does: a struct field, an enum variant's payload, a collection's element. It is
    /// the question the drop cascade asks per type, and the reason it is a separate fact
    /// from [`drop_hook_nr`](Self::drop_hook_nr): the hook answers *"does T run code of its
    /// own"*, this answers *"does T's death mean any work at all"*. A wrapper with no hook
    /// of its own around a type that has one answers `false` to the first and `true` here,
    /// and that combination is exactly loft#849 — the container nobody drops.
    ///
    /// **Cycle-guarded, because a type may reach itself.** A tree node holding
    /// `children: vector<Node>` is ordinary loft, and a naive walk recurses forever. A def
    /// already on the current path answers `false`: it contributes nothing the walk has not
    /// already asked about, so the fixpoint is the union over the acyclic paths.
    ///
    /// Answering per CALL rather than memoising is deliberate at this stage — the query is
    /// asked once per type at a drop site, not per site, and a cache would have to be
    /// invalidated as definitions arrive (a library's hook is registered after its type).
    /// If a later stage measures it hot, the memo belongs beside `known_type`, keyed the
    /// same way.
    #[must_use]
    pub fn owns_droppable(&self, type_def: u32) -> bool {
        let mut path = HashSet::new();
        self.owns_droppable_walk(type_def, &mut path)
    }

    /// `@FR-O-Owner`, `@FR-G-Mono` (loft#3554) — does a call of `d` answer a list in a store of its own,
    /// which no buffer of the caller names?  A generic's instance does: its template decided the
    /// return before `T` had a shape, so it takes no return buffer.  One that lends (`-> vector<T>`
    /// of a parameter) names what it lends in its deps, and an operator or a bodiless declaration
    /// answers by its own rules.  `LOFT_NO_OWNED_LIST=1` answers no.
    #[must_use]
    pub fn answers_unnamed_list(&self, d: u32) -> bool {
        if (d as usize) >= self.definitions.len()
            || crate::env_once!(std::env::var_os("LOFT_NO_OWNED_LIST").is_some())
        {
            return false;
        }
        let def = self.def(d);
        let def_body = self.body(d);
        self.def_type(d) == DefType::Function
            && *def_body.code() != Value::Null
            && !def.returned_ref
            && matches!(def.returned().base(), Type::Vector(_, _))
            && def.returned().depend().is_empty()
            && def.hidden_return_buffer_attr().is_none()
    }

    /// Is `n` a call whose list needs an owner made for it where it is bound: one through a function
    /// value (loft#2984), or one of [`Self::answers_unnamed_list`]?
    #[must_use]
    pub fn answers_own_list(&self, n: &Value) -> bool {
        n.value_call().is_some()
            || matches!(n.unspan(), Value::Call(d, _) if self.answers_unnamed_list(*d))
    }

    /// `@FR-L-CapOwn` — the closure record a struct's fn FIELD is built into, where that record
    /// has something to release: a captured store it may adopt (an attribute typed `Reference`
    /// with deps), or a captured droppable.  The record lives in the struct's own store
    /// (`OpChildRec`, loft#1867), so the struct answers for what it adopted, as it answers for
    /// any other member.  One lambda per field (`assigned_lambda_d_nr`).
    #[must_use]
    pub fn fn_field_record(&self, a: &Attribute) -> Option<u32> {
        if !matches!(a.typedef.base(), Type::Function(..)) || a.assigned_lambda_d_nr == u32::MAX {
            return None;
        }
        let record = self.def(a.assigned_lambda_d_nr).closure_record();
        if record == u32::MAX {
            return None;
        }
        let holds = self
            .def(record)
            .attributes()
            .iter()
            .any(|c| matches!(c.typedef.base(), Type::Reference(_, deps) if !deps.is_empty()));
        (holds || self.owns_droppable(record)).then_some(record)
    }

    fn owns_droppable_walk(&self, d_nr: u32, path: &mut HashSet<u32>) -> bool {
        if d_nr == u32::MAX || d_nr as usize >= self.definitions.len() {
            return false;
        }
        if !path.insert(d_nr) {
            return false; // already on this path — see the cycle note above
        }
        if self.drop_hook_nr(d_nr) != u32::MAX
            || d_nr == self.iterator_def()
            || Holds::of_record(self.def(d_nr).label()).hook
        {
            return true;
        }
        if self.def(d_nr).attributes().iter().any(|a| {
            self.type_owns_droppable(&a.typedef, path)
                || (d_nr < self.fn_fields_settled && self.fn_field_record(a).is_some())
        }) {
            return true;
        }
        // An enum's variants are its CHILDREN, not its attributes, and each carries its own
        // payload fields — so a droppable in `WH { h: H }` is reachable only this way.
        self.children_of(d_nr)
            .filter(|&c| self.def_type(c) == DefType::EnumValue)
            .any(|c| self.owns_droppable_walk(c, path))
    }

    /// The [`owns_droppable`](Self::owns_droppable) walk over a member's TYPE — the step
    /// that decides which type constructors can carry a droppable inside them.
    ///
    /// Every heap-record constructor forwards to its record definition; `Vector` and the
    /// keyed collections forward to their element, because owning a collection of
    /// droppables is owning the droppables. `Optional` / `RefVar` / `Rewritten` are
    /// wrappers over a base type and peel. A `Function` does NOT forward: what a closure holds
    /// is known per FIELD, by the record that owns the field ([`Self::fn_fields_settled`]).
    /// Does a value of this TYPE own a droppable somewhere inside it — a struct through
    /// its fields, a vector through its elements, at any depth?  The type-level twin of
    /// [`Self::owns_droppable`], for a container that has no def of its own (a `vector<S>`).
    #[must_use]
    pub fn type_owns_droppable_anywhere(&self, t: &Type) -> bool {
        let mut inner = t;
        while let Type::Vector(b, _) | Type::Optional(b) | Type::RefVar(b) | Type::Rewritten(b) =
            inner
        {
            inner = b;
        }
        let (Type::Reference(d, _)
        | Type::Enum(d, true, _)
        | Type::Sorted(d, _, _)
        | Type::Index(d, _, _)
        | Type::Radix(d, _, _)
        | Type::Trie(d, _, _)
        | Type::Hash(d, _, _)) = inner.base()
        else {
            return self.type_owns_droppable(inner, &mut HashSet::new());
        };
        let known = self
            .droppable_memo
            .with(|m: Option<&mut HashMap<u32, bool>>| m.as_ref()?.get(d).copied());
        if let Some(owns) = known {
            return owns;
        }
        let owns = self.owns_droppable_walk(*d, &mut HashSet::new());
        self.droppable_memo
            .with(|m: Option<&mut HashMap<u32, bool>>| m.map(|m| m.insert(*d, owns)));
        owns
    }

    /// Keep what [`Self::type_owns_droppable_anywhere`] answers for a record until the span
    /// drops: a fact of types alone, for a stretch in which no type changes.
    pub(crate) fn open_droppable_memo(&self) -> ScopedSpan {
        self.droppable_memo.open(HashMap::<u32, bool>::default())
    }

    /// Does a value of this TYPE hold a generator handle somewhere inside it — the part of
    /// [`Self::type_owns_droppable_anywhere`] that is owned DATA rather than a resource with a
    /// hook (loft#1585): a removal releases it where `(H-Drop-Not)` runs no hook.
    #[must_use]
    pub fn type_holds_generator(&self, t: &Type) -> bool {
        fn walk(data: &Data, t: &Type, path: &mut HashSet<u32>) -> bool {
            match t {
                Type::Iterator(..) => true,
                Type::Reference(d, _)
                | Type::Enum(d, true, _)
                | Type::Sorted(d, _, _)
                | Type::Index(d, _, _)
                | Type::Hash(d, _, _)
                | Type::Radix(d, _, _)
                | Type::Trie(d, _, _) => {
                    path.insert(*d)
                        && (Holds::of_record(data.def(*d).label()).generator
                            || data
                                .def(*d)
                                .attributes
                                .iter()
                                .any(|a| walk(data, &a.typedef, path))
                            || data
                                .children_of(*d)
                                .filter(|&c| data.def_type(c) == DefType::EnumValue)
                                .any(|c| {
                                    data.def(c)
                                        .attributes
                                        .iter()
                                        .any(|a| walk(data, &a.typedef, path))
                                }))
                }
                Type::Vector(e, _) => walk(data, e, path),
                Type::Optional(i) | Type::RefVar(i) | Type::Rewritten(i) => walk(data, i, path),
                Type::Tuple(es) => es.iter().any(|e| walk(data, e, path)),
                _ => false,
            }
        }
        walk(self, t, &mut HashSet::new())
    }

    /// The name of the function that releases the generator frames a KEYED collection's
    /// records hold (loft#1601) — one per collection type, synthesized beside the drop
    /// cascades (`Parser::synth_drop_cascades`) and called where the collection dies.
    #[must_use]
    pub fn keyed_frames_name(&self, tp: &Type) -> String {
        format!("__frames_{}", tp.base().without_deps().name(self))
    }

    /// Is `tp` a keyed collection whose records hold a generator handle (loft#1601)?
    #[must_use]
    pub fn keyed_holds_generator(&self, tp: &Type) -> bool {
        matches!(
            tp.base(),
            Type::Sorted(_, _, _)
                | Type::Index(_, _, _)
                | Type::Hash(_, _, _)
                | Type::Radix(_, _, _)
                | Type::Trie(_, _, _)
        ) && self.type_holds_generator(tp)
    }

    fn type_owns_droppable(&self, t: &Type, path: &mut HashSet<u32>) -> bool {
        match t {
            Type::Reference(d, _)
            | Type::Enum(d, true, _)
            | Type::Sorted(d, _, _)
            | Type::Index(d, _, _)
            | Type::Radix(d, _, _)
            | Type::Trie(d, _, _)
            | Type::Hash(d, _, _) => self.owns_droppable_walk(*d, path),
            Type::Vector(elm, _) => self.type_owns_droppable(elm, path),
            Type::Optional(inner) | Type::RefVar(inner) | Type::Rewritten(inner) => {
                self.type_owns_droppable(inner, path)
            }
            Type::Tuple(elms) => elms.iter().any(|e| self.type_owns_droppable(e, path)),
            // A generator handle owns its frame (loft#1585): whatever holds one releases it.
            Type::Iterator(..) => true,
            _ => false,
        }
    }

    /// The stdlib's `type iterator` — the definition a stored generator handle has
    /// (loft#1585) — or `u32::MAX` before the stdlib declares it.
    #[must_use]
    pub fn iterator_def(&self) -> u32 {
        self.source_nr(0, "iterator")
    }

    /// Does any record field or collection element hold a generator handle?  Such a member is
    /// released by its container's cascade (loft#1585), so the cascade pass has work even in
    /// a program that declares no `OpDrop`.
    #[must_use]
    pub fn any_generator_member(&self) -> bool {
        fn holds(t: &Type) -> bool {
            match t {
                Type::Iterator(..) => true,
                Type::Vector(e, _) => holds(e),
                Type::Optional(i) | Type::Rewritten(i) => holds(i),
                Type::Tuple(es) => es.iter().any(holds),
                _ => false,
            }
        }
        self.definitions.iter().any(|d| {
            matches!(
                d.def_type,
                DefType::Struct | DefType::EnumValue | DefType::Vector
            ) && (d.attributes.iter().any(|a| holds(&a.typedef))
                || holds(&d.returned)
                || Holds::of_record(d.label()).generator)
        })
    }
}
