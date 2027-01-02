// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, the types a program makes

//! The definitions made from a type rather than declared: the vector, tuple and nullable forms,
//! the instances of a generic struct or enum, and which are still open.

use super::{
    AppliedImport, Attribute, Data, DefType, Definition, Deps, IntegerSpec, KeyKind,
    LinkedFieldGroup, LinkedFieldKind, Position, STD_SOURCE, TV_FIELD, Type, Value,
    element_stack_align, element_stack_size, made_key,
};
use crate::lexer::Lexer;
use std::num::NonZeroU8;

impl Data {
    /// Point every `Type::Unknown(n)` whose def has since become real at that real type.
    ///
    /// An in-file forward reference resolves by ADOPTION: the name becomes a
    /// `DefType::Unknown` stub, and the later declaration upgrades that stub in place,
    /// same def number. Nothing then rewrites the `Type::Unknown(stub)` values already
    /// stored — the mechanism that would, `rewrite_unknown_refs`, only runs for the
    /// cross-file import case, whose list is empty for a single file. It works anyway,
    /// because pass 2 RE-PARSES every type position with the declaration now visible.
    ///
    /// That leaves exactly one hole, and it is the one loft#944 fell into: a type frozen
    /// by an `if self.first_pass` guard is never re-parsed, so it keeps the pass-1 stub
    /// forever. A function's `returned` is set only in pass 1, so `fn mk() -> (integer, Q)`
    /// with `Q` declared below held `(integer, unknown)` while its body produced
    /// `(integer, Q)` — the two spellings of one type, unable to meet.
    ///
    /// Run at the end of pass 1, once every declaration has been seen. Defs that were
    /// never stubs have no `Unknown(n)` pointing at them, so this is inert for them.
    /// Note that `d_nr` was a forward-reference stub and has just been upgraded in place.
    ///
    /// Recorded at the moment it happens rather than inferred afterwards, because after the
    /// fact an adopted stub is indistinguishable from any other real def — and the
    /// difference matters: a generic template's type VARIABLE is also a def carrying
    /// `Type::Unknown`, and sweeping those rewrote `vector<T>` to a concrete type and took
    /// the whole stdlib down with `expected vector<text>, got vector<T>`.
    pub fn note_stub_adopted(&mut self, d_nr: u32) {
        self.adopted_stubs.push(d_nr);
        // The declaring source now owns that definition: a private import that bound its
        // stub must not hide the declaration from this source's importers (@C98).
        if let Some(keys) = self.private_imports.get_mut(&self.source) {
            keys.retain(|_, (def, _)| *def != d_nr);
        }
    }

    /// How many stubs have been adopted this pass: taken before a declaration, it lets
    /// [`Data::adopted_since`] name the stubs that one declaration adopted.
    #[must_use]
    pub fn adopted_stub_count(&self) -> usize {
        self.adopted_stubs.len()
    }

    /// The stubs adopted since `adopted_stub_count` answered `from`.
    #[must_use]
    pub fn adopted_since(&self, from: usize) -> &[u32] {
        self.adopted_stubs.get(from..).unwrap_or(&[])
    }

    pub fn resolve_adopted_stubs(&mut self, lexer: &mut Lexer) -> Vec<(u32, Type)> {
        let adopted = self.rewrite_adopted_stubs(lexer);
        self.adopted_stubs.clear();
        adopted
    }

    /// `@FR-F-Order` — [`Data::resolve_adopted_stubs`]'s rewrite with the adoptions kept, for
    /// the end of the header sweep: a type declared there after a signature named it (its
    /// file is later in a `use` cycle) is the type that signature means before any body is
    /// read.  Between the passes the same rewrite finds nothing left and hands the list on.
    pub fn rewrite_adopted_stubs(&mut self, lexer: &mut Lexer) -> Vec<(u32, Type)> {
        // Not a stub a GENERIC struct adopted: its target would be the bare template, where
        // each use names an instance whose arguments the paths that read them resolve
        // (@PLN165 D7).
        let adopted: Vec<(u32, Type)> = self
            .adopted_stubs
            .clone()
            .into_iter()
            .filter(|d| self.definitions[*d as usize].def_type != DefType::TypeTemplate)
            .map(|d| (d, self.definitions[d as usize].returned.clone()))
            .filter(|(_, ret)| !matches!(ret, Type::Unknown(_)))
            .collect();
        for (stub_nr, target) in &adopted {
            let (stub_nr, target) = (*stub_nr, target.clone());
            for d_nr in 0..self.definitions.len() {
                // Deliberately NOT `definitions[d].returned` for a function.  Pass 2
                // re-parses a signature and recomputes its return type in full — including
                // the tuple-return PROMOTION to `Reference(__tuple<…>)`, which asks whether
                // an element carries a lifetime concern and therefore answered "no" while
                // the member was unresolved.  Patching the member here would leave the
                // promotion undone and, worse, hide the fact that it was: `parse_function`
                // re-stores its result exactly when what pass 1 stored was unresolved, and
                // a swept type is no longer unresolved.  That silently produced an
                // unpromoted `-> (integer, ref(Q))` — which the interpreter tolerated and
                // `--native` read back as 0.  Sweep only what pass 2 does NOT recompute.
                for attr in &mut self.definitions[d_nr].attributes {
                    if let Some(new_ty) = Self::rewrite_type_opt(&attr.typedef, stub_nr, &target) {
                        attr.typedef = new_ty;
                    }
                }
                // …except that "pass 2 re-parses a signature" is not what `parse_function`
                // does: it stores `returned` on pass 1 only.  The TUPLE case above is why a
                // swept tuple return is unsound, and `promote_forward_tuple_returns` redoes
                // its promotion with the members resolved (`@FR-F-Order`); a stub NESTED in any other return (`-> vector<Memo>` with `Memo`
                // declared below) has no promotion to redo and nothing else re-resolves it
                // — `fill_all` peels only a bare `Unknown` and its `?`.  Left in place, every
                // caller read the call as `vector<unknown>`: `for m in chains(k) { m.name }`
                // was refused and `v = chains(k);` broke the statement after it (loft#2497).
                // A generic function's return is its instances' (loft#3510).
                if matches!(
                    self.definitions[d_nr].def_type,
                    DefType::Function | DefType::Generic
                ) {
                    let ret = &self.definitions[d_nr].returned;
                    // Rewrite only a return that names this stub: `rewrite_type_opt` builds a
                    // fresh argument list for a function type even when nothing in it
                    // changes, which cost the cold stdlib parse an allocation.
                    if !matches!(ret.base(), Type::Unknown(_))
                        && ret.any_node(
                            &mut |t| matches!(t.base(), Type::Unknown(n) if *n == stub_nr),
                        )
                        && !ret.any_node(&mut |t| matches!(t.base(), Type::Tuple(_)))
                        && let Some(new_ty) = Self::rewrite_type_opt(ret, stub_nr, &target)
                    {
                        self.definitions[d_nr].returned = new_ty;
                    }
                }
                // …and the function's variable table, which the two-pass parser
                // pre-populates in pass 1.  A local declared with a forward-referenced
                // type sits there as `Unknown(stub)`, and pass 2 — which resolves the name
                // — is refused by `change_var_type` for disagreeing with its own pass-1
                // slot.  Same rewrite, third place the type is stored.
                self.bodies[d_nr]
                    .variables
                    .resolve_unknown_stub(stub_nr, &target);
            }
        }
        // A tuple whose member was the stub could not register its `__tuple<…>` struct
        // while the member was unresolved — `tuple_def` refuses that, because both the
        // name and the frozen layout come from the members' spellings.  The members are
        // final now, so mint it here.  A STRUCT FIELD needs this and cannot get it any
        // other way: declarations are parsed in pass 1 only, so nothing re-parses
        // `struct W { t: (integer, Q) }` to ask again, and `fill_database` then reported
        // `field 't' of 'W' has no storage in that type's layout`.
        for d_nr in 0..self.definitions.len() {
            let ret = self.definitions[d_nr].returned.clone();
            self.ensure_tuple_defs(lexer, &ret);
            for a_nr in 0..self.definitions[d_nr].attributes.len() {
                let ty = self.definitions[d_nr].attributes[a_nr].typedef.clone();
                self.ensure_tuple_defs(lexer, &ty);
            }
        }
        adopted
    }

    /// Does `t`, anywhere inside it, still name a type that has not resolved?
    ///
    /// A forward reference parses as `Type::Unknown(stub)` and stays that way until the
    /// declaration adopts the stub. Any DERIVED artefact keyed on a type's spelling — a
    /// synthetic def name, a frozen layout — must wait for that, so it needs the question
    /// asked through wrappers and member lists rather than at the top level. Walks via
    /// [`Type::for_each_child`], the one place that knows which variants carry children,
    /// so a new variant inherits the answer instead of quietly returning `false`.
    #[must_use]
    pub fn type_has_unresolved(t: &Type) -> bool {
        if matches!(t, Type::Unknown(_)) {
            return true;
        }
        let mut found = false;
        t.for_each_child(&mut |c| {
            if Self::type_has_unresolved(c) {
                found = true;
            }
        });
        found
    }

    /// Register the synthetic `__tuple<…>` struct for every tuple inside `tp`.
    ///
    /// A tuple is stored as that struct, and everything needing its record shape —
    /// `type_def_nr`, `type_elm`, `fill_database` — resolves it by NAME.  A DECLARED
    /// tuple registers it the moment the type is parsed (`sub_type`, `parse_type_full`),
    /// so only an INFERRED one can be missing: `v = [(7, 8)]` names no type anywhere,
    /// and neither does `t = (7, 8); v = [t]`.  The lookup then answered `u32::MAX` and
    /// the literal was refused outright — "cannot build this record — its type never
    /// resolved" (loft#943).
    ///
    /// Nested tuples register inside-out, because `tuple_def` sizes each member from
    /// that member's own def.  A tuple with an unresolved member registers nothing —
    /// `tuple_def` refuses it there, which is the one home for that rule (loft#944).
    /// Idempotent.
    pub fn ensure_tuple_defs(&mut self, lexer: &mut Lexer, tp: &Type) {
        match tp {
            Type::Tuple(elems) => {
                for inner in elems {
                    self.ensure_tuple_defs(lexer, inner);
                }
                self.tuple_def(lexer, elems);
            }
            Type::Vector(inner, _) | Type::RefVar(inner) | Type::Optional(inner) => {
                self.ensure_tuple_defs(lexer, inner);
            }
            _ => {}
        }
    }

    /// Get a vector definition. This is a record with a single field pointing towards this vector.
    /// We need this definition as the primary record of a database holding a vector and its child records/vectors.
    pub fn vector_def(&mut self, lexer: &mut Lexer, tp: &Type) -> u32 {
        // The element type has to have a record shape before this def can point at it:
        // `parent` below is `type_def_nr(tp)`, and the literal that built this vector
        // reaches `new_record` with the same lookup.  An inferred tuple element is the
        // one shape that arrives unregistered (loft#943).
        self.ensure_tuple_defs(lexer, tp);
        // The wrapper is GLOBAL (source 0, below), so its field type keeps the element's shape
        // and none of its deps: a dep is a variable of the frame that asked first
        // (`[for x in vi { x }]` asks with `x`'s `ref(__tuple<…>)["_vector_1"]`), and in any
        // other frame that number names nothing or an unrelated local (loft#666's hazard,
        // `Type::without_deps`).
        let elm = tp.without_deps();
        let tp = &elm;
        let fld_tp = Type::Vector(Box::new(tp.clone()), Deps::none());
        let mut fld = fld_tp.name(self);
        let mut named = self.def_nr(&fld);
        if named != u32::MAX && !self.is_vector_of(named, tp) {
            // Another type of the element's name has the plain one here: a program's `Ch`
            // beside a library's.
            fld = self.apart_vector_name(tp);
            named = self.def_nr(&fld);
        }
        if named == u32::MAX {
            let d = self.add_def(&fld, lexer.pos(), DefType::Vector);
            self.definitions[d as usize].returned = fld_tp;
            let owner = self.type_def_nr(tp);
            self.set_parent(d, owner);
        }
        let name = self.vector_wrapper_name(tp);
        let d_nr = self.def_nr(&name);
        if d_nr == u32::MAX {
            let vd = self.add_def(&name, lexer.pos(), DefType::Struct);
            // Also register globally (source=0) so other files can find it.
            self.def_names.insert_if_absent(&name, STD_SOURCE, vd);
            // This synthetic wrapper is global, not owned by the file that
            // happened to first request it.  Stamp `source = 0` so a cache
            // reload's `rebuild_indices` (which keys `def_names` on each def's
            // own `source`) reproduces the global `(name, 0)` binding — without
            // it, `name_type(name, other_source)` returns `u16::MAX` after a
            // warm start and codegen emits `OpDatabase(db_tp=u16::MAX)`.
            let requested_from = self.definitions[vd as usize].source;
            self.definitions[vd as usize].source = 0;
            // …and drop the binding `add_def` just made under the REQUESTING
            // source, which the line above has made a lie: the def now lives at
            // source 0, so `(name, requesting_source)` is a cross-source alias
            // nothing records and nothing can replay.
            //
            // Harmless while the table only grows — every lookup finds the
            // global binding anyway. It bites on a REBUILD: `rebuild_indices`
            // reconstructs `def_names` from each definition's own source, so it
            // reproduces `(name, 0)` and not the stale one, and @PLN120's
            // rollback guard correctly reports an alias that went missing. A
            // library `pub fn` returning `vector<SomeStruct>` is what first
            // reached it — @PLN119 arc F's `engine_host::turn() -> Turn` — and
            // it took down a live-reload session on the first bad edit.
            if requested_from != STD_SOURCE {
                self.def_names.remove(&name, requested_from);
            }
            self.add_attribute(
                lexer,
                vd,
                "vector",
                Type::Vector(Box::new(tp.clone()), Deps::none()),
            );
            vd
        } else {
            d_nr
        }
    }

    /// P189 — register a synthetic struct definition for a tuple type
    /// shape `(T1, T2, ...)`.  Each tuple shape resolves to a single
    /// struct with attributes named `_0`, `_1`, ... so the rest of the
    /// type system (vector storage, field access, fill_database) can
    /// treat tuple-as-vector-element identically to struct-as-vector-element.
    ///
    /// Idempotent: returns the existing def_nr on subsequent calls
    /// for the same tuple shape.
    /// The spelling a tuple MEMBER is stored under — `@FR-L-Tuple`, loft#1503.
    ///
    /// A `Type::Reference` carries a dep list, and four sites read a NON-EMPTY one as
    /// *"this attribute holds a 12-byte `DbRef` sharing the source record"* rather than the
    /// record inline. That marker belongs to the closure-record attributes, whose own
    /// comment says user code always has empty deps — which stopped being true when a tuple
    /// member could be inferred from a local, since the inferred member type carries a dep on
    /// that local while the ANNOTATED spelling of the same tuple carries none.
    ///
    /// [`Self::tuple_def`] names the synthetic def from `Type::name`, which omits deps, so
    /// both spellings resolve to ONE def — while its attributes were registered from whichever
    /// spelling arrived first, giving one name two layouts (`__tuple<S,integer>` at 16 bytes
    /// with the member inline, or at 20 with a `DbRef`). Reads through the other spelling then
    /// answered `null`, a `DbRef`'s words as an integer, or an ICE.
    ///
    /// Canonicalising here is what keeps the two derivations in step: the NAME already drops
    /// deps, so the LAYOUT must drop them too. A tuple member is an ordinary struct field
    /// (`(L-Tuple)`: a tuple is a synthetic struct; `(T-Ref-El)`: a member is read at its own
    /// offset the way a field is), and an ordinary struct field of struct type stores the
    /// record inline — so inline is the model both spellings converge on.
    ///
    /// The dep is a LIFETIME fact and is untouched on the variable's own type; only the
    /// storage spelling is normalised.
    /// ⚠ A `u16::MAX` in the list is not a lifetime dep at all — it is the pointer/share
    /// MARKER, which is how an explicitly written `reference<T>` spells itself, and `(L-Ref)`
    /// keeps that a 4-byte record pointer rather than inline bytes.  A tuple type written in
    /// the source refuses a `reference<T>` member (`@FR-H-RefElem`), but a marked type can
    /// still arrive here through a substitution, and stripping the marker would inline its
    /// target.  So the normalisation applies to an INFERRED dep list only, and a marked list
    /// is left exactly as written.
    pub fn tuple_member_stored(t: &Type) -> Type {
        // `@FR-T-Record`, `@FR-L-Tuple` — a stored tuple's global `__tuple<…>` record owns its
        // inline members, so frame-local deps on `text`, collections, records, enums, functions
        // and nested tuples never enter the shared definition; only the `u16::MAX` pointer/share
        // marker on `Reference` (`@FR-L-Ref`) is a layout property and stays.
        match t {
            Type::Text(_) => Type::Text(Deps::none()),
            Type::Reference(d, deps) if !deps.is_empty() && !deps.contains(&u16::MAX) => {
                Type::Reference(*d, Deps::none())
            }
            Type::Enum(d, is_ref, _) => Type::Enum(*d, *is_ref, Deps::none()),
            Type::Index(d, keys, _) => Type::Index(*d, keys.clone(), Deps::none()),
            Type::Radix(d, keys, _) => Type::Radix(*d, keys.clone(), Deps::none()),
            Type::Trie(d, key, _) => Type::Trie(*d, key.clone(), Deps::none()),
            Type::Hash(d, keys, _) => Type::Hash(*d, keys.clone(), Deps::none()),
            Type::Sorted(d, keys, _) => Type::Sorted(*d, keys.clone(), Deps::none()),
            Type::Vector(elem, _) => {
                Type::Vector(Box::new(Self::tuple_member_stored(elem)), Deps::none())
            }
            Type::Function(params, ret, _, consts) => Type::Function(
                params.iter().map(Self::tuple_member_stored).collect(),
                Box::new(Self::tuple_member_stored(ret)),
                Deps::none(),
                *consts,
            ),
            Type::RefVar(inner) => Type::RefVar(Box::new(Self::tuple_member_stored(inner))),
            Type::Optional(inner) => {
                let base = Self::tuple_member_stored(inner);
                if &base == inner.as_ref() {
                    t.clone()
                } else {
                    Type::Optional(Box::new(base))
                }
            }
            Type::Tuple(elems) => {
                Type::Tuple(elems.iter().map(Self::tuple_member_stored).collect())
            }
            _ => t.clone(),
        }
    }

    /// Normalize member-level frame deps on a tuple (or nullable-in-flight tuple) element type via
    /// [`Self::tuple_member_stored`], leaving non-tuple types untouched.
    pub fn normalize_stored_tuple_type(t: &Type) -> Type {
        if matches!(t.base(), Type::Tuple(_)) {
            Self::tuple_member_stored(t)
        } else {
            t.clone()
        }
    }

    /// @PLN165 D3 — the instance of the type template `template` at `args` (`Box<integer>`):
    /// an ordinary struct whose fields are the template's with every variable replaced by its
    /// argument, laid out and emitted as its hand-written twin would be.  `tuple_def`'s four
    /// properties hold: NAMED from the arguments' identity spellings, so two widths or two
    /// element types are two instances and two dep lists are one (F12); IDEMPOTENT; DEFERRED
    /// (`u32::MAX`) while an argument is unresolved or still names a type variable — the
    /// pass-2 call mints it with final arguments (F11); REGISTERED for every source.  The
    /// instance records `(template, args)` on its definition (`instance_of`,
    /// `instance_args`).  `u32::MAX` too for an argument count the template does not take;
    /// the caller reports that.  An instance is an ordinary type: @FR-G-Type.
    pub fn instance_def(&mut self, lexer: &mut Lexer, template: u32, args: &[Type]) -> u32 {
        // A template refused at its declaration (`D-Regular`, @FR-G-Regular) has no instances to mint.
        if self.refused_type_templates.contains(&template) {
            return u32::MAX;
        }
        let params = self.definitions[template as usize].type_params.clone();
        // `never` is a poisoned site's type, not an argument: no instance holds one.
        // An argument mentioning a type variable mints an OPEN instance (@PLN165 D5,
        // `is_open_instance`), which is never laid out.
        if params.len() != args.len()
            || args.iter().any(Self::type_has_unresolved)
            || args.iter().any(|a| matches!(a.base(), Type::Never))
        {
            return u32::MAX;
        }
        let args: Vec<Type> = args.iter().map(Type::without_deps).collect();
        let spelled: Vec<String> = args.iter().map(|a| self.identity_spelling(a)).collect();
        // The template by its identity too: an instance lives in the standard library's
        // namespace, so two libraries each declaring a `Box<T>` minted one `Box<integer>`.
        let name = format!(
            "{}<{}>",
            self.declared_identity(template),
            spelled.join(",")
        );
        if let Some(nr) = self.def_names.get(&name, STD_SOURCE) {
            // Re-entrant through the field being added (`t: vector<Lst<T>>` names this very
            // instance), so an instance already being caught up is answered as it stands.
            if self.is_open_instance(nr) && self.catching_up.with(|c| c.insert(nr)) {
                let bindings: Vec<(u32, Type)> = params.iter().copied().zip(args).collect();
                self.catch_up_open_instance(lexer, template, nr, &bindings);
                self.catching_up.with(|c| c.remove(&nr));
            }
            return nr;
        }
        // Termination (@PLN165 D7): a template mentioning itself IRREGULARLY
        // (`Bad<vector<T>>` inside `Bad<T>`) has no finite set of instances, and closing its
        // fields would mint deeper ones forever.  The declaration refuses it (`D-Regular`);
        // this bound is what keeps the compiler finite until that report is read.
        if name.matches('<').count() > Self::MAX_INSTANCE_NESTING {
            return u32::MAX;
        }
        let position = self.definitions[template as usize].position;
        let enum_mixed = match self.definitions[template as usize].returned.base() {
            Type::Enum(_, mixed, _) => Some(*mixed),
            _ => None,
        };
        let kind = if enum_mixed.is_some() {
            DefType::Enum
        } else {
            DefType::Struct
        };
        let d = self.add_def(&name, &position, kind);
        self.def_names.insert_if_absent(&name, STD_SOURCE, d);
        self.definitions[d as usize].source = STD_SOURCE;
        self.definitions[d as usize].returned = match enum_mixed {
            Some(mixed) => Type::Enum(d, mixed, Deps::none()),
            None => Type::Reference(d, Deps::none()),
        };
        self.definitions[d as usize].instance_of = template;
        self.definitions[d as usize].instance_args.clone_from(&args);
        let bindings: Vec<(u32, Type)> = params.iter().copied().zip(args).collect();
        if enum_mixed.is_some() {
            self.fill_enum_instance(lexer, template, d, &bindings);
            return d;
        }
        for f in &self.template_fields(template) {
            self.copy_instance_field(lexer, d, f, &bindings);
        }
        d
    }

    /// An instance of a generic ENUM (@PLN165 D8) is the enum and each of its variants, minted
    /// together: the variant list (`Dot`, `Line`, … with their discriminants, as
    /// `parse_enum_values` records it) and one variant definition per template variant, its
    /// payload fields closed to the instance.  The variants keep their bare names — first-wins,
    /// as every `__nullable<S>` has its own `Null` and `Some` — and are found through their
    /// enum (`variant_of`), which is how a variant in context resolves.
    fn fill_enum_instance(
        &mut self,
        lexer: &mut Lexer,
        template: u32,
        d: u32,
        bindings: &[(u32, Type)],
    ) {
        let list = self.definitions[template as usize].attributes.clone();
        for a in list
            .iter()
            .filter(|a| matches!(a.typedef.base(), Type::Enum(e, _, _) if *e == template))
        {
            let Type::Enum(_, variant_mixed, _) = *a.typedef.base() else {
                continue;
            };
            let a_nr = self.add_attribute(
                lexer,
                d,
                &a.name,
                Type::Enum(d, variant_mixed, Deps::none()),
            );
            self.definitions[d as usize].attributes[a_nr].constant = true;
            self.definitions[d as usize].attributes[a_nr].value = a.value.clone();
        }
        let variants: Vec<u32> = self
            .children_of(template)
            .filter(|&c| self.def_type(c) == DefType::EnumValue)
            .collect();
        let position = self.definitions[d as usize].position;
        for v in variants {
            let vname = self.definitions[v as usize].name.clone();
            let vd = self.add_def(&vname, &position, DefType::EnumValue);
            self.definitions[vd as usize].source = STD_SOURCE;
            self.set_parent(vd, d);
            // As its template variant says: a payload variant is `Enum(_, true)`, and a unit
            // variant of a mixed enum takes its parent's form (`parse_enum_values`).
            let variant_mixed = matches!(
                self.definitions[v as usize].returned.base(),
                Type::Enum(_, true, _)
            );
            self.definitions[vd as usize].returned = Type::Enum(d, variant_mixed, Deps::none());
            let fields = self.definitions[v as usize].attributes.clone();
            for f in &fields {
                self.copy_instance_field(lexer, vd, f, bindings);
            }
        }
    }

    /// `@FR-G-Regular` — give an OPEN instance the template fields it lacks.  A template that
    /// names itself regularly (`t: vector<Lst<T>>` inside `Lst<T>`) mints its open instance
    /// while its own declaration is still being read, so the instance copied a variant before
    /// that variant had the field: `match l { Cons { t } … }` inside `fn f<T>(l: Lst<T>)` read
    /// "variant Cons has no field 't'".  An open instance is never laid out, so
    /// adding the missing fields when it is named again is safe; a closed one is minted after
    /// the declaration and is complete.
    fn catch_up_open_instance(
        &mut self,
        lexer: &mut Lexer,
        template: u32,
        d: u32,
        bindings: &[(u32, Type)],
    ) {
        let has = |data: &Self, owner: u32, field: &str| {
            data.definitions[owner as usize]
                .attributes
                .iter()
                .any(|a| a.name == field)
        };
        if self.definitions[d as usize].def_type == DefType::Enum {
            let variants: Vec<u32> = self
                .children_of(template)
                .filter(|&c| self.def_type(c) == DefType::EnumValue)
                .collect();
            for v in variants {
                let vname = self.definitions[v as usize].name.clone();
                let Some(vd) = self
                    .children_of(d)
                    .find(|&c| self.definitions[c as usize].name == vname)
                else {
                    continue;
                };
                for f in &self.definitions[v as usize].attributes.clone() {
                    if !has(self, vd, &f.name) {
                        self.copy_instance_field(lexer, vd, f, bindings);
                    }
                }
            }
            return;
        }
        for f in &self.template_fields(template) {
            if !has(self, d, &f.name) {
                self.copy_instance_field(lexer, d, f, bindings);
            }
        }
    }

    /// A generic struct's FIELDS, which each instance copies — not its method members, which
    /// stay on the template, where a method call on any instance finds them (@PLN165 D6).
    fn template_fields(&self, template: u32) -> Vec<Attribute> {
        self.definitions[template as usize]
            .attributes
            .iter()
            .filter(|a| !matches!(a.typedef.base(), Type::Routine(_)))
            .cloned()
            .collect()
    }

    /// Deeper than this an instance's arguments stop being spelled — the bound behind
    /// `D-Regular` (see [`Data::instance_def`]).
    const MAX_INSTANCE_NESTING: usize = 48;

    /// Give instance `d` the template field `f`: its type with the instance's bindings applied
    /// and every open instance in it closed ([`Data::close_open`]), and the field's flags.
    fn copy_instance_field(
        &mut self,
        lexer: &mut Lexer,
        d: u32,
        f: &Attribute,
        bindings: &[(u32, Type)],
    ) {
        let tp = self.close_open(lexer, &f.typedef, bindings);
        // A field that holds a TUPLE needs its record before the instance is laid out, as a
        // declared struct's tuple field has it from its parse: missing, the layout waited for
        // it (`lay_out_late`) and the record took an id after unrelated types, while the
        // generated `init()` creates it with the instance's fields — every id past it
        // disagreed on `--native` (a `W<integer>` with `p: (T, T)`).  Innermost first.
        let mut tuples: Vec<Vec<Type>> = Vec::new();
        tp.any_node(&mut |t| {
            if let Type::Tuple(elems) = t.base() {
                tuples.push(elems.clone());
            }
            false
        });
        for elems in tuples.into_iter().rev() {
            self.tuple_def(lexer, &elems);
        }
        let a_nr = self.add_attribute(lexer, d, &f.name, tp);
        let a = &mut self.definitions[d as usize].attributes[a_nr];
        a.mutable = f.mutable;
        a.constant = f.constant;
        a.const_field = f.const_field;
        a.pub_field = f.pub_field;
        a.value_const = f.value_const;
        a.init = f.init;
        a.nullable = f.nullable;
        a.hidden = f.hidden;
        a.name_made = f.name_made;
        a.value = f.value.clone();
        a.check = f.check.clone();
        a.check_message = f.check_message.clone();
    }

    /// `tp` with `bindings` applied and every OPEN instance in it closed — replaced by the
    /// instance its arguments name once the bindings decide them (@PLN165 D7).  An instance's
    /// fields are its template's through this: `Tree<text>`'s `kids: vector<Tree<T>>` is
    /// `vector<Tree<text>>`.  Regular recursion ends because `instance_def` registers a name
    /// before it fills the fields, so `Tree<text>` inside `Tree<text>` finds itself.  An
    /// argument still mentioning a variable afterwards keeps an open instance.
    pub fn close_open(&mut self, lexer: &mut Lexer, tp: &Type, bindings: &[(u32, Type)]) -> Type {
        // The open instances the type WRITES — collected before the bindings apply, because
        // one a binding brings in (`T ↦ Box<T>` for `Box<Box<T>>`'s field `v: T`) is already
        // the answer: closing it again under the same bindings recursed without end.
        let tp = tp.clone();
        let mut opens: Vec<u32> = Vec::new();
        tp.any_node(&mut |t| {
            if let Type::Reference(r, _) | Type::Enum(r, _, _) = t.base()
                && self.is_open_instance(*r)
                && !opens.contains(r)
            {
                opens.push(*r);
            }
            false
        });
        let mut pairs: Vec<(u32, Type)> = Vec::new();
        for o in opens {
            let args: Vec<Type> = self.definitions[o as usize]
                .instance_args
                .clone()
                .iter()
                .map(|a| self.close_open(lexer, a, bindings))
                .collect();
            let closed = self.close_instance(lexer, o, &args);
            if closed != u32::MAX && closed != o {
                pairs.push((o, Type::Reference(closed, Deps::none())));
            }
        }
        // At once: an instance's arguments may be the template's own variables in another
        // order (`Pair<V, K>` inside `Pair<K, V>`).
        pairs.extend(self.element_bindings(lexer, bindings));
        pairs.extend(bindings.iter().cloned());
        tp.substitute_simultaneous(&pairs)
    }

    /// Does `tp` still name something unresolved — a forward stub, or a generic struct's bare
    /// TEMPLATE, which is never a type (a stub inside `reference<…>` is adopted as the
    /// template before its arguments can be read, @PLN165 D7)?
    #[must_use]
    pub fn names_unresolved(&self, tp: &Type) -> bool {
        tp.any_node(&mut |t| match t.base() {
            Type::Unknown(_) => true,
            Type::Reference(d, _) => {
                (*d as usize) < self.definitions.len()
                    && self.definitions[*d as usize].def_type == DefType::TypeTemplate
            }
            _ => false,
        })
    }

    /// Give every instance of `template` the fields the template gained after it was minted —
    /// an instance its OWN declaration mints (`Tree<T>` in `kids: vector<Tree<T>>`) copied
    /// only the fields parsed before that mention — and re-close a field that was a forward
    /// stub when it was copied (@PLN165 D7).
    ///
    /// An ENUM template's fields are its variants' (loft#2171): its open instance, minted by a
    /// variant's own field (`Node { left: reference<Tree<T>> }`), copied that variant before
    /// the field, and was caught up only when something named it again — a generic function
    /// over `Tree<T>` on pass 1, the field itself on pass 2 — so a program with no such function
    /// laid the variant out with one field on pass 1 and two on pass 2 (the H5 contract).
    pub fn refresh_instances(&mut self, lexer: &mut Lexer, template: u32) {
        let params = self.definitions[template as usize].type_params.clone();
        if matches!(
            self.definitions[template as usize].returned.base(),
            Type::Enum(..)
        ) {
            for d in 0..self.definitions() {
                if self.definitions[d as usize].instance_of == template {
                    let args = self.definitions[d as usize].instance_args.clone();
                    let bindings: Vec<(u32, Type)> = params.iter().copied().zip(args).collect();
                    self.catch_up_open_instance(lexer, template, d, &bindings);
                }
            }
            return;
        }
        let fields = self.template_fields(template);
        for d in 0..self.definitions() {
            if self.definitions[d as usize].instance_of != template {
                continue;
            }
            let args = self.definitions[d as usize].instance_args.clone();
            let bindings: Vec<(u32, Type)> = params.iter().copied().zip(args).collect();
            for f in &fields {
                let a = self.attr(d, &f.name);
                if a == usize::MAX {
                    self.copy_instance_field(lexer, d, f, &bindings);
                } else if self.names_unresolved(&self.definitions[d as usize].attributes[a].typedef)
                {
                    // A field whose template type was a forward stub when the instance was
                    // minted: closed again from the template's resolved field.
                    let tp = self.close_open(lexer, &f.typedef, &bindings);
                    self.definitions[d as usize].attributes[a].typedef = tp;
                }
            }
        }
    }

    /// `@FR-G-Key` — the name a tuple shape's record is registered under:
    /// `__tuple<integer,text>`.  A member that names a library's record or enum — itself,
    /// behind `?` or `&`, or as a vector's element — spells it `x_lib::Fill`, so two
    /// libraries' types of one name give two records; every other member keeps its key name.  The record's member types are what
    /// reads its members, so one record for both shapes read the second library's values
    /// through the first one's layout (loft#2933).
    #[must_use]
    pub fn tuple_key(&self, types: &[Type]) -> String {
        let members: Vec<String> = types.iter().map(|t| self.tuple_member_key(t)).collect();
        format!("__tuple<{}>", members.join(","))
    }

    /// One member of `tuple_key`: the key name, a library's type at a leaf qualified.
    fn tuple_member_key(&self, t: &Type) -> String {
        match t {
            Type::Optional(inner) => format!("{}?", self.tuple_member_key(inner)),
            Type::Rewritten(inner) => self.tuple_member_key(inner),
            Type::RefVar(inner) => format!("&{}", self.tuple_member_key(inner)),
            Type::Vector(inner, _) if !matches!(inner.base(), Type::Unknown(_)) => {
                format!("vector<{}>", self.tuple_member_key(inner))
            }
            Type::Enum(d, _, _) | Type::Reference(d, _) if !self.is_type_var_placeholder(*d) => {
                self.declared_identity(*d)
            }
            _ => t.name(self), // schema-key — the `__tuple<…>` key every other member keeps
        }
    }

    pub fn tuple_def(&mut self, lexer: &mut Lexer, types: &[Type]) -> u32 {
        // Refuse while any member is still an unresolved forward reference.  BOTH things
        // this builds are derived from the members' spellings, and neither survives the
        // member resolving:
        //
        //  * the NAME.  `Type::Unknown` spells `"unknown"`, so a pass-1 `(integer, Q)` with
        //    `Q` declared below registers `__tuple<integer,unknown>` while pass 2 asks for
        //    `__tuple<integer,Q>` — a second def for one shape, which is what the H5
        //    cross-pass guard reported as an internal compiler error (loft#944).
        //  * the LAYOUT.  `element_stack_size`/`element_stack_align` have no arm for
        //    `Unknown` and fall through to 0 and 1, so the member is frozen at ZERO WIDTH —
        //    and the lookups above return early, so nothing ever recomputes it.  Making the
        //    name stable without this would reuse that layout and trade a loud ICE for a
        //    silently mis-sized tuple.
        //
        // Registration is simply deferred: the stub is adopted in place, and the pass-2
        // call for the same shape mints it once with final members.  Every type-position
        // caller discards this return value, and the emit-time callers run on resolved
        // types.  `u32::MAX` is what `type_def_nr` already answers for an unregistered
        // tuple, so the not-yet-known answer is spelled the way callers already read it.
        //
        // A member typed by a bare `null` has no layout either (`@FR-T-Record`): the tuple is
        // refused where its body ends (`refuse_untyped_members`), and laid out it stopped the
        // compiler before that.
        if types
            .iter()
            .any(|t| Self::type_has_unresolved(t) || matches!(t.base(), Type::Null))
        {
            return u32::MAX;
        }
        let name = self.tuple_key(types);
        if let Some(nr) = self.def_names.get(&name, STD_SOURCE) {
            return nr;
        }
        if let Some(nr) = self.def_names.get(&name, self.source) {
            return nr;
        }
        // The tuples inside come first, whoever asks: a member without a record of its own has no
        // layout, and the field was left out of this one.
        for t in types {
            self.ensure_tuple_defs(lexer, t);
        }
        let d = self.add_def(&name, lexer.pos(), DefType::Struct);
        // Register globally (source 0) so other files referencing the
        // same tuple shape resolve to the same def.  Stamp `source = 0` too so
        // a cache reload's `rebuild_indices` reproduces the global binding (see
        // `vector_def`).
        self.def_names.insert_if_absent(&name, STD_SOURCE, d);
        let requested_from = self.definitions[d as usize].source;
        self.definitions[d as usize].source = STD_SOURCE;
        // …and drop the binding `add_def` made under the requesting source, as `vector_def`
        // does: nothing records it, so a rebuild cannot reproduce it, and a debug session's
        // rollback reported it dropped for a library with a tuple parameter.
        if requested_from != STD_SOURCE {
            self.def_names.remove(&name, requested_from);
        }
        self.definitions[d as usize].returned = Type::Reference(d, Deps::none());
        let mut indices: Vec<u16> = Vec::with_capacity(types.len());
        let mut sizes_aligns: Vec<(u16, u8)> = Vec::with_capacity(types.len());
        for (i, t) in types.iter().enumerate() {
            // loft#1503 — the NAME above is built from `Type::name`, which omits a
            // `Reference`'s deps, so the LAYOUT must omit them too or one name carries two
            // layouts.  `tuple_member_stored` is that one spelling.
            let t = &Self::tuple_member_stored(t);
            let aname = format!("_{i}");
            let attr_idx = self.add_attribute(lexer, d, &aname, t.clone());
            // @PLN114 — a tuple element is nullable only if its TYPE says so, exactly
            // like a declared struct field.  `add_attribute` defaults `nullable:
            // true`, and a declared field overrides it from the declaration (`a: u8`
            // is not-null, `a: u8?` is not); the synthetic tuple attributes never
            // did, so every element resolved as nullable.  That split the op pair:
            // `NarrowIntKind::of` gave the WRITE `Short`/`ByteNullable` (the `+1`
            // sentinel encodings) while the READ resolved `ShortRaw`/`Byte`, so a
            // narrow element was written shifted and read raw — `(1,2)` read back
            // `(1,3)`.  The record picks the not-null pair on both sides; now so does
            // the tuple.
            self.set_attr_nullable(d, attr_idx, matches!(t, Type::Optional(_)));
            indices.push(attr_idx as u16);
            // For tuple element-size we use `data::element_size` (the
            // vector-storage width).  Natural alignment of an integer-
            // width field equals its size.  Text is 4 bytes via
            // interned heap pointer.  References are 12 bytes (DbRef);
            // alignment is 4.  Functions are 4 bytes (i32 d_nr); the
            // stack-slot inflation (to 20B) happens at read-back, not
            // here — the GROUP's storage view is what matters.
            let sz = element_stack_size(t) as u16;
            // @PLN114 A4 — one alignment table.  This used to carry an inline copy
            // of `element_align`'s rules, which had already drifted: it said
            // `Function => 4` where `element_align` says 8 (P249: the fn-ref slot's
            // 8-byte d_nr dictates the slot alignment).  Nothing compared them, so
            // nothing caught it.  `element_align` peels `Optional(τ)` itself.
            let align = element_stack_align(t);
            sizes_aligns.push((sz, align));
        }
        let alignment = LinkedFieldGroup::group_alignment(
            &sizes_aligns.iter().map(|&(_, a)| a).collect::<Vec<_>>(),
        );
        let size = LinkedFieldGroup::group_size(&sizes_aligns);
        // Register the tuple element field group — single Tuple-kind
        // group covering all `_0`, `_1`, … attributes in element order.
        // Used by codegen / runtime to identify tuple structs without
        // string-prefix matching on attribute names.  Alignment + size
        // are pre-computed so the layout routine can honour the
        // group's atomic placement.
        self.definitions[d as usize]
            .field_groups
            .push(LinkedFieldGroup {
                kind: LinkedFieldKind::Tuple,
                instance: 0,
                field_indices: indices,
                alignment,
                size,
            });
        // A tuple of a TYPE VARIABLE (`(T, U)` inside a template) is an OPEN instance of the
        // anonymous tuple template (`(G-Type)`): it keeps its members as written, so each
        // monomorph closes it to the tuple of their bindings ([`Data::close_instance`]).
        if types.iter().any(|t| self.mentions_type_var(t)) {
            self.definitions[d as usize].instance_args = types.to_vec();
        }
        d
    }

    /// @PLN25 — is `syn` the synthetic `__nullable<S>` enum that
    /// [`nullable_enum_for`](Self::nullable_enum_for) mints for struct `struct_d`?
    ///
    /// The two are ONE notion with two spellings: the source says `f: S?`, which reaches the
    /// parser as `Optional(Reference(S))`, and `typedef::synth_nullable_struct_fields`
    /// rewrites the declared FIELD type to `Enum(__nullable<S>, true)` so absence has a
    /// discriminant to live in.  Anything comparing a nullable struct type against another
    /// has to know they are the same type, and this is where that is decided.
    ///
    /// Asked the way the MINT keys its cache — the name AND the STRUCT's own source.  The
    /// source half is not decoration: two libraries may each define a `Chunk`, the synth is
    /// per-`(name, source)` for exactly that reason, and a name-only test would answer yes
    /// for the other library's `Chunk` (@PLN22 p379).
    #[must_use]
    pub fn is_nullable_synth_of(&self, syn: u32, struct_d: u32) -> bool {
        syn != u32::MAX
            && struct_d != u32::MAX
            && (syn as usize) < self.definitions.len()
            && (struct_d as usize) < self.definitions.len()
            && self.definitions[syn as usize].source == self.definitions[struct_d as usize].source
            && self.definitions[syn as usize].name
                == format!("__nullable<{}>", self.definitions[struct_d as usize].name)
    }

    /// The STRUCT a nullable heap type denotes, in either of its two spellings — the `τ?`
    /// the author writes (`Optional(Reference(S))`) and the synthetic enum the field
    /// rewrite produces (`Enum(__nullable<S>, true)`).
    ///
    /// `None` for anything that is not a nullable struct.  Use it wherever a site must
    /// treat a nullable heap value the same as its dense twin: the two spellings are ONE
    /// notion, and a site that recognises only the one it happens to see gives the same
    /// value two different layouts.  [`Self::same_nullable_struct`] is the two-sided
    /// question; this is the one-sided one.
    #[must_use]
    pub fn nullable_struct_payload(&self, tp: &Type) -> Option<u32> {
        match tp {
            Type::Optional(inner) => match &**inner {
                Type::Reference(d, _) => Some(*d),
                _ => None,
            },
            Type::Enum(syn, true, _) => {
                let def = self.definitions.get(*syn as usize)?;
                let inner = def.name.strip_prefix("__nullable<")?.strip_suffix('>')?;
                self.def_names.get(inner, def.source)
            }
            _ => None,
        }
    }

    /// The `S?` a value has that is read from a slot typed `__nullable<S>`, or `None` for any
    /// other type.  `LOFT_NO_LAMBDA_ANSWERS_VALUE=1` knows none.
    #[must_use]
    pub fn slot_value_type(&self, tp: &Type) -> Option<Type> {
        if !matches!(tp, Type::Enum(_, true, _))
            || !self.is_nullable_wrapper(tp)
            || crate::env_once!(std::env::var_os("LOFT_NO_LAMBDA_ANSWERS_VALUE").is_some())
        {
            return None;
        }
        let payload = self.nullable_struct_payload(tp)?;
        Some(Type::Optional(Box::new(Type::Reference(
            payload,
            Deps::none(),
        ))))
    }

    /// The tuple `t` with an `S?` member named as the source writes it: a stored one is the tagged
    /// slot `__nullable<S>` (`@FR-L-Null-Tag`), which a reader of the member asks for by `S?`.
    #[must_use]
    pub fn untagged_members(&self, t: &Type) -> Type {
        match t {
            Type::Tuple(elems) => {
                Type::Tuple(elems.iter().map(|e| self.untagged_members(e)).collect())
            }
            Type::Optional(inner) if matches!(inner.base(), Type::Tuple(_)) => {
                Type::optional(self.untagged_members(inner))
            }
            _ => self.slot_value_type(t).unwrap_or_else(|| t.clone()),
        }
    }

    /// The two spellings of a nullable STRUCT, compared as one type: `τ?` written by the
    /// author (`Optional(Reference(S))`) against the synthetic enum the field rewrite
    /// produces (`Enum(__nullable<S>, true)`).
    ///
    /// `None` when either side is not a nullable struct; `Some(struct_d)` naming the payload
    /// when both denote the same one.  Deps are deliberately ignored — this asks which TYPE,
    /// not which borrow.
    #[must_use]
    pub fn same_nullable_struct(&self, a: &Type, b: &Type) -> Option<u32> {
        let payload = |t: &Type| -> Option<(u32, bool)> {
            match t {
                Type::Optional(inner) => match &**inner {
                    Type::Reference(d, _) => Some((*d, false)),
                    _ => None,
                },
                Type::Enum(syn, true, _) => Some((*syn, true)),
                _ => None,
            }
        };
        let (a_d, a_syn) = payload(a)?;
        let (b_d, b_syn) = payload(b)?;
        match (a_syn, b_syn) {
            (false, true) if self.is_nullable_synth_of(b_d, a_d) => Some(a_d),
            (true, false) if self.is_nullable_synth_of(a_d, b_d) => Some(b_d),
            _ => None,
        }
    }

    /// @PLN25 E2a.1 — synthesize (once per struct) the nullable-enum type that
    /// backs a nullable embedded struct field / vector element: a 2-variant
    /// enum `{ Null, Some<fields-of struct_d> }`.  A nullable inline `Row` is
    /// byte-identical to this enum (discriminant at offset 0, `0` = absent), so
    /// the existing enum layout / construct / access / copy machinery carries
    /// null for free — see
    /// doc/claude/plans/25-nullable-sequences/embedded-record-null.md.
    ///
    /// Mirrors `parse_enum_values`' first-pass calls exactly — the parent's
    /// per-variant `constant` attributes, each variant's `enum` discriminant at
    /// offset 0, and the `Some` payload copied from `struct_d` — so the
    /// synthesized layout equals a hand-written `enum { Null, Some { … } }` by
    /// construction.  Idempotent + globally registered (source 0) like
    /// [`tuple_def`].
    /// Is this type the SYNTHETIC nullable wrapper — `__nullable<S>`, the enum
    /// [`Self::nullable_enum_for`] mints so an inline slot (a struct field, a vector or tuple
    /// element) can hold an absent `S`?
    ///
    /// `τ?` has two spellings, and this is the one that is not `Type::Optional`. A site that
    /// asks *"may this destination be absent?"* and matches only `Optional` calls the wrapper
    /// NON-null and is wrong in the direction that speaks: `(N-Store)` warned that a `W2?`
    /// "is stored into element 0 of the non-null type `__nullable<W2>`", which is the
    /// nullable type saying it is not one (loft#1123).
    ///
    /// ⚠ The spelling is tested by hand at about ten further sites (`typedef.rs`,
    /// `parser/builtins.rs`, `parser/control.rs`, `database/types.rs`, `database/format.rs`).
    /// They are not folded here yet, and each one is a place the same blindness can appear.
    #[must_use]
    pub fn is_nullable_wrapper(&self, tp: &Type) -> bool {
        match tp.base() {
            Type::Enum(d, _, _) | Type::Reference(d, _) => {
                *d != u32::MAX && self.def(*d).name.starts_with("__nullable<")
            }
            _ => false,
        }
    }

    /// The `__nullable<S>` a struct's nullable slots already use, without minting one: `None`
    /// when no field, element or local of the program holds an `S?` in a tagged slot.
    #[must_use]
    pub fn existing_nullable_enum(&self, struct_d: u32) -> Option<u32> {
        let name = format!("__nullable<{}>", self.def(struct_d).name);
        self.def_names
            .get(&name, self.definitions[struct_d as usize].source)
    }

    pub fn nullable_enum_for(&mut self, lexer: &mut Lexer, struct_d: u32) -> u32 {
        let struct_name = self.def(struct_d).name.clone();
        let name = format!("__nullable<{struct_name}>");
        // @PLN25 + @PLN22 (p379 `two_libs_same_struct_name`): key the synth enum on the
        // STRUCT's OWN source — NOT a single global `STD_SOURCE` entry.  Two libraries may
        // each define a struct of the same name (`Chunk`); a global `__nullable<Chunk>` binds
        // EVERY `vector<Chunk>` to whichever `Chunk` synth'd first, so the OTHER lib's element
        // resolves to the wrong payload struct — its fields are "not found", and a field WRITE
        // (`c.field[i] = v`) then collapses to a base-var reassign → "cannot change type from
        // __nullable<Chunk> to <field-type>".  `(name, struct_source)` uniquely identifies the
        // struct (a lib cannot define two structs of one name); a consumer that references the
        // struct (a different `self.source`) resolves to the same synth via the struct's source,
        // because deps parse before dependents.
        let struct_source = self.definitions[struct_d as usize].source;
        if let Some(nr) = self.def_names.get(&name, struct_source) {
            return nr;
        }
        // At the STRUCT's place, not where the parse stands: the file a definition lies in
        // names its functions in a per-file build (`opt::names`, @PLN249 B10b), and the
        // cascade made for this type takes its place — one name whichever file names `S?`.
        let _ = lexer;
        let pos = *self.definitions[struct_d as usize].position();
        // Create + register the synth and its two variants under the STRUCT's source (not the
        // current parse source), so `add_def`'s `(name, source)` registration + dual-definition
        // guard match the lookup key above, a `rebuild_indices` (cache-load path) re-derives the
        // SAME keys from each def's `.source`, and the variants are the same definitions
        // whichever file first names `S?` (@PLN249: a header keys them by their source).
        // `self.source` is retargeted until the variants exist.
        let saved_source = self.source;
        self.source = struct_source;
        let e = self.add_def(&name, &pos, DefType::Enum);
        // Struct-enum (carries payload) → discriminator type is Enum(e, true).
        // Set directly (not via set_returned): the `Some` variant below would
        // otherwise set it a second time and trip set_returned's once-only guard.
        self.definitions[e as usize].returned = Type::Enum(e, true, Deps::none());
        let enumerate = self.def_nr("enumerate");

        // Variant 0 — `Null` (unit, no payload).  nr = 0 ⇒ discriminant value 1
        // (enum values start at 1; `0` = absent).  A unit variant carries no
        // `enum` attribute of its own (matches `parse_enum_values`); its
        // discriminant rides the `Some` variant's offset-0 slot.
        let nv = self.add_def("Null", &pos, DefType::EnumValue);
        self.set_parent(nv, e);
        self.set_returned(nv, Type::Enum(e, true, Deps::none()));
        let null_attr = self.add_attribute(lexer, e, "Null", Type::Enum(e, true, Deps::none()));
        self.definitions[e as usize].attributes[null_attr].constant = true;
        self.set_attr_value(e, null_attr, Value::Enum(1, u16::MAX));

        // Variant 1 — `Some` carrying struct_d's fields.  nr = 1 ⇒ discriminant 2.
        let sv = self.add_def("Some", &pos, DefType::EnumValue);
        self.set_parent(sv, e);
        self.set_returned(sv, Type::Enum(e, true, Deps::none()));
        let some_attr = self.add_attribute(lexer, e, "Some", Type::Enum(e, true, Deps::none()));
        self.definitions[e as usize].attributes[some_attr].constant = true;
        self.set_attr_value(e, some_attr, Value::Enum(2, u16::MAX));
        // Discriminant at offset 0 — the layout pass keys on `fields[0].name ==
        // "enum"` to reserve offset 0 and pack the payload after it.
        let e_attr = self.add_attribute(
            lexer,
            sv,
            "enum",
            Type::Enum(enumerate, false, Deps::none()),
        );
        self.set_attr_value(sv, e_attr, Value::Enum(2, u16::MAX));
        // Single-payload form (see plans/25-nullable-sequences/single-payload-refactor.md):
        // the `Some` variant carries ONE inline `payload: S` field whose TYPE is `struct_d`
        // itself — the same struct definition as a standalone `S`.  The layout pass embeds
        // it after the discriminant, so `payload`'s region keeps S's exact dense field-offset
        // table (no reorder/gap-fill of S's own fields) and a sub-ref at the payload offset
        // IS a valid dense `S` reference.  Field access, key resolution, args/returns and
        // `??` therefore reuse the dense-`S` machinery with no copy and no per-field encode.
        // A method `fn m(self: S)` is a `Type::Routine` ATTRIBUTE on `S`, not a data field;
        // it is reached transparently through the payload, so it need not be re-copied here.
        self.add_attribute(
            lexer,
            sv,
            "payload",
            Type::Reference(struct_d, Deps::none()),
        );
        self.source = saved_source;

        self.mark_synthetic(e, "@PLN25 nullable-enum for embedded struct field");
        self.mark_synthetic(nv, "@PLN25 nullable-enum Null variant");
        self.mark_synthetic(sv, "@PLN25 nullable-enum Some variant");
        e
    }

    /// Plan-06 phase 4d.C step 1 — register the synthetic struct
    /// definition that backs `Type::Function` storage.  Mirrors
    /// [`tuple_def`]: idempotent, globally registered (source 0),
    /// returns the existing def_nr on subsequent calls.
    ///
    /// Storage layout (16 bytes total, finalised by `fill_database`
    /// + `Stores::finish_type` in later phases):
    /// - `_d_nr`: `i32` at offset 0 (4 bytes; `i32::MIN` = null fn-ref).
    /// - `_closure`: 12-byte stored DbRef at offset 4 (store_nr +
    ///   rec + pos pointing at the closure record in the same store).
    ///
    /// Phase 1 wires the **data-side definition only**; no database
    /// type-id is assigned yet, no fill_database arm routes through
    /// it, no codegen reads/writes it.  The function exists so phase
    /// 2 (opcode addition + Parts::DbRef + database routing) and
    /// phase 3 (codegen rework) have a single place to call.
    ///
    /// All fn-refs share the same storage shape regardless of
    /// signature, so the synthetic struct's name carries no
    /// argument-list suffix — `__fn_ref` is canonical and reused
    /// across every `Type::Function(...)` value in the program.
    pub fn fn_ref_def(&mut self, lexer: &mut Lexer) -> u32 {
        let name = "__fn_ref".to_string();
        if let Some(nr) = self.def_names.get(&name, STD_SOURCE) {
            return nr;
        }
        if let Some(nr) = self.def_names.get(&name, self.source) {
            return nr;
        }
        let d = self.add_def(&name, lexer.pos(), DefType::Struct);
        // Register globally (source 0) so every reference to
        // `Type::Function` across all source files resolves to the
        // same synthetic struct.  Stamp `source = 0` too so a cache reload's
        // `rebuild_indices` reproduces the global binding (see `vector_def`).
        self.def_names.insert_if_absent(&name, STD_SOURCE, d);
        let requested_from = self.definitions[d as usize].source;
        self.definitions[d as usize].source = STD_SOURCE;
        // …and drop the binding `add_def` made under the requesting source, as `vector_def`
        // does: nothing records it, so a rebuild cannot reproduce it, and a debug session's
        // rollback reported it dropped for a library with a tuple parameter.
        if requested_from != STD_SOURCE {
            self.def_names.remove(&name, requested_from);
        }
        self.definitions[d as usize].returned = Type::Reference(d, Deps::none());
        // `_d_nr`: 4-byte signed integer holding the function's
        // def-nr.  The integer alias `i32` carries the `size(4)`
        // annotation that fill_database honours via
        // `Data::forced_size(alias_d_nr)`.  When phase 2 routes
        // `Type::Function` through this synthetic struct,
        // fill_database registers `_d_nr` as `Parts::Int` (4-byte
        // storage) automatically.
        let i32_d_nr = self.def_nr("i32");
        let d_nr_attr_idx = self.add_attribute(
            lexer,
            d,
            "_d_nr",
            Type::Integer(IntegerSpec {
                min: i32::MIN + 1,
                max: i64::from(i32::MAX),
                not_null: false,
                forced_size: NonZeroU8::new(4),
            }),
        );
        if i32_d_nr != u32::MAX {
            self.definitions[d as usize].attributes[d_nr_attr_idx].alias_d_nr = i32_d_nr;
        }
        // `_closure`: 12-byte stored DbRef pointing at the captured-
        // state record in the host's store.  Phase 2 introduces
        // `Parts::DbRef` (12B) and a `Type` shape that fill_database
        // routes through it — for now we leave the attribute typed
        // as `Type::Reference(d, _)` (self-reference is a benign
        // placeholder that fill_database will overwrite once the
        // real DbRef Parts variant lands).  The data-side definition
        // is the load-bearing piece; the runtime layout is deferred.
        self.add_attribute(lexer, d, "_closure", Type::Reference(d, Deps::none()));
        d
    }

    pub fn check_vector(&mut self, d_nr: u32, elem: &Type, vec_tp: u16, pos: &Position) -> u32 {
        // A vector element's definition is the library's generic `vector` (`type_def_nr`), whose
        // name says nothing of the element: named after it, a `vector<vector<integer>>` was
        // registered a second time as `vector<vector>`, and the real one never took its type.
        let vec_name = if matches!(elem.base(), Type::Vector(..)) {
            Type::Vector(Box::new(elem.base().clone()), Deps::none()).name(self)
        } else {
            format!("vector<{}>", self.def(d_nr).name)
        };
        let mut v_nr = self.def_nr(&vec_name);
        if v_nr != u32::MAX && !self.is_vector_of(v_nr, elem) {
            let apart = self.collection_def_nr(elem);
            if apart != u32::MAX {
                v_nr = apart;
            }
        }
        if v_nr == u32::MAX {
            v_nr = self.add_def(&vec_name, pos, DefType::Vector);
            self.set_parent(v_nr, d_nr);
        }
        self.definitions[v_nr as usize].known_type = vec_tp;
        v_nr
    }
    /// The tuple a synthetic `__tuple<…>` record stands for — the box a lifetime-bearing
    /// tuple return is delivered in (loft#1349) — or `None` for any other definition.
    #[must_use]
    pub fn boxed_tuple(&self, d: u32) -> Option<Type> {
        let def = self.definitions.get(d as usize)?;
        let group = def.tuple_group()?;
        Some(Type::Tuple(
            group
                .field_indices
                .iter()
                .map(|&i| def.attributes[i as usize].typedef.clone())
                .collect(),
        ))
    }

    /// The stdlib `type` alias that declares exactly this narrow integer (`u8` for
    /// `integer limit(0, 255) size(1)`), read off the declarations themselves.
    #[must_use]
    pub fn integer_alias(&self, spec: &IntegerSpec) -> Option<&str> {
        self.integer_alias_any_source(spec, true)
    }

    /// The same lookup, optionally reaching the USER's own `type` aliases.
    ///
    /// A diagnostic has to name a type the reader can act on, and for a declared range that
    /// is the alias they wrote: `type Lim = integer limit(1000, 1100) size(1)` is `Lim`, not
    /// `integer(1000, 1100)` — which is true but is no spelling the parser reads, so a cure
    /// built from it (`as integer(1000, 1100)?`) cannot be typed back in.  Stdlib aliases are
    /// preferred, so `u8` keeps naming itself even where a program declares its own alias for
    /// the same range; a user alias is the fallback rather than the first answer (loft#1641).
    #[must_use]
    pub fn integer_alias_any_source(&self, spec: &IntegerSpec, std_only: bool) -> Option<&str> {
        // The RANGE and the WIDTH identify the type; `not_null` does not.  That flag is a
        // claim about the SLOT — a local declared `x: Lim` carries it, the `type Lim = …`
        // definition does not — so a whole-spec equality here never matched a user's own
        // alias, and the diagnostic fell back to `integer(1000, 1100)`, which is true and is
        // no spelling the parser reads (loft#1641).  The same flag caught `non_null_reads_null`
        // out the same day, from the other side (C127).
        // The alias's WIDTH is its `size(N)`, which the definition carries beside the range it
        // returns (`Definition::forced_size`); a use of the alias carries it in the spec.  Asked
        // of the spec alone, `type Lim = integer limit(1000, 1100) size(2)` never named a
        // `vector<Lim>` element (loft#1938).
        let matches_spec = |d: &Definition| {
            d.def_type == DefType::Type
                && matches!(d.returned.base(), Type::Integer(s)
                    if s.min == spec.min
                        && s.max == spec.max
                        && s.forced_size.map(NonZeroU8::get).or(d.forced_size)
                            == spec.forced_size.map(NonZeroU8::get))
        };
        self.definitions
            .iter()
            .find_map(|d| (d.source == STD_SOURCE && matches_spec(d)).then_some(d.name.as_str()))
            .or_else(|| {
                (!std_only)
                    .then(|| {
                        self.definitions
                            .iter()
                            .find_map(|d| matches_spec(d).then_some(d.name.as_str()))
                    })
                    .flatten()
            })
    }

    /// Does `tp` mention a type-variable placeholder anywhere — is it still a template's type
    /// rather than a type?
    #[must_use]
    pub fn mentions_type_var(&self, tp: &Type) -> bool {
        tp.any_node(&mut |t| match t.base() {
            Type::Reference(d, _) => {
                (*d as usize) < self.definitions.len()
                    && (self.is_type_var_placeholder(*d) || self.is_open_instance(*d))
            }
            Type::Enum(d, _, _) => self.is_open_instance(*d),
            _ => false,
        })
    }

    /// An OPEN instance (@PLN165 D5): an instance of a generic struct whose recorded
    /// arguments mention a type variable — `Box<T>` written inside a template.  It is a type
    /// only inside that template: never laid out, and a monomorph substitutes the concrete
    /// instance its bindings name ([`Data::open_instance_bindings`]).  A VARIANT of an open
    /// enum instance is one too (@PLN165 D8): its payload is typed by the same variable, and
    /// a monomorph reads the variant of that name in its own instance (@FR-G-Type).
    #[must_use]
    pub fn is_open_instance(&self, d_nr: u32) -> bool {
        let Some(d) = self.definitions.get(d_nr as usize) else {
            return false;
        };
        if d.def_type == DefType::EnumValue && d.instance_of == u32::MAX {
            return self
                .definitions
                .get(d.parent as usize)
                .is_some_and(|p| p.def_type == DefType::Enum)
                && self.is_open_instance(d.parent);
        }
        (d.instance_of != u32::MAX || self.is_tuple_def(d_nr))
            && d.instance_args.iter().any(|a| self.mentions_type_var(a))
    }

    /// The synthetic record of a tuple shape (`__tuple<…>`, [`Data::tuple_def`]) — told by
    /// its Tuple field group, never by its name.
    #[must_use]
    pub fn is_tuple_def(&self, d_nr: u32) -> bool {
        self.definitions.get(d_nr as usize).is_some_and(|d| {
            d.field_groups
                .iter()
                .any(|g| matches!(g.kind, LinkedFieldKind::Tuple))
        })
    }

    /// The open instances the template `g` names in its parameters, its return and its
    /// variables — an open tuple (loft#1868) written as a tuple type or held as its record, an
    /// open struct or enum instance (`A<T>`) — and, transitively, those named in their
    /// arguments (`Box<Inner<T>>` names `Inner<T>`, which must close first) and in their
    /// fields and variant payloads (`w.i` of a `Wrap<T>` is an `Inner<T>` the body reads
    /// though no signature names it).  A type variable's placeholder is shared between
    /// templates, so these, and only these, are what a binding of `g`'s variables closes
    /// (loft#2546).
    /// Is the open instance `d` a type template's SELF-REFERENCE — `B<T>` inside
    /// `enum B<T> { … vector<B<T>> }`, minted at `B`'s own variables — of a template other than
    /// `g`?  Its arguments mention the shared placeholder, so a binding of `g`'s variables
    /// would close it into a `B<integer>` nothing asked for, minted on pass 2 after layout
    /// (loft#2546).  `g`'s own self-reference, and one `g` names, are `g`'s to close.
    fn is_foreign_self_reference(&self, d: u32, g: u32) -> bool {
        let x = self.definitions[d as usize].instance_of;
        if x == u32::MAX || x == g || self.definitions.get(x as usize).is_none() {
            return false;
        }
        let mut found = false;
        let mut look = |t: &Type| {
            t.any_node(&mut |n| {
                if let Type::Reference(r, _) | Type::Enum(r, _, _) = n.base()
                    && *r == d
                {
                    found = true;
                }
                false
            });
        };
        for a in &self.definitions[x as usize].attributes {
            look(&a.typedef);
        }
        for v in self.children_of(x) {
            for a in &self.definitions[v as usize].attributes {
                look(&a.typedef);
            }
        }
        found
    }

    fn open_instances_named_by(&self, g: u32) -> Vec<u32> {
        let Some(def) = self.definitions.get(g as usize) else {
            return Vec::new();
        };
        let def_body = &self.bodies[g as usize];
        let vars = &def_body.variables;
        let mut types: Vec<Type> = def.attributes.iter().map(|a| a.typedef.clone()).collect();
        types.push(def.returned.clone());
        types.extend((0..vars.count()).map(|v| vars.tp(v).clone()));
        // A member read of a call's answer (`mix(7, y).1`) names its tuple in the body alone.
        def_body.code.walk(&mut |v| {
            if let Value::Block(b) = v
                && b.name == TV_FIELD
                && let Some(Value::Int(open)) = b.operators.first()
                && let Ok(open) = u32::try_from(*open)
            {
                types.push(Type::Reference(open, Deps::none()));
            }
        });
        let mut out: Vec<u32> = Vec::new();
        let mut walked = 0;
        loop {
            for tp in &types {
                tp.any_node(&mut |t| {
                    let d = match t.base() {
                        Type::Reference(r, _) | Type::Enum(r, _, _) => *r,
                        tuple @ Type::Tuple(_) => self.type_def_nr(tuple),
                        _ => u32::MAX,
                    };
                    if d != u32::MAX && self.is_open_instance(d) && !out.contains(&d) {
                        out.push(d);
                    }
                    false
                });
            }
            if walked == out.len() {
                return out;
            }
            types = Vec::new();
            for &d in &out[walked..] {
                let def = &self.definitions[d as usize];
                types.extend(def.instance_args.iter().cloned());
                for a in &def.attributes {
                    types.push(a.typedef.clone());
                    // An enum instance lists its variants; their payload fields are theirs.
                    if let Type::Enum(v, _, _) | Type::Reference(v, _) = a.typedef.base()
                        && *v != d
                        && matches!(self.def_type(*v), DefType::EnumValue)
                    {
                        types.extend(
                            self.definitions[*v as usize]
                                .attributes
                                .iter()
                                .map(|f| f.typedef.clone()),
                        );
                    }
                }
            }
            walked = out.len();
        }
    }

    /// The instance an OPEN instance `open` closes to at the arguments `args`: its template's
    /// instance, or — for an open TUPLE (loft#1868) — the tuple of those members, the record
    /// a concrete `vector<(integer, text)>` stores.
    pub fn close_instance(&mut self, lexer: &mut Lexer, open: u32, args: &[Type]) -> u32 {
        let template = self.definitions[open as usize].instance_of;
        if template == u32::MAX && self.is_tuple_def(open) {
            self.tuple_def(lexer, args)
        } else {
            self.instance_def(lexer, template, args)
        }
    }

    /// A generic FUNCTION's template (`DefType::Generic`): a caller makes its instances from
    /// its IR, so a header carries its body (@PLN249 B6).
    #[must_use]
    pub fn is_generic_template(&self, d_nr: u32) -> bool {
        self.definitions
            .get(d_nr as usize)
            .is_some_and(|d| d.def_type == DefType::Generic)
    }

    /// Does a caller copy `d`'s body (@PLN249 B6)?  A generic template's instances are made
    /// from it, and so is the store-text instance of a function with a `&text` parameter a
    /// caller hands a text field (`Parser::mint_store_text_instance`): a header carries such
    /// a body, as the parse left it.
    #[must_use]
    pub fn body_travels(&self, d_nr: u32) -> bool {
        self.is_generic_template(d_nr)
            || self.definitions.get(d_nr as usize).is_some_and(|d| {
                d.def_type == DefType::Function
                    && d.attributes.iter().any(|a| {
                        !a.hidden
                            && matches!(a.typedef.base(), Type::RefVar(inner)
                                if matches!(inner.base(), Type::Text(_)))
                    })
            })
    }

    /// May a caller in another file read `d`'s text again, as a version for a member of a linked
    /// group (`parser/group_versions.rs`)?  Such a version is the caller's, and calls what `d`
    /// calls.
    #[must_use]
    pub fn text_travels(&self, d_nr: u32) -> bool {
        self.definitions.get(d_nr as usize).is_some_and(|d| {
            d.def_type == DefType::Function && d.attributes.iter().any(Attribute::takes_member)
        })
    }

    /// Does a header carry `d`'s body: one a caller copies ([`Self::body_travels`]), or a lambda
    /// of a generic's instance?  A function value names that lambda, and the dispatcher that
    /// calls it is the link unit's, so the program that places the file writes a copy of its own.
    /// So too a default that may be a constant ([`Self::is_plain_default_fn`]), and the place a
    /// link answers (`Definition::is_link_place`).
    #[must_use]
    pub fn body_carried(&self, d_nr: u32) -> bool {
        self.body_travels(d_nr)
            || self.def(d_nr).synthetic == Some("lambda_instance")
            || self.is_plain_default_fn(d_nr)
            || self.def(d_nr).is_link_place()
    }

    /// Is `d` a field's or parameter's default lowered into a function that answers a number or
    /// an enum?  The program that places the file reads its body for the constant it may be
    /// ([`Self::constant_default`]), and never compiles it.
    #[must_use]
    pub fn is_plain_default_fn(&self, d_nr: u32) -> bool {
        self.definitions.get(d_nr as usize).is_some_and(|d| {
            d.def_type == DefType::Function
                && d.label().starts_with("n___dflt_")
                && matches!(d.returned.base(), Type::Integer(_) | Type::Enum(..))
                && d.attributes.iter().all(|a| a.hidden)
        })
    }

    /// The definition an instance's key (`i_<spelling>_<name>`) names: its template, looked up
    /// in the instance's OWN source, the template's library, where the instance is made.  The
    /// source being parsed need not import the name: a qualified call (`gl::wrap(7)`, @C98)
    /// instantiates a generic whose body calls another of its library's generics, and a lookup
    /// in the caller's scope found nothing there (loft#2952).  Falls back to the caller's scope
    /// (and the standard library) for an instance made outside its template's source.
    /// `u32::MAX` for a definition that is not an instance.
    #[must_use]
    pub fn instance_key_target(&self, d_nr: u32) -> u32 {
        let Some(def) = self.definitions.get(d_nr as usize) else {
            return u32::MAX;
        };
        let Some(key) = Self::split_key(&def.name).filter(|k| k.kind == KeyKind::Instance) else {
            return u32::MAX;
        };
        match self.def_names.get(key.rest, def.source) {
            Some(t) => t,
            // A default's own function is one the compiler made (`Self::made_nr`).
            None => match self.def_names.get(&made_key(key.rest, true), def.source) {
                Some(t) => t,
                None => self.def_nr(key.rest),
            },
        }
    }

    /// An instance of a generic FUNCTION bound to a type VARIABLE (`i_1U_n_hole`), minted while
    /// another template's body was parsed: `relay<U>` calling `hole(u)` binds `hole`'s `T` to
    /// `U`.  It is the function-side twin of [`Self::is_open_instance`] — a stand-in for its
    /// template that the template's own IR calls, never code: `(G-Mono)` specialises at
    /// CONCRETE argument types only, and each monomorph of the caller re-aims the call at the
    /// instance its binding names (`instantiate_nested_generics`).  So neither backend
    /// generates it (@FR-G-Mono): its body formats, sizes and lays out a type
    /// variable, which `--native` refused with an internal error.
    ///
    /// Asked of the instance KEY (`D-Key`) and the parameters together.  A non-instance
    /// function whose parameter names a type variable is no placeholder — an interface's
    /// method stub (`OpLt(self: Self, …)`) is emitted on purpose — so the answer is `false`
    /// for every definition this does not positively recognise, and a `false` only keeps a
    /// function the backends generated already.
    #[must_use]
    pub fn is_placeholder_instance(&self, d_nr: u32) -> bool {
        let Some(d) = self.definitions.get(d_nr as usize) else {
            return false;
        };
        d.def_type == DefType::Function
            && d.is_instance()
            && d.attributes
                .iter()
                .any(|a| self.mentions_type_var(&a.typedef))
    }

    /// A definition that is only a TEMPLATE's part and so never laid out (@PLN165 D8): a
    /// variant of a generic enum, whose payload is typed by the template's variables — each
    /// instance has variants of its own.
    #[must_use]
    pub fn is_template_part(&self, d_nr: u32) -> bool {
        let Some(d) = self.definitions.get(d_nr as usize) else {
            return false;
        };
        d.def_type == DefType::EnumValue
            && (d.parent as usize) < self.definitions.len()
            && self.definitions[d.parent as usize].def_type == DefType::TypeTemplate
    }

    /// Does `tp` mention the definition `d` — directly, or through an open instance's
    /// arguments?  `Box<T>` is `Reference(Box<T>)`: its `T` lives in the instance's recorded
    /// arguments, where [`Type::contains_def`]'s structural walk does not look, so a question
    /// about a type VARIABLE asks this.
    #[must_use]
    pub fn type_mentions(&self, tp: &Type, d: u32) -> bool {
        tp.contains_def(d)
            || self
                .element_holder_of(d)
                .is_some_and(|holder| tp.contains_def(holder))
            || tp.any_node(&mut |t| {
                matches!(t.base(), Type::Reference(r, _) | Type::Enum(r, _, _)
                    if self.is_open_instance(*r)
                    && self.definitions[*r as usize]
                        .instance_args
                        .iter()
                        .any(|a| self.type_mentions(a, d)))
            })
    }

    /// Every type-variable placeholder `tp` mentions, in first-seen order — through open
    /// instances' arguments as [`Data::type_mentions`] reads them.
    pub fn placeholders_in(&self, tp: &Type, out: &mut Vec<u32>) {
        let mut found: Vec<u32> = Vec::new();
        tp.any_node(&mut |t| {
            if let Type::Reference(r, _) | Type::Enum(r, _, _) = t.base()
                && (*r as usize) < self.definitions.len()
                && (self.is_type_var_placeholder(*r) || self.is_open_instance(*r))
            {
                found.push(*r);
            }
            false
        });
        for r in found {
            let r = self.element_holder_var(r).unwrap_or(r);
            if self.is_type_var_placeholder(r) {
                if !out.contains(&r) {
                    out.push(r);
                }
            } else {
                for a in &self.definitions[r as usize].instance_args {
                    self.placeholders_in(a, out);
                }
            }
        }
    }

    /// The `(open instance ↦ concrete instance)` pairs a monomorph with `bindings` adds to
    /// its substitution (@PLN165 D5): every open instance whose arguments mention a bound
    /// variable, in creation order so a nested one (`Box<Box<T>>`) finds its inner argument
    /// already paired.  `substitute_all` replaces `Reference(holder)` wherever it sits, so the
    /// signature, the variable table and the body's types reach the concrete instance by the
    /// substitution the variable itself takes — `[T ↦ integer]` over `Box<T>` is
    /// `Box<integer>`, `instance_def` of the substituted arguments.  One whose arguments still
    /// mention a variable afterwards (a template instantiated at another's variable) pairs
    /// with the open instance of those arguments.
    pub fn open_instance_bindings(
        &mut self,
        lexer: &mut Lexer,
        bindings: &[(u32, Type)],
        template: u32,
    ) -> Vec<(u32, Type)> {
        let mut pairs: Vec<(u32, Type)> = Vec::new();
        // A type variable's placeholder is shared between templates: another template's
        // `(T?, integer)`, or its own self-reference `B<T>` (`enum B<T> { … vector<B<T>> }`),
        // mentions this one's `T` too and would close as well — minting tuples, the
        // `__nullable<S>` a member `S?` stores as, and `B<integer>` that nothing asked for, on
        // pass 2 after layout (the last panicked as "Adding a value to a non enum type",
        // loft#2546).  Only the open instances this template's own types name are closed.
        let own = self.open_instances_named_by(template);
        for d in 0..self.definitions() {
            if (!own.contains(&d)
                && (self.is_tuple_def(d) || self.is_foreign_self_reference(d, template)))
                || !self.is_open_instance(d)
                || !bindings.iter().any(|(h, _)| {
                    self.definitions[d as usize]
                        .instance_args
                        .iter()
                        .any(|a| self.type_mentions(a, *h))
                })
            {
                continue;
            }
            let all: Vec<(u32, Type)> = bindings.iter().chain(pairs.iter()).cloned().collect();
            let args: Vec<Type> = self.definitions[d as usize]
                .instance_args
                .clone()
                .into_iter()
                .map(|a| a.substitute_all(&all))
                .collect();
            let bound = self.close_instance(lexer, d, &args);
            if bound != u32::MAX && bound != d {
                pairs.push((d, Type::Reference(bound, Deps::none())));
            }
        }
        pairs
    }

    /// @C98 — can `into` name what `lib` declares as `name` UNQUALIFIED?  Only through a
    /// glob or a by-name import of `lib`, directly or through a chain of `pub use`s; a bare
    /// `use lib;` binds the qualifier alone.  Asked of the imports applied so far.
    #[must_use]
    pub fn source_sees(&self, into: u16, lib: u16, name: &str) -> bool {
        let names = |a: &AppliedImport| a.name.as_ref().is_none_or(|(n, _)| n == name);
        let mut reach: Vec<u16> = self
            .applied
            .iter()
            .filter(|a| a.into_source == into && names(a))
            .map(|a| a.lib_source)
            .collect();
        let mut i = 0;
        while i < reach.len() {
            if reach[i] == lib {
                return true;
            }
            let x = reach[i];
            for a in &self.applied {
                if a.into_source == x && a.public && names(a) && !reach.contains(&a.lib_source) {
                    reach.push(a.lib_source);
                }
            }
            i += 1;
        }
        false
    }

    /// Give up a definition's flat NAME in `source`, so a declaration may take it
    /// (`Parser::release_unseen_stub`).  The definition stays — whatever refers to it does
    /// so by NUMBER — and only the `(name, source)` key is released.
    ///
    /// ⚠ `rebuild_indices` reconstructs `def_names` from the definitions, so a rollback
    /// after this restores the key; the declaration that took it is rolled back with it,
    /// which is the state they were both in before.
    pub(crate) fn release_def_name(&mut self, name: &str, source: u16) {
        let _ = self.def_names.remove(name, source);
    }

    /// A generic type-variable placeholder: the attribute-less, self-referential
    /// `Struct` the parser registers for a `<T>` type parameter (e.g. stdlib
    /// `min_of<T>`) so the template body's types resolve.  It has store size 0 and
    /// is an INTERNAL construct, minted under a name no source can write (`T#1`), so a
    /// spelling never resolves to it outside its header (@FR-G-Gen-Scope).
    #[must_use]
    pub fn is_type_var_placeholder(&self, d_nr: u32) -> bool {
        let d = &self.definitions[d_nr as usize];
        d.def_type == DefType::Struct
            && d.attributes.is_empty()
            && matches!(&d.returned, Type::Reference(r, _) if *r == d_nr)
    }

    /// Single home for resolving whether a `vector<S>` struct element uses the
    /// synthetic `__nullable<S>` enum, returning its def.
    /// Both the parse-time chokepoint (`e2_nullable_elem`) and the deferred forward-ref
    /// resolver (`typedef::copy_unknown_fields`) call this so `vector<S>` resolves to the
    /// same element type whether `S` is defined before or after its use.  Returns the
    /// synthetic `__nullable<S>` enum def for an eligible element (a non-stdlib,
    /// non-synthetic struct); `None` leaves the element dense.
    /// Enforces the storage half of @FR-N-Dense: a `vector<S>` element is stored dense and non-null, and
    /// only `vector<S?>` gets the tagged `__nullable<S>` that can hold absence (@FR-L-Null-Tag).
    pub(crate) fn nullable_vector_elem(&mut self, lexer: &mut Lexer, struct_d: u32) -> Option<u32> {
        // A generic instance is registered under source 0 whatever its template's source, so its
        // origin is its TEMPLATE's: read as the stdlib's, `vector<Idx<Tag>?>` stayed dense and a
        // stored null read back as a present record (`@FR-N-Shape`).  `LOFT_NO_INSTANCE_ELEM_ORIGIN=1`
        // reads the instance's own source again.
        let def = self.def(struct_d);
        let origin = if def.instance_of != u32::MAX
            && !crate::env_once!(std::env::var_os("LOFT_NO_INSTANCE_ELEM_ORIGIN").is_some())
        {
            self.def(def.instance_of).source
        } else {
            def.source
        };
        if !self.synth_nullable_target(struct_d) || origin == STD_SOURCE {
            return None;
        }
        Some(self.nullable_enum_for(lexer, struct_d))
    }

    /// May a synthetic `__nullable<S>` be minted for definition `struct_d`?
    ///
    /// Call this before [`Self::nullable_enum_for`] from anywhere that decides a nullable
    /// gets the ENUM representation rather than staying an `Optional`. It answers the part
    /// of that question every caller shares; a caller with a narrower rule (the vector-element
    /// path also excludes the stdlib) adds its own condition on top.
    ///
    /// A type VARIABLE is the case worth naming. A template's `T` is a `DefType::Struct` from
    /// user source with no attributes, so it satisfies every other condition here and reads as
    /// a perfectly ordinary struct — but it is a placeholder, and which representation `τ?`
    /// wants is a function of `τ`. Minting for it produced `__nullable<T>` with a payload of
    /// no fields, and a `-> (T?, integer)` was then refused with *"field 'payload' has no
    /// position"* on both backends. Leaving it an `Optional` is what lets substitution answer
    /// it per monomorph, which is what a bare `-> T?` already did.
    pub(crate) fn synth_nullable_target(&self, struct_d: u32) -> bool {
        struct_d != u32::MAX
            && matches!(self.def_type(struct_d), DefType::Struct)
            && self.def(struct_d).synthetic.is_none()
            && !self.is_type_var_placeholder(struct_d)
    }

    /// The element type a written `vector<τ?>` has for `elem` = `τ`.
    pub(crate) fn nullable_element(&mut self, lexer: &mut Lexer, elem: Type) -> Type {
        if self.source == STD_SOURCE {
            return elem;
        }
        // Forward-ref `S?`: S is not laid out yet (still `Unknown`), so synth
        // `__nullable<S>` eagerly here — its `Some` payload is `Reference(S)`,
        // which resolves once S is known.  This carries the `?` opt-in through
        // the forward reference, so the deferred resolver (`copy_unknown_fields`)
        // only ever sees a DENSE `vector<S>` as a bare `Unknown` and resolves it
        // dense.  Without this, a forward-ref `vector<S?>` would lose its `?` and
        // resolve dense (silent loss of nullability).  Stdlib elements stay dense
        // (their `#rust` bodies use the dense ABI), matching `nullable_vector_elem`.
        if let Type::Unknown(was) = &elem
            && *was != 0
            && self.def(*was).source != STD_SOURCE
        {
            let syn = self.nullable_enum_for(lexer, *was);
            return Type::Enum(syn, true, Deps::none());
        }
        let Type::Reference(struct_d, elem_deps) = &elem else {
            // @PLN25 — a SCALAR nullable element (`vector<integer?>`, `vector<float?>`,
            // `vector<text?>`, …) has no `__nullable<S>` synth (that's for a struct /
            // enum ref); it rides the `Optional(τ)` marker instead, which shares the
            // base scalar's dense inline storage + typed-sentinel null (element_size /
            // element_align / type_elm all peel `Optional`). Wrapping here makes the
            // element type nullable, so the index store-check allows `v[i] = null` and
            // the read `v[i]` types as `τ?`. GATED on `pln25_optional_enabled` (unlike
            // the struct `__nullable<S>` synth, which is the default-on vectors-half):
            // gate-OFF a scalar `vector<τ?>` stays `== vector<τ>` (byte-identical),
            // which is behaviourally fine there since a bare scalar vector is still
            // nullable pre-DN1; the `?`↔non-null distinction only bites under DN1.
            if crate::keys::pln25_optional_enabled()
                && matches!(
                    elem,
                    Type::Integer(_)
                        | Type::Float
                        | Type::Single
                        | Type::Boolean
                        | Type::Character
                        | Type::Text(_)
                )
            {
                return Type::optional(elem);
            }
            // An ENUM element rides the `Optional` marker for the
            // same reason a scalar does: absence already has a bit pattern in the bytes the
            // slot occupies, so it needs no `__nullable<…>` tag and no extra storage — only
            // for the TYPE to keep saying it may be absent.  Both enum kinds qualify, and
            // each has its own reserved value: a STRUCT-enum slot is a four-byte record
            // pointer whose in-band absent value is `0`, and a VALUE enum is one byte whose
            // variants are numbered from 1 precisely because `0` and `255` are spent
            // (`OpConvBoolFromEnum` reads `@v1 != 255 && @v1 != 0`).  `@FR-L-Null` covers
            // every type that reserves a null value, and both do.
            //
            // Without the marker the `?` is lost AT THE DECLARATION: the element types as a
            // bare `Shape` / `Color`, so the store refuses `null` while naming
            // `vector<Color>` — a type the author did not write — and a loop binding over it
            // cannot be asked `e == null` at all, because the type no longer admits the
            // question.
            if crate::keys::pln25_optional_enabled() && matches!(elem, Type::Enum(_, _, _)) {
                return Type::optional(elem);
            }
            return elem;
        };
        let struct_d = *struct_d;
        let pointer_marker = elem_deps.is_pointer_marker();
        // `@FR-G-Mono` — how a `T?` element is stored is a function of what `T` is bound to, so
        // a template names it by a holder of its own that each instance binds beside `T`.
        if self.is_type_var_placeholder(struct_d) {
            return Type::Reference(self.element_holder(struct_d), Deps::none());
        }
        // `@C182`, `@FR-L-OutOfLine` — the element of a struct on a size cycle is a link word,
        // `0` when absent (`Data::element_is_link_word`: the vector is an `array`),
        // so it rides the `Optional` marker as an enum element does: absence has its own bit
        // pattern and needs no `__nullable<τ>` tag.
        if !pointer_marker && self.element_is_link_word(struct_d) {
            return Type::optional(elem);
        }
        // The eligibility (non-stdlib, non-synthetic struct) and the synth-enum
        // lookup live in ONE home — `Data::nullable_vector_elem` — shared with the
        // deferred forward-ref resolver (`copy_unknown_fields`), so a `vector<S>`
        // element resolves identically whether `S` was known here or only later.
        // (A STDLIB struct stays DENSE even inside a consumer's collection — its
        // `#rust` bodies write the dense ABI — which the helper's struct-source check
        // enforces.)
        match self.nullable_vector_elem(lexer, struct_d) {
            Some(syn) => Type::Enum(syn, true, Deps::none()),
            None => elem,
        }
    }

    /// The holder an element of `vector<T?>` is written with ([`Self::element_holder_of`]),
    /// minted where there is none.  Its name spells `T?`, so a message shows the type the
    /// author wrote.  A holder answers itself (`@FR-N-Idem`).
    fn element_holder(&mut self, tv: u32) -> u32 {
        if self.element_holder_var(tv).is_some() {
            return tv;
        }
        if let Some(holder) = self.element_holder_of(tv) {
            return holder;
        }
        let name = self.def(tv).name().to_string();
        let name = match name.split_once('#') {
            Some((spelling, nr)) => format!("{spelling}?#{nr}"),
            None => format!("{name}?#0"),
        };
        let pos = self.def(tv).position;
        let holder = self.add_def(&name, &pos, DefType::Struct);
        self.set_returned(holder, Type::Reference(holder, Deps::none()));
        self.set_parent(holder, tv);
        holder
    }

    /// `@FR-G-Mono`, `@FR-L-Null-Tag` — what the `T?` elements of a template are stored as where
    /// its variables are bound to `bindings`: the element a written `vector<τ?>` has.
    pub(crate) fn element_bindings(
        &mut self,
        lexer: &mut Lexer,
        bindings: &[(u32, Type)],
    ) -> Vec<(u32, Type)> {
        let held: Vec<(u32, Type)> = bindings
            .iter()
            .filter_map(|(tv, bound)| Some((self.element_holder_of(*tv)?, bound.clone())))
            .filter(|(holder, _)| !bindings.iter().any(|(tv, _)| tv == holder))
            .collect();
        let mut pairs: Vec<(u32, Type)> = held
            .into_iter()
            .map(|(holder, bound)| (holder, self.element_binding(lexer, bound)))
            .collect();
        // `@FR-L-Null-Tag` — a variable bound to `S?` is `S?` wherever a value of it stands, and
        // tagged where a list holds it.
        for (_, bound) in bindings {
            let Type::Optional(inner) = bound else {
                continue;
            };
            let Type::Reference(payload, _) = inner.as_ref() else {
                continue;
            };
            let payload = *payload;
            if self.is_type_var_placeholder(payload) {
                // Two templates may share a variable, whose holder is then bound here as well.
                if let Some(holder) = self.element_holder_of(payload)
                    && !pairs
                        .iter()
                        .any(|(h, rule)| *h == holder && rule.is_stored_element_rule())
                {
                    pairs.push((holder, Type::stored_element_rule(payload, true)));
                }
                continue;
            }
            if self.def_type(payload) != DefType::Struct {
                continue;
            }
            let stored = self.element_binding(lexer, bound.clone());
            if let Type::Enum(wrapper, true, _) = stored
                && self.is_nullable_wrapper(&stored)
                && !bindings.iter().chain(&pairs).any(|(h, _)| *h == wrapper)
            {
                pairs.push((wrapper, Type::stored_element_rule(payload, false)));
            }
        }
        pairs
    }

    /// The element of `vector<T?>` where `T` is `bound` ([`Self::element_bindings`]).
    pub(crate) fn element_binding(&mut self, lexer: &mut Lexer, bound: Type) -> Type {
        if self.is_nullable_wrapper(&bound) {
            return bound;
        }
        let element = self.nullable_element(lexer, bound.base().clone());
        // A written `vector<…>?` carries its `?` from its own spelling.  A tuple's says
        // what no declaration can (`Parser::undeclarable_part`).
        let untagged = match element.base() {
            Type::Vector(..) | Type::Tuple(_) => true,
            Type::Reference(d, _) => self.is_tuple_def(*d),
            _ => false,
        };
        if untagged {
            Type::optional(element)
        } else {
            element
        }
    }

    /// The holder of `T?` as a vector ELEMENT: the type variable an element of `vector<T?>` is
    /// written with inside a template (`Data::element_holder`), a child of `T`'s own.  How a
    /// `τ?` element is stored is a function of `τ` (`@FR-L-Null-Tag`: a record's is tagged), so it
    /// binds beside `T` (`Data::element_bindings`), as an associated type does.
    #[must_use]
    pub fn element_holder_of(&self, tv: u32) -> Option<u32> {
        self.children_of(tv)
            .find(|c| self.is_type_var_placeholder(*c))
    }

    /// The type variable `d` is the element holder of ([`Self::element_holder_of`]).
    #[must_use]
    pub fn element_holder_var(&self, d: u32) -> Option<u32> {
        if d as usize >= self.definitions.len() || !self.is_type_var_placeholder(d) {
            return None;
        }
        let parent = self.def(d).parent;
        ((parent as usize) < self.definitions.len() && self.is_type_var_placeholder(parent))
            .then_some(parent)
    }
}
