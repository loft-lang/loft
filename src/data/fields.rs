// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, the attributes of a definition

//! The attributes of a struct, variant or function: reading and setting them, which are stored
//! out of line or as a reference, which types hold themselves, and what an absent one defaults to.

use super::{Attribute, Data, DefType, Deps, KeyKind, Type, Value, holds_bare_function, made_key};
use std::collections::HashSet;

impl Data {
    #[must_use]
    pub fn attributes(&self, d_nr: u32) -> usize {
        self.def(d_nr).attributes.len()
    }

    /// Is attribute `a_nr` of the enum `d_nr` one of its VARIANTS?
    ///
    /// An enum's attribute list holds its variants (typed `Type::Enum`, plain or
    /// struct-enum) and, after them, the dispatcher of each method whose receiver is the enum
    /// (a `Type::Routine`, `definitions.rs`).  Every site that turns a name into a variant —
    /// the storage list, the native registration, a bare or qualified variant, a parsed
    /// literal — asks this, so a method can never become a value (loft#2100).
    #[must_use]
    pub fn is_variant(&self, d_nr: u32, a_nr: usize) -> bool {
        self.def(d_nr)
            .attributes
            .get(a_nr)
            .is_some_and(|a| matches!(a.typedef.base(), Type::Enum(..)))
    }

    /// The attribute number of the VARIANT `name` of enum `d_nr` ([`Self::is_variant`]).
    #[must_use]
    pub fn variant_attr(&self, d_nr: u32, name: &str) -> Option<usize> {
        self.def(d_nr)
            .attr_names
            .get(name)
            .copied()
            .filter(|a| self.is_variant(d_nr, *a))
    }

    #[must_use]
    pub fn attr(&self, d_nr: u32, name: &str) -> usize {
        if let Some(nr) = self.def(d_nr).attr_names.get(name) {
            *nr
        } else {
            usize::MAX
        }
    }

    /// loft#874 — note a key field that its element type does not have, for
    /// [`Self::take_unknown_key_fields`] to report once a lexer is in reach.
    pub(crate) fn record_unknown_key_field(&mut self, decl: (u32, usize), on_d: u32, name: &str) {
        let entry = (decl.0, decl.1, on_d, name.to_string());
        if !self.unknown_key_fields.contains(&entry) {
            self.unknown_key_fields.push(entry);
        }
    }

    /// Drain the deferred unknown-key-field notes.  Draining rather than reading
    /// because `fill_all` runs once per parsed file and a note must be reported
    /// exactly once, however many later files re-enter the layout.
    pub(crate) fn take_unknown_key_fields(&mut self) -> Vec<(u32, usize, u32, String)> {
        std::mem::take(&mut self.unknown_key_fields)
    }

    /// The attribute names of `d_nr`, for a did-you-mean over a field name.
    #[must_use]
    pub(crate) fn attr_names_of(&self, d_nr: u32) -> Vec<&str> {
        self.def(d_nr)
            .attributes
            .iter()
            .filter(|a| !a.name.starts_with("__") && !a.name.starts_with('#'))
            .map(|a| a.name.as_str())
            .collect()
    }

    #[must_use]
    pub fn attr_name(&self, d_nr: u32, a_nr: usize) -> String {
        if a_nr == usize::MAX {
            "Undefined".to_string()
        } else {
            self.def(d_nr).attributes[a_nr].name.clone()
        }
    }

    /// `@FR-B-Name` — parameter `a_nr`'s label ([`Attribute::label`]): what a test of a
    /// compiler prefix reads, empty for a parameter the program named.
    #[must_use]
    pub fn attr_label(&self, d_nr: u32, a_nr: usize) -> &str {
        if a_nr == usize::MAX {
            ""
        } else {
            self.def(d_nr).attributes[a_nr].label()
        }
    }

    #[must_use]
    pub fn attr_type(&self, d_nr: u32, a_nr: usize) -> Type {
        if a_nr == usize::MAX {
            self.def(d_nr).returned.clone()
        } else {
            self.def(d_nr).attributes[a_nr].typedef.clone()
        }
    }

    /// The type a READ of a stored `reference<E>` field answers: for a struct-enum `E`, a
    /// value of `E` itself, `Enum(E, true)`, which is how every other `E` record is typed.
    /// The field keeps its `Reference` former (the pointer layout and its `OpGetDbRef` /
    /// `OpSetDbRef` arms key on it); only what the read hands on changes, so `==`, `&a == &b`
    /// (`@FR-E-Eq`) and a parameter of `E` see one type.  A struct's record is already typed
    /// `Reference(S)`, so nothing changes for it.  The deps, the pointer marker included,
    /// carry over unchanged.
    #[must_use]
    pub fn stored_ref_read(&self, t: Type) -> Type {
        match t {
            Type::Reference(e, deps)
                if deps.is_pointer_marker()
                    && (e as usize) < self.definitions.len()
                    && matches!(self.def(e).returned.base(), Type::Enum(_, true, _)) =>
            {
                Type::Enum(e, true, deps)
            }
            Type::Optional(inner) => Type::Optional(Box::new(self.stored_ref_read(*inner))),
            other => other,
        }
    }

    /// The type an ASSIGNMENT to a stored `reference<E>` field is written as: the inverse of
    /// [`Data::stored_ref_read`].  A read of the field answers `E` for a struct-enum, but the
    /// place a write fills is the pointer, so its target is `Reference(E)` again — the type
    /// the `OpSetDbRef` arm keys on (`@FR-B-Ref-StoredRef`).  The caller has already read the
    /// place as a stored reference (`OpGetDbRef`), so the deps are not asked for the pointer
    /// marker: a read hands on the deps of the record it reads through, not the field's.
    #[must_use]
    pub fn stored_ref_place(&self, t: Type) -> Type {
        match t {
            Type::Enum(e, true, deps)
                if (e as usize) < self.definitions.len()
                    && matches!(self.def(e).returned.base(), Type::Enum(_, true, _)) =>
            {
                Type::Reference(e, deps)
            }
            Type::Optional(inner) => Type::Optional(Box::new(self.stored_ref_place(*inner))),
            other => other,
        }
    }

    /// Is this definition one the AUTHOR wrote, rather than one loft generated for them?
    ///
    /// The generated ones carry a leading `__` — `__tuple<integer,Node>`, `__nullable<S>`,
    /// `__fn_ref` — and that prefix is the discriminator the tree already uses; `Self` is the
    /// receiver alias, which is a spelling rather than a declaration.
    ///
    /// Reach for this wherever a DIAGNOSTIC is about to name a type.  A generated def lies on
    /// the same graphs its host does, so a report walking one finds both, and the second
    /// message names something the author cannot find in their source and cannot write a cure
    /// in terms of — *"use reference<__tuple<integer,Node>>"*.
    #[must_use]
    pub fn def_is_authored(&self, d_nr: u32) -> bool {
        let name = &self.def(d_nr).name;
        !name.starts_with("__") && name != "Self"
    }

    /// Which struct definitions does a FIELD of this type embed INLINE — in the host
    /// record's own bytes?
    ///
    /// The ONE enumeration of the routes a field reaches a record's bytes through, and
    /// the question [`has_value_cycle`](Self::has_value_cycle) asks of every field.  A
    /// route that is inline continues a size cycle; a route that is store-backed or a
    /// pointer ends it, which is why `kids: vector<Node>` is the idiomatic tree and
    /// `next: reference<Node>` the idiomatic list.
    ///
    /// The rules already name the set: @FR-L-Null-Tag lists the INLINE positions as *"a
    /// `vector`/keyed element, an embedded field, a tuple member"*, and @FR-L-Null-Which
    /// makes the `u16::MAX` share marker the thing that tells an embedded field from a
    /// pointer — citing this walk by name for reading the same bit.  A vector or keyed
    /// element is inline in the ELEMENT record, which is a store of its own, so it ends
    /// the HOST's cycle; the other two continue it.
    ///
    /// Exhaustive on purpose, like [`Type::for_each_child`]: a new type former must force
    /// a decision here.  A former this match does not follow costs a diagnostic that
    /// never fires — and what stands behind that diagnostic is a type of infinite size,
    /// so the failure is not a missing warning but a layout the record builder cannot
    /// complete.  Every route below except `Reference` was measured MISSING, each with
    /// its own symptom, and they are one omission and not four.
    fn inline_field_defs(tp: &Type, out: &mut Vec<u32>) {
        // `Row?` on an embedded field is the tagged `__nullable<Row>`, which holds its payload
        // INLINE (@FR-L-Null-Tag), so the `?` changes nothing about whether the edge continues
        // and is peeled ONCE here rather than answered again in every arm — @FR-N-Shape's own
        // cure.  It arrives as the `Optional` WRAPPER because the rewrite to the synthetic enum
        // runs after the cycle report (`typedef.rs` `synth_nullable_struct_fields`), and that
        // wrapper is exactly what hid a linked list's own terminator spelling from this walk.
        // `reference<Row>?` peels to a MARKED `Reference` and correctly does not continue —
        // @FR-L-Null gives the pointer's own bytes to absence.
        match tp.base() {
            // An EMBEDDED struct field (`item: Row`) is the host's own bytes.  A
            // `reference<Row>` field carries the `u16::MAX` share marker (#328) and is a
            // 12-byte pointer instead — it cannot close a size cycle, and skipping it is
            // exactly what makes `reference<Self>` legal.
            //
            // The FIELD's own deps are what says "reference", not anything about the child
            // type: `def_referenced` records that a struct has been CONSTRUCTED somewhere
            // (`build_object_ops` and the object literals set it), so gating on that
            // silenced the report for every cyclic struct a program actually uses — the
            // only ones anybody writes.
            Type::Reference(d, deps) if !deps.is_pointer_marker() => out.push(*d),
            // A `Rewritten` wrapper records how a value is BUILT, never where it lives, so
            // the edge is whatever it wraps.
            Type::Rewritten(inner) => Self::inline_field_defs(inner, out),
            // A tuple is its members' bytes (`formal/tuples.md` T-Absent), so a member
            // embeds exactly as a field does.
            Type::Tuple(ts) => ts.iter().for_each(|t| Self::inline_field_defs(t, out)),
            // Store-backed: the field is a handle and the elements live in a store of
            // their own, so the graph is finite however deep it returns to itself.
            Type::Vector(..)
            | Type::Hash(..)
            | Type::Sorted(..)
            | Type::Index(..)
            | Type::Radix(..)
            | Type::Trie(..)
            // A marked `Reference` — the pointer arm's complement, spelled out so the
            // guard above cannot be read as an oversight.
            | Type::Reference(..)
            // Removed by the `base()` above; here so the match stays exhaustive over `Type`
            // and a reader is not left wondering which arm takes a `τ?`.
            | Type::Optional(..)
            // A fn-ref is a `(d_nr, closure)` pair whose closure is a record of its own;
            // `RefVar` and `Iterator` name storage the host does not contain.
            | Type::Function(..)
            | Type::RefVar(..)
            | Type::Iterator(..)
            | Type::Routine(..)
            // Scalars and `text` carry no definition to return to.
            | Type::Unknown(_)
            | Type::Null
            | Type::Void
            | Type::Never
            | Type::Integer(_)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Text(_)
            | Type::Keys => {}
            // An enum FIELD stores its variant inline, so a payload that returns to the
            // host closes a cycle the same way an embedded struct does.  The walk descends
            // into the enum's VARIANTS, which are its children rather than its attributes
            // — a value enum has no payload at all and simply yields no edge.
            Type::Enum(d, _, _) => out.push(*d),
        }
    }

    /// `@FR-L-OutOfLine`, @C159 — is field `a_nr` of `d_nr` laid out OUT OF LINE: a record number in
    /// the host's store (`Parts::ChildRec`) rather than the value's own bytes?
    ///
    /// Exactly the fields that would make their host contain itself: an embedded struct or a
    /// struct-enum field whose type reaches the host again through inline edges.  Inline
    /// layout is impossible there, so the compiler knows without being told.  Every field on a
    /// size cycle answers yes, which is what leaves no cycle behind
    /// ([`has_value_cycle`](Self::has_value_cycle) skips these edges).  A cycle through a
    /// TUPLE member answers no and keeps its refusal: a member has no field to hold the number.
    ///
    /// C18 step 5 widens it to every NULLABLE embedded field whose record lies on a size cycle,
    /// wherever it sits (`h.head: L?` in a holder that is on no cycle): one place shape per type,
    /// so a `&L?` place — a link, a `&` parameter, a place return and a function value of one —
    /// is a child slot whatever field it names, and a whole write or `null` through it lands
    /// (@PLN236 P2-D7).  A non-null field stays in line: it has no absence for a place to write.
    /// `LOFT_NO_HOLDER_OUT_OF_LINE=1` keeps only the fields that close a cycle.
    #[must_use]
    pub fn field_is_out_of_line(&self, d_nr: u32, a_nr: usize) -> bool {
        if self.field_closes_cycle(d_nr, a_nr) {
            return true;
        }
        // `@FR-H-Removed` — the payload of a `__nullable<τ>` whose `τ` a stored reference names
        // is a record of its own ([`Self::payload_has_home`]).
        if a_nr != usize::MAX
            && let attr = &self.def(d_nr).attributes[a_nr]
            && attr.name == "payload"
            && self.is_nullable_wrapper_variant(d_nr)
            && let Type::Reference(t, _) = attr.typedef.base()
        {
            return self.payload_has_home(*t);
        }
        if a_nr == usize::MAX
            || !crate::keys::out_of_line_enabled()
            || crate::env_once!(std::env::var_os("LOFT_NO_HOLDER_OUT_OF_LINE").is_some())
        {
            return false;
        }
        let attr = &self.def(d_nr).attributes[a_nr];
        if attr.constant {
            return false;
        }
        if !matches!(attr.typedef, Type::Optional(_)) {
            return false;
        }
        let target = match attr.typedef.base() {
            Type::Reference(t, deps) if !deps.is_pointer_marker() => *t,
            Type::Enum(t, true, _) => *t,
            _ => return false,
        };
        !self.def(target).name.starts_with("__") && self.on_size_cycle(target)
    }

    /// `@FR-H-Removed`, `@C145` — record the struct each stored `reference<T>` field names:
    /// a field the program declares, outside a closure's capture record, naming a record it
    /// declares (the filter `Stores::finish` links by).  Run over every definition, so the
    /// answer does not depend on where the reference is declared (`@FR-F-Order`).
    pub fn note_stored_ref_targets(&mut self) {
        let mut targets: HashSet<u32> = self.given_ref_targets.iter().copied().collect();
        for d in 0..self.definitions() {
            if !matches!(self.def_type(d), DefType::Struct | DefType::EnumValue)
                || self.def(d).label().starts_with("__closure_")
            {
                continue;
            }
            for at in self.def(d).attributes() {
                if let Type::Reference(t, deps) = at.typedef.base()
                    && !deps.is_empty()
                    && self.def_type(*t) == DefType::Struct
                    && !self.def(*t).name.starts_with("__")
                {
                    targets.insert(*t);
                }
            }
        }
        self.stored_ref_targets = targets;
    }

    /// `@FR-H-Removed`, `@C145` — does a `τ?` slot of struct `struct_d` hold `τ` in a record
    /// of its own (the `payload` of its `__nullable<τ>` out of line)?  Where a stored
    /// reference can name a `τ`: a `null` written to the slot through any channel releases
    /// what the payload owns, which then removes that record, so the reference reads null
    /// and a later fill is a new record.  Held in line, the slot's bytes stay and the
    /// reference read a value the program never built.  A `τ` on a size cycle answers no: its
    /// `τ?` field already links its tagged record out of line (`@C182`), which is the record a
    /// reference names and the null of the field frees.  `LOFT_NO_PAYLOAD_HOME=1` keeps the
    /// payload in line: the bisect step.
    /// Whether the `__nullable<τ>` whose database row is `kt` keeps its payload in a record of
    /// its own ([`Self::payload_has_home`]): a null written into such a slot frees the
    /// payload's record, which every view of the payload names.
    #[must_use]
    pub fn nullable_row_payload_homed(&self, kt: u16) -> bool {
        (0..self.definitions())
            .find(|&d| {
                self.def(d).known_type() == kt && self.def(d).name.starts_with("__nullable<")
            })
            .and_then(|syn| self.nullable_payload_struct(syn))
            .is_some_and(|struct_d| self.payload_has_home(struct_d))
    }

    #[must_use]
    pub fn payload_has_home(&self, struct_d: u32) -> bool {
        struct_d != u32::MAX
            && self.stored_ref_targets.contains(&struct_d)
            && !self.on_size_cycle(struct_d)
            && crate::keys::out_of_line_enabled()
            && !crate::env_once!(std::env::var_os("LOFT_NO_PAYLOAD_HOME").is_some())
    }

    /// `@C182`, `@FR-L-OutOfLine` — is a `τ?` slot of struct `d_nr` a LINK WORD wherever it
    /// sits: four bytes naming `τ`'s record, `0` when absent?  A struct on a size cycle, its
    /// `τ?` field already one (`field_is_out_of_line`), and so its `vector<τ?>` element too:
    /// the vector is an `array<τ>` (`Stores` lays every collection of such a struct out by
    /// reference) and the element rides the `Optional` marker, so a writable `-> &τ?` names
    /// a field and an element through the same steps.
    #[must_use]
    pub fn element_is_link_word(&self, d_nr: u32) -> bool {
        d_nr != u32::MAX
            && self.def_type(d_nr) == DefType::Struct
            && !self.def(d_nr).name.starts_with("__")
            && self.on_size_cycle(d_nr)
    }

    /// `@C182`, `@FR-L-OutOfLine` — the store row of a vector element of type `content` that is
    /// a link word ([`Self::element_is_link_word`]): a `child_rec<τ>`, the slot a `τ?` field
    /// is, four bytes naming `τ`'s record, `0` when absent.  `None` for any other element.
    pub fn link_word_row(
        &self,
        content: &Type,
        database: &mut crate::database::Stores,
    ) -> Option<u16> {
        if !content.is_optional() {
            return None;
        }
        let Type::Reference(d, deps) = content.base() else {
            return None;
        };
        if deps.is_pointer_marker() || !self.element_is_link_word(*d) {
            return None;
        }
        let kt = self.def(*d).known_type();
        (kt != u16::MAX).then(|| database.child_rec(kt))
    }

    /// Is `d_nr` a variant of a synthetic `__nullable<τ>` wrapper (its `Some`, whose `payload`
    /// holds `τ` in line)?
    #[must_use]
    pub fn is_nullable_wrapper_variant(&self, d_nr: u32) -> bool {
        if self.def_type(d_nr) != DefType::EnumValue {
            return false;
        }
        let parent = self.def(d_nr).parent;
        parent != u32::MAX && self.def(parent).name.starts_with("__nullable<")
    }

    /// Does field `a_nr` of `d_nr` make its host contain itself — the fields that MUST be out
    /// of line, which [`held_out_of_line`](Self::held_out_of_line) reads to tell a type on a
    /// size cycle from a holder of one.
    #[must_use]
    fn field_closes_cycle(&self, d_nr: u32, a_nr: usize) -> bool {
        if !crate::keys::out_of_line_enabled() || a_nr == usize::MAX {
            return false;
        }
        let attr = &self.def(d_nr).attributes[a_nr];
        if attr.constant {
            return false;
        }
        let target = match attr.typedef.base() {
            Type::Reference(t, deps) if !deps.is_pointer_marker() => *t,
            Type::Enum(t, true, _) => *t,
            _ => return false,
        };
        if !matches!(
            self.def_type(target),
            DefType::Struct | DefType::Enum | DefType::EnumValue
        ) || self.def(target).name.starts_with("__")
        {
            return false;
        }
        let mut seen = std::collections::HashSet::new();
        self.reaches_inline(target, d_nr, &mut seen)
    }

    /// @PLN219 `@FR-F-ParamRef` — is the struct or struct-enum `d_nr` HELD OUT OF LINE
    /// somewhere: does it lie on a size cycle (`@FR-L-OutOfLine`)?  Then some field of its own
    /// is out of line, and every field on the cycle — the one of type `d_nr` among them — is.
    /// A `&` parameter of such a type can be handed an out-of-line field, so it points at a
    /// SLOT CELL ([`crate::keys::SLOT_FIELD_BIT`]).
    #[must_use]
    pub fn held_out_of_line(&self, d_nr: u32) -> bool {
        self.on_size_cycle(d_nr)
    }

    /// Does the struct or struct-enum `d_nr` lie on a size cycle: does a field of its own
    /// close one?  Read from the cycle-closing fields only, so a holder of such a type is not
    /// on the cycle because its field of that type is out of line.
    #[must_use]
    pub(crate) fn on_size_cycle(&self, d_nr: u32) -> bool {
        if d_nr == u32::MAX || !crate::keys::out_of_line_enabled() {
            return false;
        }
        // Asked of every struct at layout (`Data::element_is_link_word`): no allocation.
        let closes = |h: u32| (0..self.attributes(h)).any(|a| self.field_closes_cycle(h, a));
        match self.def_type(d_nr) {
            DefType::Struct | DefType::EnumValue => closes(d_nr),
            DefType::Enum => self
                .children_of(d_nr)
                .filter(|&c| self.def_type(c) == DefType::EnumValue)
                .any(closes),
            _ => false,
        }
    }

    /// @PLN219 — the field address a whole write through slot parameter `var` MOVES from: `Some(X)`
    /// for the value `OpRefFromChildRec(X)` with `X = OpGetField(var, pos, kt)` — a child of the
    /// node the parameter names (`slot = slot.right`), which lies inside the record the write
    /// replaces — read directly.  `None` for
    /// any other value, or under `LOFT_NO_MOVE_CHILD=1`.
    /// `@FR-F-ParamRef`, P3-D3 — the pass-2 construction buffer (`__ref_p2_N`) an owned whole
    /// write through a slot cell takes its record from (`slot = L { v: x }`).  The write gives
    /// that record up — a field cell copies it into the child and releases it, a variable's
    /// cell takes it — so the buffer must not name it after: a loop's next turn would build
    /// its literal by clearing the record the caller now holds.  Both backends store the null
    /// sentinel into the buffer after the write; nothing is tested at run time.
    #[must_use]
    pub fn slot_write_buffer(value: &Value, vars: &crate::variables::Function) -> Option<u16> {
        let tail = match value.unspan() {
            Value::Block(bl) => bl.operators.last()?,
            Value::Insert(ops) => ops.last()?,
            _ => return None,
        };
        match tail.unspan() {
            Value::Var(b) if *b < vars.count() && vars.label(*b).starts_with("__ref_p2_") => {
                Some(*b)
            }
            _ => None,
        }
    }

    #[must_use]
    pub fn slot_self_step(&self, value: &Value, var: u16) -> Option<Value> {
        if std::env::var("LOFT_NO_MOVE_CHILD").is_ok_and(|v| v != "0") {
            return None;
        }
        let Value::Call(rf, a) = value.unspan() else {
            return None;
        };
        if self.def(*rf).name() != "OpRefFromChildRec" {
            return None;
        }
        let x = a.first()?;
        let Value::Call(gf, ga) = x.unspan() else {
            return None;
        };
        (self.def(*gf).name() == "OpGetField"
            && ga.len() == 3
            && matches!(ga[0].unspan(), Value::Var(v) if *v == var)
            && matches!(ga[1].unspan(), Value::Int(_)))
        .then(|| x.clone())
    }

    /// @PLN219 — the slot type a `&` parameter of type `tp` links, as its definition: `Some(d)`
    /// for `&S` / `&S?` with `S` [held out of line](Self::held_out_of_line), the parameters
    /// whose cell may name a field.  `None` for every other type, which pays nothing.
    #[must_use]
    pub fn slot_link_def(&self, tp: &Type) -> Option<u32> {
        let Type::RefVar(inner) = tp.base() else {
            return None;
        };
        self.out_of_line_def(inner)
    }

    /// `@C192`, `@FR-I-Remove` — the one field of the struct `d` that links to its own kind, when
    /// `d` is a LIST node: a struct with exactly one out-of-line field of its own type.  `None` for
    /// a tree (two such fields), a struct-enum, and a struct with none.
    #[must_use]
    pub fn list_link_field(&self, d: u32) -> Option<usize> {
        if d == u32::MAX || !matches!(self.def_type(d), DefType::Struct) {
            return None;
        }
        let mut found = None;
        for a in 0..self.attributes(d) {
            if !self.field_is_out_of_line(d, a) {
                continue;
            }
            let Some(fd) = self.out_of_line_def(&self.attr_type(d, a)) else {
                continue;
            };
            if self.nullable_payload_struct(fd).unwrap_or(fd) != d {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some(a);
        }
        found
    }

    /// `@FR-B-OutOfLine`, `@FR-B-RefType-Return` — the definition `d` of an out-of-line struct or
    /// struct-enum named by `tp` (peeling `&` and `?`), or `None` for any other type.
    #[must_use]
    pub fn out_of_line_def(&self, tp: &Type) -> Option<u32> {
        let d = match tp.peel_link().base() {
            Type::Reference(d, deps) if !deps.is_pointer_marker() => *d,
            Type::Enum(d, true, _) => *d,
            _ => return None,
        };
        self.held_out_of_line(d).then_some(d)
    }

    /// `@FR-B-RefType-Return`, `@FR-B-OutOfLine` — borrowed parameter index `p` when `d_nr` is a
    /// `-> &S` / `-> &S?` function whose out-of-line return borrows a `&S` / `&S?` slot parameter
    /// (`slot_link_def == Some(d)`).  Returns `None` when `d_nr` borrows a by-value record (`t.left`,
    /// handled by `returned_ref_ool`) or a collection (`v[0]`).
    #[must_use]
    pub fn slot_place_return_param(&self, d_nr: u32) -> Option<usize> {
        if (d_nr as usize) >= self.definitions.len() {
            return None;
        }
        let def = self.def(d_nr);
        if !def.returned_ref {
            return None;
        }
        let d = self.out_of_line_def(def.returned())?;
        if def.returned_ref_param != u16::MAX {
            let p = def.returned_ref_param as usize;
            return def
                .attributes
                .get(p)
                .filter(|a| self.slot_link_def(&a.typedef) == Some(d))
                .map(|_| p);
        }
        let place_params: Vec<(usize, &Attribute)> = def
            .attributes
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                !a.hidden
                    && !a.label().starts_with("__")
                    && matches!(
                        a.typedef.base(),
                        Type::RefVar(_)
                            | Type::Reference(_, _)
                            | Type::Enum(_, true, _)
                            | Type::Vector(_, _)
                            | Type::Sorted(_, _, _)
                            | Type::Hash(_, _, _)
                            | Type::Index(_, _, _)
                            | Type::Radix(_, _, _)
                            | Type::Trie(_, _, _)
                    )
            })
            .collect();
        (!place_params.is_empty()
            && place_params
                .iter()
                .all(|(_, a)| self.slot_link_def(&a.typedef) == Some(d)))
        .then(|| place_params[0].0)
    }

    /// `@FR-B-RefType-Return`, `@FR-B-OutOfLine` — true when `d_nr` returns an out-of-line slot
    /// cell value (`DbRef` carrying `SLOT_FIELD_BIT` for fields / absent exits, raw `*slot` for a
    /// depth-0 caller variable).
    #[must_use]
    pub fn is_slot_place_return(&self, d_nr: u32) -> bool {
        self.slot_place_return_param(d_nr).is_some()
    }

    /// Does a type reachable from `from` through inline edges (embedded fields, tuple members,
    /// enum variants) still carry a field naming an unresolved type — a forward stub?  While it
    /// does, which of those fields are out of line (`@FR-L-OutOfLine`) is not decided.
    #[must_use]
    pub fn inline_graph_unresolved(&self, from: u32) -> bool {
        let mut seen = std::collections::HashSet::new();
        let mut work = vec![from];
        while let Some(d) = work.pop() {
            if !seen.insert(d) {
                continue;
            }
            match self.def_type(d) {
                DefType::Enum => work.extend(
                    self.children_of(d)
                        .filter(|&c| self.def_type(c) == DefType::EnumValue),
                ),
                DefType::Struct | DefType::EnumValue => {
                    let mut children = Vec::new();
                    for a_nr in 0..self.attributes(d) {
                        if self.def(d).attributes[a_nr].constant {
                            continue;
                        }
                        let tp = self.attr_type(d, a_nr);
                        if self.names_unresolved(&tp) {
                            return true;
                        }
                        Self::inline_field_defs(&tp, &mut children);
                    }
                    work.extend(children);
                }
                _ => {}
            }
        }
        false
    }

    /// `@FR-T-Recursive` — does every `from` hold a `goal`: is there a path from `from` to `goal`
    /// through non-null struct fields alone?  A nullable field or an enum on the way can end
    /// the recursion, so it is no such path; this is what makes a struct recursing through it
    /// a type with no finite value.
    #[must_use]
    pub fn reaches_through_present_fields(&self, from: u32, goal: u32) -> bool {
        let mut seen = std::collections::HashSet::new();
        let mut work = vec![from];
        while let Some(d) = work.pop() {
            if d == goal {
                return true;
            }
            if !seen.insert(d) || self.def_type(d) != DefType::Struct {
                continue;
            }
            for a_nr in 0..self.attributes(d) {
                if self.def(d).attributes[a_nr].constant {
                    continue;
                }
                let tp = self.attr_type(d, a_nr);
                // A NULLABLE field can end the recursion, so it is no present path.
                if matches!(tp, Type::Optional(_)) {
                    continue;
                }
                if let Type::Reference(t, deps) = tp.base()
                    && !deps.is_pointer_marker()
                {
                    work.push(*t);
                }
            }
        }
        false
    }

    /// Does definition `from` hold `goal` in its own bytes, through embedded fields, tuple
    /// members and enum variants (the edges [`inline_field_defs`](Self::inline_field_defs)
    /// names)?  The plain graph, with no field taken out of line: what
    /// [`field_is_out_of_line`](Self::field_is_out_of_line) asks is whether inline layout
    /// would be possible, so it must not depend on its own answer.
    fn reaches_inline(
        &self,
        from: u32,
        goal: u32,
        seen: &mut std::collections::HashSet<u32>,
    ) -> bool {
        if from == goal {
            return true;
        }
        if !seen.insert(from) {
            return false;
        }
        match self.def_type(from) {
            DefType::Enum => self
                .children_of(from)
                .filter(|&c| self.def_type(c) == DefType::EnumValue)
                .any(|c| self.reaches_inline(c, goal, seen)),
            DefType::Struct | DefType::EnumValue => {
                let mut children = Vec::new();
                for a_nr in 0..self.attributes(from) {
                    if self.def(from).attributes[a_nr].constant {
                        continue;
                    }
                    children.clear();
                    Self::inline_field_defs(&self.attr_type(from, a_nr), &mut children);
                    if children.iter().any(|&c| self.reaches_inline(c, goal, seen)) {
                        return true;
                    }
                }
                false
            }
            _ => false,
        }
    }

    /// Check if struct `d_nr` contains itself as a value type (not reference)
    /// field, directly or through other structs.  (Moved from `typedef.rs` —
    /// pass-2: a walk over `Data`'s definition graph lives with `Data`.)
    ///
    /// The edge question is [`inline_field_defs`](Self::inline_field_defs) — read it for
    /// which field shapes continue a cycle.  A cycle this walk misses is not a missing
    /// message: the type has no finite size, so the record builder fails downstream with
    /// `type layout: … field 'next' has no position (u16::MAX)` (an embedded `Row?`) or a
    /// `u16` overflow in the offset accumulator (a tuple member), neither of which names
    /// the cure.
    pub fn has_value_cycle(
        &self,
        d_nr: u32,
        visiting: &mut std::collections::HashSet<u32>,
    ) -> bool {
        if !visiting.insert(d_nr) {
            return true; // Already visiting this type — cycle found.
        }
        let cyclic = self.reaches_itself_inline(d_nr, visiting);
        visiting.remove(&d_nr);
        cyclic
    }

    /// The body of [`has_value_cycle`](Self::has_value_cycle), split off so the `visiting`
    /// set is inserted and removed at exactly one place each and an early return cannot
    /// leave the walk marked as in progress.
    fn reaches_itself_inline(
        &self,
        d_nr: u32,
        visiting: &mut std::collections::HashSet<u32>,
    ) -> bool {
        // An enum's variants are its CHILDREN, not its attributes, and each carries its own
        // payload fields — the same shape `owns_droppable_walk` walks for the same reason.
        if self.def_type(d_nr) == DefType::Enum {
            return self
                .children_of(d_nr)
                .filter(|&c| self.def_type(c) == DefType::EnumValue)
                .any(|c| self.has_value_cycle(c, visiting));
        }
        let mut children = Vec::new();
        for a_nr in 0..self.attributes(d_nr) {
            // An out-of-line field is a 4-byte record number (`@FR-L-OutOfLine`): it ends the
            // size cycle as a collection handle does.
            if self.field_is_out_of_line(d_nr, a_nr) {
                continue;
            }
            children.clear();
            Self::inline_field_defs(&self.attr_type(d_nr, a_nr), &mut children);
            for child_nr in &children {
                if matches!(
                    self.def_type(*child_nr),
                    DefType::Struct | DefType::Enum | DefType::EnumValue
                ) && self.has_value_cycle(*child_nr, visiting)
                {
                    return true;
                }
            }
        }
        false
    }

    /**
    Write the type on an attribute of a definition.
    # Panics
    When the type was already set before.
    */
    pub fn set_attr_type(&mut self, d_nr: u32, a_nr: usize, tp: Type) {
        assert!(
            a_nr != usize::MAX && self.attr_type(d_nr, a_nr).is_unknown(),
            "Cannot set attribute type {}.{} twice was {} to {}",
            self.def(d_nr).name,
            self.attr_name(d_nr, a_nr),
            self.attr_type(d_nr, a_nr).name(self),
            tp.name(self)
        );
        self.definitions[d_nr as usize].attributes[a_nr].typedef = tp;
    }

    /// #682 — downgrade a closure-record capture attribute from the ADOPTING
    /// share marker ([`Deps::share_sentinel`]) to the BORROWED one, once scope
    /// analysis has settled who really owns the captured store.
    ///
    /// Separate from [`Data::set_attr_type`] (which refuses to overwrite a type
    /// that is already set) because this rewrites only the dep MARKER of an
    /// already-typed `Reference` attribute.  The storage shape — 12 bytes,
    /// align 4 — is the same either way, which is what makes rewriting it after
    /// the record has been laid out safe: no position, size or alignment moves,
    /// only the cascade's free decision.
    pub fn mark_capture_borrowed(&mut self, record: u32, a_nr: usize) {
        if let Type::Reference(_, deps) =
            &mut self.definitions[record as usize].attributes[a_nr].typedef
        {
            *deps = Deps::borrowed_share_sentinel();
        }
    }

    /// #687 — retype a closure-record capture attribute whose storage the parent's
    /// pass-1 body end has just settled.
    ///
    /// Separate from [`Data::set_attr_type`] (which refuses to overwrite a set type)
    /// because the lambda's own epilogue has to write SOMETHING before the parent's
    /// body finishes, and only the body end knows whether the captured binding ended
    /// up with its own indirection.  Safe to run there: the record's db layout is
    /// built by `fill_all` at the end of the pass, after this.
    pub fn retype_capture_attr(&mut self, record: u32, a_nr: usize, tp: Type) {
        self.definitions[record as usize].attributes[a_nr].typedef = tp;
    }

    #[must_use]
    pub fn attr_value(&self, d_nr: u32, a_nr: usize) -> Value {
        self.def(d_nr).attributes[a_nr].value.clone()
    }

    /// `@FR-D-Enum` — the variant enum `e` defaults to, as its number among the enum's
    /// variants: the first one that has a default, which for an enum without payloads is its
    /// first.  `None` when no variant has one: each holds a value without a default, or
    /// another value of the enum in every variant.
    ///
    /// Every reader asks here: `e?`, a field a constructor or a text leaves out, and through
    /// the type's row ([`crate::database::Type::default_tag`]) the run time.
    #[must_use]
    pub fn default_variant(&self, e: u32) -> Option<usize> {
        self.variant_by_default(e, false)
    }

    /// [`Self::default_variant`] as the run time can build it, for a field a text leaves out and
    /// a value a load fills.  A computed `= expr` is part of construction and the store layer has
    /// no evaluator, so such a field takes its type's default there; where that would lead back
    /// to the enum, the variant is passed over.
    #[must_use]
    pub fn stored_default_variant(&self, e: u32) -> Option<usize> {
        self.variant_by_default(e, true)
    }

    fn variant_by_default(&self, e: u32, stored: bool) -> Option<usize> {
        if !matches!(self.def(e).returned().base(), Type::Enum(_, true, _)) {
            return self.is_variant(e, 0).then_some(0);
        }
        // The common answer without the walk: a first variant that holds no record and no enum.
        let first = self.def(e).attributes().first().map(|a| a.name.as_str());
        let first = first.map_or(u32::MAX, |name| self.variant_of(e, name));
        if first != u32::MAX
            && self
                .default_parts(first, stored)
                .is_some_and(|p| p.is_empty())
        {
            return Some(0);
        }
        self.default_choices(e, stored)
            .get(&e)
            .copied()
            .filter(|v| self.is_variant(e, *v))
    }

    /// The variant each enum a value of enum `e` can hold defaults to, as a number past the last
    /// for one that has none.  Every enum starts at its first variant, and each whose choice
    /// leads back to itself, or to a type without a default, goes to its next, all at once —
    /// so an enum's default is one and the same whichever type is asked first.
    fn default_choices(&self, e: u32, stored: bool) -> std::collections::BTreeMap<u32, usize> {
        let mut choice = std::collections::BTreeMap::new();
        let mut met = std::collections::BTreeSet::new();
        let mut todo = vec![e];
        while let Some(d) = todo.pop() {
            if !met.insert(d) {
                continue;
            }
            if self.def_type(d) == DefType::Enum {
                choice.insert(d, 0);
                todo.extend(
                    self.children_of(d)
                        .filter(|v| self.def_type(*v) == DefType::EnumValue),
                );
            } else {
                todo.extend(self.default_parts(d, stored).unwrap_or_default());
            }
        }
        loop {
            let stuck: Vec<u32> = choice
                .keys()
                .copied()
                .filter(|d| self.default_stuck(*d, &choice, stored))
                .collect();
            if stuck.is_empty() {
                return choice;
            }
            for d in stuck {
                *choice.entry(d).or_default() += 1;
            }
        }
    }

    /// Does the variant `choice` gives enum `e` lead back to `e`, or to a type without a default?
    fn default_stuck(
        &self,
        e: u32,
        choice: &std::collections::BTreeMap<u32, usize>,
        stored: bool,
    ) -> bool {
        // The record of the chosen variant: `None` past the last variant, `u32::MAX` for a
        // variant without one.
        let chosen = |d: u32| {
            let v = choice[&d];
            self.is_variant(d, v)
                .then(|| self.variant_of(d, &self.attr_name(d, v)))
        };
        let Some(first) = chosen(e) else {
            return false;
        };
        let mut met = std::collections::BTreeSet::new();
        let mut todo = vec![first];
        while let Some(d) = todo.pop() {
            if d == e {
                return true;
            }
            if d == u32::MAX || !met.insert(d) {
                continue;
            }
            let next = if choice.contains_key(&d) {
                chosen(d).map(|v| vec![v])
            } else {
                self.default_parts(d, stored)
            };
            match next {
                Some(parts) => todo.extend(parts),
                None => return true,
            }
        }
        false
    }

    /// The records and enums whose defaults the default of record `d` is made of: those of the
    /// fields that may not be null and declare no value.  `None` when a field has no default at
    /// all (`@FR-D-NoRef`).  With `stored`, a field whose declared value is computed counts too.
    fn default_parts(&self, d: u32, stored: bool) -> Option<Vec<u32>> {
        let mut parts = Vec::new();
        for (a, at) in self.def(d).attributes().iter().enumerate() {
            let own = at.value != Value::Null || at.constant || at.hidden;
            let computed =
                stored && !at.constant && !at.hidden && self.constant_default(&at.value).is_none();
            if own && !computed {
                continue;
            }
            if !self.default_parts_of(&self.attr_type(d, a), &mut parts) && !own {
                return None;
            }
        }
        Some(parts)
    }

    /// The literal a declared default `value` is, and whether it is negated; `None` for one that
    /// is computed, or absent.
    #[must_use]
    pub fn constant_default<'a>(&'a self, value: &'a Value) -> Option<(&'a Value, bool)> {
        match value.unspan() {
            Value::Enum(0, _) => None,
            v @ (Value::Int(_)
            | Value::Long(_)
            | Value::Enum(..)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Single(_)
            | Value::Text(_)
            // A function that captures nothing.
            | Value::FnRef(_, u16::MAX, _)) => Some((v, false)),
            // `= -1` is a literal to the reader and a NEGATION of one to the parser
            // (`OpMinSingleInt(1)`), so a negative default folded to nothing and the cast
            // wrote the type's zero where the literal wrote `-1`.  A negated numeric literal
            // is a constant; a negation of anything else stays computed.
            Value::Call(d_nr, args)
                if args.len() == 1
                    && matches!(
                        self.def(*d_nr).name.as_str(),
                        "OpMinSingleInt" | "OpMinSingleFloat" | "OpMinSingleSingle"
                    ) =>
            {
                self.constant_default(&args[0]).map(|(v, neg)| (v, !neg))
            }
            // `= 'z'`: a character literal is its code, converted.
            Value::Call(d_nr, args)
                if args.len() == 1 && self.def(*d_nr).name == "OpConvCharacterFromInt" =>
            {
                self.constant_default(&args[0])
            }
            // A default lowered into a function of its own, because the enum is declared further
            // down or the field narrows it (`u8? = 3`), is as constant as its body.
            Value::Call(d_nr, _) if self.def(*d_nr).label().starts_with("n___dflt_") => {
                let body = self
                    .bodies_elsewhere
                    .get(d_nr)
                    .map_or(self.body(*d_nr).code(), |(code, _)| code);
                self.constant_default(body)
            }
            // A struct enum's unit variant, built as a record: the tag it is given.
            Value::Block(b) if b.name == "EnumUnitLit" => {
                b.operators.iter().find_map(|op| match op.unspan() {
                    Value::Call(d_nr, args) if self.def(*d_nr).name == "OpSetEnum" => {
                        self.constant_default(args.last()?)
                    }
                    _ => None,
                })
            }
            // A function's body: what it answers, when nothing comes before that but the
            // clearing of its locals.
            Value::Block(b) if b.name == "block" => {
                let (last, before) = b.operators.split_last()?;
                before
                    .iter()
                    .all(|op| matches!(op.unspan(), Value::Set(_, v) if **v == Value::Null))
                    .then(|| self.constant_default(last))
                    .flatten()
            }
            Value::Return(v) => self.constant_default(v),
            _ => None,
        }
    }

    /// [`Self::default_parts`] of one field's type, added to `parts`; false for a type without
    /// a default.
    fn default_parts_of(&self, tp: &Type, parts: &mut Vec<u32>) -> bool {
        match tp {
            // `@FR-D-Opt` — null, whatever the type under the `?` holds.
            Type::Optional(_) => {}
            Type::Enum(e, _, _) if !self.def(*e).name.starts_with("__") => parts.push(*e),
            Type::Reference(_, deps) if deps.is_pointer_marker() => return false,
            Type::Reference(d, _)
                if matches!(self.def_type(*d), DefType::Struct | DefType::EnumValue) =>
            {
                parts.push(*d);
            }
            Type::Tuple(elems) => return elems.iter().all(|t| self.default_parts_of(t, parts)),
            _ => {}
        }
        true
    }

    /// loft#2079, `@FR-D-Enum` / `@FR-N-Cast` — can a text parse into `tp` leave a field
    /// without a value?  A parse fills an omitted field with its default, so a type a parse
    /// reaches that has none — a record with a field of an enum that has no default and
    /// declares no `= <variant>`, at any depth: an inline record, a nullable record that may be
    /// present, a collection's element, a struct-enum variant's payload — answers the reason
    /// (`has_default`'s), and the asserting forms (`text as T`, `T.parse(…)`) are refused for it.
    #[must_use]
    pub fn parse_unfillable(&self, tp: &Type) -> Option<String> {
        let mut seen = std::collections::HashSet::new();
        self.parse_unfillable_in(tp, &mut seen)
    }

    fn parse_unfillable_in(
        &self,
        tp: &Type,
        seen: &mut std::collections::HashSet<u32>,
    ) -> Option<String> {
        match tp.base() {
            Type::Vector(e, _) => self.parse_unfillable_in(e, seen),
            Type::Hash(d, _, _)
            | Type::Sorted(d, _, _)
            | Type::Index(d, _, _)
            | Type::Radix(d, _, _)
            | Type::Trie(d, _, _) => {
                self.parse_unfillable_in(&Type::Reference(*d, Deps::none()), seen)
            }
            Type::Reference(d, deps)
                if !deps.is_pointer_marker()
                    && matches!(self.def_type(*d), DefType::Struct | DefType::EnumValue) =>
            {
                if !seen.insert(*d) {
                    return None;
                }
                let rec = self.def(*d).name().to_string();
                (0..self.attributes(*d)).find_map(|a| {
                    let at = &self.def(*d).attributes()[a];
                    let ftp = self.attr_type(*d, a);
                    if at.value != Value::Null || at.constant || at.hidden {
                        return None;
                    }
                    if holds_bare_function(&ftp) {
                        let fname = self.attr_name(*d, a);
                        let tn = ftp.source_name(self);
                        return Some(format!(
                            "record `{rec}` has no default: field `{fname}: {tn}` is a function \
                             with no default — add `{fname}: {tn} = <function>`"
                        ));
                    }
                    // A field of an enum that has no default, with no `= <variant>` of its own.
                    if !matches!(ftp, Type::Optional(_))
                        && let Type::Enum(e, _, _) = ftp.base()
                        && !self.def(*e).name.starts_with("__")
                        && self.stored_default_variant(*e).is_none()
                    {
                        let fname = self.attr_name(*d, a);
                        let tn = ftp.name(self);
                        return Some(format!(
                            "record `{rec}` has no default: field `{fname}: {tn}` is an enum \
                             with no default — add `{fname}: {tn} = <variant>`, or make \
                             it `{tn}?` (defaults null)"
                        ));
                    }
                    self.parse_unfillable_in(&ftp, seen)
                })
            }
            Type::Enum(d, true, _) => {
                if self.def(*d).name == "JsonValue" || !seen.insert(*d) {
                    return None;
                }
                let d = *d;
                (0..self.definitions.len() as u32)
                    .filter(|v| {
                        self.def_type(*v) == DefType::EnumValue && self.def(*v).parent() == d
                    })
                    .find_map(|v| self.parse_unfillable_in(&Type::Reference(v, Deps::none()), seen))
            }
            _ => None,
        }
    }

    /// `@FR-D-Function` — field `a` of `d_nr`, of type `tp` and without a default of its own, holds
    /// no function: that one has to be named.
    fn needs_no_function(&self, d_nr: u32, a: usize, tp: &Type) -> std::result::Result<(), String> {
        if !holds_bare_function(tp) {
            return Ok(());
        }
        let rec = self.def(d_nr).name();
        let fname = self.attr_name(d_nr, a);
        let tn = tp.source_name(self);
        Err(format!(
            "record `{rec}` has no default: field `{fname}: {tn}` is a function with no default — \
             add `{fname}: {tn} = <function>`"
        ))
    }

    /// @PLN116 — does `tp` have a well-defined default value?  This is the single
    /// predicate that the `x?` default-fallback operator and every other reader of a default
    /// consult — there must be exactly one notion of "T's default".
    ///
    /// `Ok(())` when a default exists; `Err(reason)` names the first field / reason a
    /// record has none, ready to drop into the compile error.  Scalars, text,
    /// collections, nullables (`null`), tuples of defaulted elements, and fn-refs all have a
    /// default.  A **bare reference / non-null pointer** has none.  An **enum** has the one
    /// [`Self::default_variant`] names.  A **record** has one iff every field declares
    /// `= expr`, is nullable, or its own type has a default — recursively.  Cycles
    /// self-resolve: value-recursion is illegal (infinite size), an enum's comes to its end in
    /// `default_variant`, and ref-recursion bottoms out at a reference, which has no default.
    ///
    /// Enforces @FR-D-NoRef — a bare reference has NO default, because a language whose
    /// storage is non-null by default has no "the null pointer" to hand back.
    ///
    /// The refusal twin of [`crate::data::to_default`], which builds the value once this
    /// says one exists.
    ///
    /// # Errors
    /// Returns `Err(reason)` — a message naming the culprit field/type — when `tp`
    /// has no well-defined default (a bare reference, or a record with a non-null
    /// field whose type has none).
    /// The side condition of @FR-N-Default: `e?` discharges `τ?` with the type's OWN default,
    /// and only a type that has one may be discharged that way.
    pub fn has_default(&self, tp: &Type) -> std::result::Result<(), String> {
        match tp {
            Type::Integer(_)
            | Type::Float
            | Type::Single
            | Type::Boolean
            | Type::Character
            | Type::Text(_)
            | Type::Vector(_, _)
            | Type::Hash(_, _, _)
            | Type::Sorted(_, _, _)
            | Type::Index(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
            | Type::Optional(_)
            | Type::Null
            | Type::Function(..) => Ok(()),
            Type::Enum(e, _, _) => {
                if self.def(*e).name.starts_with("__") || self.default_variant(*e).is_some() {
                    return Ok(());
                }
                Err(format!(
                    "enum `{}` has no default: every variant holds a value without one",
                    self.def(*e).name()
                ))
            }
            Type::Tuple(elems) => {
                for e in elems {
                    self.has_default(e)?;
                }
                Ok(())
            }
            Type::Reference(d_nr, deps) => {
                // A shared POINTER field (`&T`, the u16::MAX share marker) is a bare
                // reference — it has no default value of its own.
                if deps.is_pointer_marker() {
                    return Err(format!(
                        "a `&{}` reference has no default",
                        self.def(*d_nr).name()
                    ));
                }
                // A struct-enum VARIANT is a record like a struct and defaults the same way,
                // `(D-Rec)` over its payload fields (its discriminant attribute carries its own
                // value); other non-struct refs default fine.
                if !matches!(self.def_type(*d_nr), DefType::Struct | DefType::EnumValue) {
                    return Ok(());
                }
                let rec = self.def(*d_nr).name().to_string();
                for a in 0..self.attributes(*d_nr) {
                    let at = &self.def(*d_nr).attributes()[a];
                    let ftp = self.attr_type(*d_nr, a);
                    // An explicit `= expr` default, a const-default / hidden field, and a
                    // computed (routine) field all supply their own value.
                    if at.value != Value::Null
                        || at.constant
                        || at.hidden
                        || matches!(ftp, Type::Routine(_))
                    {
                        continue;
                    }
                    self.needs_no_function(*d_nr, a, &ftp)?;
                    // A bare enum's `nullable` flag is only the artifact that its 0 IS its null,
                    // so it does not make the field nullable — only an `Optional`-typed one
                    // (below) is.  The synthetic `__nullable<…>` enum (a nullable struct field's
                    // inline rep) is handled as a real nullable.
                    if let Type::Enum(e, _, _) = &ftp
                        && !self.def(*e).name.starts_with("__")
                    {
                        if self.default_variant(*e).is_some() {
                            continue;
                        }
                        let fname = self.attr_name(*d_nr, a);
                        let tn = ftp.name(self);
                        return Err(format!(
                            "record `{rec}` has no default: field `{fname}: {tn}` is an enum with \
                             no default — add `{fname}: {tn} = <variant>`, or make it \
                             `{tn}?` (defaults null)"
                        ));
                    }
                    // A genuinely nullable field defaults to `null`.  `@FR-D-NoRef` — a
                    // `reference<T>` POINTER field keeps `nullable` set whatever it is spelled
                    // (#328's layout), so its flag says nothing: only `reference<T>?` defaults
                    // to null, and a bare one has no default.
                    let pointer =
                        matches!(ftp.base(), Type::Reference(_, deps) if deps.is_pointer_marker());
                    if (at.nullable && !pointer) || matches!(ftp, Type::Optional(_)) {
                        continue;
                    }
                    if pointer {
                        let fname = self.attr_name(*d_nr, a);
                        let tn = self
                            .def(match ftp.base() {
                                Type::Reference(t, _) => *t,
                                _ => *d_nr,
                            })
                            .name()
                            .to_string();
                        return Err(format!(
                            "record `{rec}` has no default: field `{fname}: reference<{tn}>` is a \
                             pointer with no default — make it `reference<{tn}>?` (defaults null)"
                        ));
                    }
                    if self.has_default(&ftp).is_err() {
                        let fname = self.attr_name(*d_nr, a);
                        let tn = ftp.name(self);
                        return Err(format!(
                            "record `{rec}` has no default: field `{fname}: {tn}` has none — add \
                             `{fname}: {tn} = <expr>`, make it `{tn}?` (defaults null), or give \
                             `{tn}` a default"
                        ));
                    }
                }
                Ok(())
            }
            _ => Err(format!("`{}` has no default", tp.name(self))),
        }
    }

    /**
    Write the default value of an attribute in a definition.
    # Panics
    When the value was already set before.
    */
    pub fn set_attr_value(&mut self, d_nr: u32, a_nr: usize, val: Value) {
        self.definitions[d_nr as usize].attributes[a_nr].value = val;
    }

    #[must_use]
    pub fn attr_check(&self, d_nr: u32, a_nr: u16) -> Value {
        self.def(d_nr).attributes[a_nr as usize].check.clone()
    }

    /**
    Write the check value of an attribute in a definition.
    # Panics
    When the value was already set before.
    */
    pub fn set_attr_check(&mut self, d_nr: u32, a_nr: usize, check: Value) {
        assert_eq!(
            self.def(d_nr).attributes[a_nr].value,
            Value::Null,
            "Cannot set attribute value twice"
        );
        self.definitions[d_nr as usize].attributes[a_nr].check = check;
    }

    /// @PLN167 C3 — is `arg`, handed to a `&text` parameter, the STORE kind of a text link: a
    /// place in a record (`OpGetField`, `OpGetVector`, `OpVarRef` of a store-kind link) rather
    /// than a text variable (`OpCreateStack`, or a stack link or parameter passed as a `Var`)?
    /// The one test, asked where a call picks its instance and where a backend dispatches one.
    #[must_use]
    pub fn is_store_text_arg(&self, arg: &Value) -> bool {
        match arg.unspan() {
            Value::Call(g, args) => {
                let def = self.def(*g);
                let def_body = self.body(*g);
                if def.returned_ref
                    && matches!(
                        def.returned.base(),
                        Type::RefVar(inner) if matches!(inner.base(), Type::Text(_))
                    )
                {
                    // @FR-B-RefType-Return — a `-> &text` call returns a store text place unless
                    // it forwards a stack-kind `&text` parameter.
                    let p = if def.returned_ref_param == u16::MAX {
                        def.attributes
                            .iter()
                            .position(|a| {
                                matches!(
                                    a.typedef.base(),
                                    Type::RefVar(inner) if matches!(inner.base(), Type::Text(_))
                                )
                            })
                            .unwrap_or(usize::MAX)
                    } else {
                        def.returned_ref_param as usize
                    };
                    if let Some(attr) = def.attributes.get(p)
                        && matches!(
                            attr.typedef.base(),
                            Type::RefVar(inner) if matches!(inner.base(), Type::Text(_))
                        )
                    {
                        if def_body
                            .variables
                            .arguments()
                            .get(p)
                            .is_some_and(|&v| def_body.variables.is_store_text_link(v))
                        {
                            return true;
                        }
                        return args.get(p).is_some_and(|a| self.is_store_text_arg(a));
                    }
                    return true;
                }
                def.name() != "OpCreateStack"
                    && matches!(def.returned.base(), Type::Reference(_, _))
            }
            _ => false,
        }
    }

    /// The positions among `params` where a `&text` parameter is handed the store kind, as a
    /// bit mask (bit `i` for parameter `i`); `0` when every text link is the stack kind.
    #[must_use]
    pub fn store_text_mask(&self, params: &[Type], args: &[Value]) -> u64 {
        let mut mask = 0u64;
        for (i, (p, a)) in params.iter().zip(args).enumerate() {
            if i < 64
                && matches!(p.base(), Type::RefVar(inner) if matches!(inner.base(), Type::Text(_)))
                && self.is_store_text_arg(a)
            {
                mask |= 1 << i;
            }
        }
        mask
    }

    /// The store instance of function `d` for `mask`, or `u32::MAX` when none was minted.  An
    /// instance is keyed `<key>@st<mask>` under `d`'s own source (`parser/store_text.rs`), and a
    /// lambda's as the made name it is, which is what [`Self::rebuild_indices`] files it under.
    #[must_use]
    pub fn store_text_instance(&self, d: u32, mask: u64) -> u32 {
        let def = self.def(d);
        let name = format!("{}@st{mask}", def.name);
        self.def_names
            .get(&made_key(&name, def.made), def.source)
            .unwrap_or(u32::MAX)
    }

    /// `@FR-L-CapOwn` — the version of `d` that owns the closures at `mask`
    /// (`variants::by_value`), or `d` itself where its body cannot.
    #[must_use]
    pub fn owning_instance(&self, d: u32, mask: u64) -> u32 {
        let def = self.def(d);
        let name = format!("{}@mv{mask}", def.name);
        self.def_names
            .get(&made_key(&name, def.made), def.source)
            .or_else(|| self.def_names.get(&name, def.source))
            .unwrap_or(d)
    }

    /// A definition's name as the AUTHOR wrote it, for a diagnostic to say out loud.
    ///
    /// Storage names are mangled — a free function is `n_<name>` and a method is
    /// `t_<LEN><Type>_<name>` — and a message that prints one names a symbol that appears
    /// in no source file. `Too many parameters for t_5Thing_go` was the filed shape, and
    /// two fixtures in the suite record it as a defect in its own right
    /// (`tests/lib/dupmethod_a/…`, `tests/scripts/850-…`).
    ///
    /// Answers `Type.name` for a method so the receiver stays visible — a bare `go` would
    /// be ambiguous exactly where these messages fire, between two packages or two
    /// arities. Anything it cannot parse comes back unchanged: this decides how a name is
    /// SHOWN and must never lose one.
    #[must_use]
    pub fn user_facing_name(&self, d_nr: u32) -> String {
        let name = self.def(d_nr).name();
        if let Some(rest) = name.strip_prefix("n_") {
            // A store instance (`n_grow@st1`, @PLN167 C3) is the author's `grow`.
            return rest.split('@').next().unwrap_or(rest).to_string();
        }
        match Self::split_key(name) {
            Some(key) if key.kind == KeyKind::Method && !key.rest.is_empty() => {
                let rest = key.rest.split('@').next().unwrap_or(key.rest);
                format!("{}.{rest}", key.spelling)
            }
            // An instance is the generic its author wrote (`i_7integer_n_gen` is `gen`).
            Some(key) if key.kind == KeyKind::Instance && !key.rest.is_empty() => {
                let rest = key.rest.split('@').next().unwrap_or(key.rest);
                let template = self.def_nr(rest);
                if template == u32::MAX {
                    rest.strip_prefix("n_").unwrap_or(rest).to_string()
                } else {
                    self.user_facing_name(template)
                }
            }
            _ => name.to_string(),
        }
    }

    #[must_use]
    pub fn attr_nullable(&self, d_nr: u32, a_nr: usize) -> bool {
        if a_nr == usize::MAX {
            return false;
        }
        self.definitions[d_nr as usize].attributes[a_nr].nullable
    }

    pub fn set_attr_nullable(&mut self, d_nr: u32, a_nr: usize, nullable: bool) {
        self.definitions[d_nr as usize].attributes[a_nr].nullable = nullable;
    }
}
