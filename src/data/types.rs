// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, the types

//! [`Type`], the static type of a value: its peelings, substitutions and walks, its
//! dependencies, its equalities and its spelling.

use super::{ConstParams, CursorKeeps, Data, Deps, IntegerSpec};
use crate::variables::Function;
use std::collections::BTreeSet;
use std::fmt::{Debug, Display, Formatter};

#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)]
/// Static type of a parsed expression or variable.
///
/// Several variants carry a `Vec<u16>` **dependency list** (`dep`):
/// - **Empty** → the value is *owned* — freed by `OpFreeRef` at scope exit.
/// - **Non-empty** → the value *borrows* from the parameters listed by
///   attribute index — NOT freed (the caller owns the store).
///
/// This governs the freeing logic in [`crate::scopes`].  See also
/// [`Function::depend`](crate::variables::Function) which adds entries.
// @F3 — primitive scalar types (integer/float/single/boolean/character) — the static Type model
pub enum Type {
    /// The type of this parse result is unknown, possibly linked to a yet unknown type (if != 0).
    Unknown(u32),
    /// The type of this result is specifically undefined.
    Null,
    /// Result of a function without return type.
    Void,
    /// Divergent expression (return/break/continue) — compatible with any type.
    Never,
    /// Integer type carrying bounds, null-flag, and optional forced
    /// storage width.  See [`IntegerSpec`].
    Integer(IntegerSpec),
    /// A store with the given base record type. (nullable)
    Boolean,
    Float,
    Single,
    Character,
    /// A text with the linked variables.
    Text(Deps),
    /// Description of the possible keys on a structure (hash, index, spatial, sorted)
    Keys,
    /// An enum, named by its own definition.  The flag is true for a STRUCT-ENUM — one where
    /// some variant carries a payload, so a value of it is a record — and false for a plain
    /// value enum, which is a discriminant and nothing else.  `parse_enum_values` sets it on
    /// the parent the moment any variant is written with braces (`typedef.rs` reads it that
    /// way to give unit variants their discriminant field), and the synthetic `__nullable<S>`
    /// is built with it true.  It does NOT say the value is held by reference: a struct-enum
    /// FIELD is stored inline in its host's bytes like any embedded record (@FR-L-Null-Tag).
    Enum(u32, bool, Deps),
    /// A readonly reference to a record instance in a store.
    Reference(u32, Deps),
    /// A reference to a variable on stack.
    RefVar(Box<Type>),
    /// A dynamic vector of a specific type
    Vector(Box<Type>, Deps), // @F6 — vector<T> (dynamic array + comprehensions + aggregates)
    /// A dynamic routine, from a routine definition without code.
    /// The actual code is a routine with this routine as a parent or just a Block for a lambda function.
    Routine(u32),
    /// Iterator with a certain result, the first type is the result per step.
    /// The second is the internal iterator value or `Type::Null` for structure iterator: `(i32,i32)`
    /// The third is what the cursor keeps (`@FR-I-Keep`): `iterator<T[#count, #last, #break]>`.
    Iterator(Box<Type>, Box<Type>, CursorKeeps), // @F10 — iterator<T> values
    /// An ordered vector on a record, second is the key [field name, ascending]
    Sorted(u32, Vec<(String, bool)>, Deps), // @F8 — sorted<T[keys]> collection
    /// An index towards other records. The key is [field name, ascending]
    Index(u32, Vec<(String, bool)>, Deps), // @F9 — index<T[keys]> B-tree (asc/desc, multi-key)
    /// An index towards other records. The second is [field name]
    Radix(u32, Vec<String>, Deps),
    /// A trie: a radix tree over ONE `text` key, answering exact lookup, key order
    /// and PREFIX.  The runtime twin of `Parts::Trie`.
    ///
    /// Separate from `Radix` because `spatial` is geometric — Morton interleave,
    /// bounding boxes, near/within/nearest — and none of that means anything for a
    /// word.  One key name, not a `Vec`, so a two-key trie is unrepresentable rather
    /// than rejected.  See doc/claude/plans/text-keyed-trie.md.
    Trie(u32, String, Deps),
    /// A hash table towards other records. The second is the hash function per [field name].
    Hash(u32, Vec<String>, Deps), // @F7 — hash<T[keys]> keyed collection
    /// A function reference allowing for closures. Argument types, result, and deps.
    /// The dep list tracks ownership of the closure record embedded in the fn-ref slot.
    Function(Vec<Type>, Box<Type>, Deps, ConstParams),
    /// A rewritten type into append statements (mostly Text or structures)
    Rewritten(Box<Type>),
    /// T1.1: stack-allocated fixed-arity compound type, e.g. `(integer, text)`.
    Tuple(Vec<Type>), // @F11 — tuples (anonymous fixed-arity)
    /// @PLN25 — a nullable wrapper over any base type (`τ?`). **Compile-time only:**
    /// `Optional(τ)` and `τ` share the same sentinel-based runtime layout (no wrapper
    /// alloc, no `__nullable` synth for scalars). Build it with [`Type::optional`] (kept
    /// idempotent — no `Optional(Optional)` — and normalising `Optional(Never|Null)`); read
    /// the bit with [`Type::peel_optional`]. A new variant — not a `nullable: bool` flag — so
    /// every exhaustive `match Type` is a COMPILE ERROR until it handles nullability (loud
    /// omission). See plans/25-nullable-sequences/scalar-optional-representation.md.
    Optional(Box<Type>),
}

/// What peeling a `?` off a return type means for the promotion pass.
///
/// The two peeled cases are NOT interchangeable, which is the whole point of naming them:
/// a nullable collection is delivered through the caller's buffer like its non-null twin,
/// while a nullable struct already has loft#896's `__nullable<S>` delivery and must keep
/// it. Both still owe the caller the same SIGNATURE fact — which parameter the returned
/// value borrows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetPeel {
    /// No `?` was peeled — the return type is the shape itself.
    None,
    /// A `?` was peeled off a shape the delivery machinery peels too (`Optional(Vector)`):
    /// the full promotion pass applies.
    Delivered,
    /// A `?` was peeled off a shape delivery does NOT peel (`Optional(Reference)`,
    /// `Optional(Enum)`): record the borrow the signature owes the caller, and make no
    /// placement decision — the shape already has a delivery, and a second one leaks.
    SignatureOnly,
}

/// Is this a keyed collection — `hash`, `sorted`, `index`, `radix` or `trie` — by its
/// base type.  `parser::vectors` names the shape and ownership questions built on it.
pub(crate) fn is_keyed(tp: &Type) -> bool {
    matches!(
        tp.base(),
        Type::Hash(_, _, _)
            | Type::Sorted(_, _, _)
            | Type::Index(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
    )
}

/// Does this type name any collection a `[…]` literal can build — keyed or vector?
///
/// Enforces @FR-Col-Store, whose store-backed set is exactly
/// `Parts::{Vector, Hash, Sorted, Radix, Trie}`.  Checklist #4 in
/// doc/claude/formal/IMPLEMENTATIONS.md: this is the `is_keyed` set plus `Vector`, and the
/// two differ by that one variant BY DESIGN — not a drifted copy of each other.
///
/// That "one variant" is the whole difference, which is why the `Vector` arm reads
/// `tp.base()` exactly as [`is_keyed`] does.  While it matched bare, the two predicates
/// disagreed on a second axis nothing documented: a `vector<τ>?` was the one collection this
/// answered "no" for, so `towards_set`'s collection interception — asked in PASS 1, before
/// any `!first_pass` route can claim the statement — let a nullable vector append fall
/// through to the generic operator lookup and be refused as *"No matching operator 'Add'"*.
pub(crate) fn is_collection(tp: &Type) -> bool {
    is_keyed(tp) || matches!(tp.peel_link(), Type::Vector(_, _))
}

impl Type {
    /// @PLN104 — renumber a FRAME-variable index (`from` → `to`) through every
    /// [`Deps`] this type carries, recursing into nested element / argument / return
    /// types.  Frame-space only (expression + variable-table types); the
    /// attribute-space `Definition.returned` must NOT be passed here.  Companion to
    /// the `Value`-tree walker (`Parser::renumber_frame_var`): together they move a
    /// variable's every reference — IR nodes AND embedded type deps — in tandem, which
    /// a `Function::swap_variables` needs so the body and the variable table stay in
    /// sync (loft-lang/loft#568; the `remap_var_deep`-only swap desynced the cref
    /// buffer's `Block.result` dep).
    pub fn renumber_frame_deps(&mut self, from: u16, to: u16) {
        match self {
            Type::Text(d)
            | Type::Reference(_, d)
            | Type::Enum(_, _, d)
            | Type::Sorted(_, _, d)
            | Type::Index(_, _, d)
            | Type::Radix(_, _, d)
            | Type::Trie(_, _, d)
            | Type::Hash(_, _, d) => d.renumber_frame(from, to),
            Type::Vector(inner, d) => {
                inner.renumber_frame_deps(from, to);
                d.renumber_frame(from, to);
            }
            // A fn type's OWN dep is caller-side (the closure / work-buffer note this
            // frame holds), so it renumbers.  Its `args` and `ret` are the CALLEE's
            // declared signature, which lives in DEF space — attribute indices — and a
            // caller's variable swap never relocates those: `Deps::renumber_frame`'s own
            // contract says applying it to an attr-space list corrupts it.  Descending
            // was inert in practice (measured: it changed nothing across 1210 corpus
            // scripts) and became a fault the moment the text-return promotion started
            // tagging that list correctly.
            Type::Function(_args, _ret, d, ..) => {
                d.renumber_frame(from, to);
            }
            Type::RefVar(inner) | Type::Rewritten(inner) | Type::Optional(inner) => {
                inner.renumber_frame_deps(from, to);
            }
            Type::Iterator(step, state, _) => {
                step.renumber_frame_deps(from, to);
                state.renumber_frame_deps(from, to);
            }
            Type::Tuple(items) => {
                for t in items {
                    t.renumber_frame_deps(from, to);
                }
            }
            // scalar / dep-free variants
            Type::Unknown(_)
            | Type::Null
            | Type::Void
            | Type::Never
            | Type::Integer(_)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Keys
            | Type::Routine(_) => {}
        }
    }

    /// @PLN25 — the idempotent `τ?` former. `Optional(Optional(τ)) → Optional(τ)`
    /// (N-Idem); `Optional(Never|Null) → Never|Null` (no junk optional over a non-value).
    /// Everything else becomes `Optional(Box::new(inner))`.
    /// The one home of @FR-N-Opt and @FR-N-Idem: every `τ` admits `?`, and the former is
    /// idempotent — a `τ??` cannot be built here, and the phase-0 census of @PLN153
    /// measured that no other route builds one over the corpus.
    pub fn optional(inner: Type) -> Type {
        match inner {
            Type::Optional(_) | Type::Never | Type::Null => inner,
            // `Rewritten` is a signal to the expression that parsed the value (built in place),
            // peeled where the value lands — so it stays OUTERMOST.  A branch joining `null`
            // with an in-place struct literal widened to `Optional(Rewritten(τ))`, which the
            // landing site's peel no longer reached.
            Type::Rewritten(t) => Type::Rewritten(Box::new(Type::optional(*t))),
            other => Type::Optional(Box::new(other)),
        }
    }

    /// @PLN25 — split a type into its base and whether it was `Optional`. The
    /// nullability-agnostic majority of `match Type` sites peel through this; only the
    /// discharge / store / cast checks (N-Store/N-Decl/N-Coal/N-Match) read the bool.
    ///
    /// `@FR-N-Shape` — this is that rule's HOME, and the sentence above is the rule: a SHAPE
    /// question answers alike for `τ` and `τ?`, a NULLABILITY question reads the bool.  The
    /// `Optional` VARIANT exists so an omission is a compile error, but that covers an
    /// EXHAUSTIVE `match Type` only — `matches!`, `if let` and a catch-all arm are where the
    /// guarantee does not fire, and `scripts/ir_walker_audit.py optional` counts them.
    pub fn peel_optional(&self) -> (&Type, bool) {
        match self {
            Type::Optional(inner) => (inner, true),
            other => (other, false),
        }
    }

    /// @FR-N-Store, (E-Truthy-1) — can a value read from a NON-nullable slot of this type be
    /// null?  The one home for the question every "this is never null" lint asks
    /// (`redundant-null-negation`, `redundant-null-check`, `redundant-coalesce`,
    /// `redundant-default-fallback`, `constant-condition`).
    ///
    /// Yes for every kind that spells absence IN BAND — a wide integer, `boolean`, `float`,
    /// `single`, `character`, `text` and an enum: `(N-Store)` lets a null into such a slot with
    /// a warning and the slot then holds it, and an overflow reaches a plain `integer` with no
    /// warning at all (@C85).  No for a declared narrow range (C127: an unfitting value takes
    /// the default) and for a dense record or a collection, whose slot has no room for absence
    /// and reads a record or an empty collection instead.
    #[must_use]
    pub fn non_null_slot_reads_null(&self) -> bool {
        match self {
            // Asked of a `τ?` the answer is trivially yes; spelled so the question is total.
            Type::Optional(_) => true,
            Type::Integer(spec) => spec.non_null_reads_null(),
            Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Text(_)
            | Type::Enum(..) => true,
            _ => false,
        }
    }

    /// `@FR-N-Shape` — the NULLABILITY question, spelled once: is this `τ?` as written?  A
    /// shape question peels ([`Self::base`]); a site that asks this one is asking about the
    /// bit, not the shape.
    #[must_use]
    pub fn is_optional(&self) -> bool {
        matches!(self, Type::Optional(_))
    }

    /// @PLN25 — the base type with any `Optional` wrapper removed (the agnostic peel).
    pub fn base(&self) -> &Type {
        self.peel_optional().0
    }

    /// `@FR-N-Coal` — the type a value of this one has once its absence is taken away: `base()`,
    /// also under the `Rewritten` marker [`Type::optional`] keeps outermost, which stays.
    #[must_use]
    pub fn present(&self) -> Type {
        let built = self.peel_rewritten();
        let there = built.base().clone();
        if std::ptr::eq(self, built) {
            there
        } else {
            Type::Rewritten(Box::new(there))
        }
    }

    /// The type's DATA SHAPE — `base()` with every `&` link peeled as well.
    ///
    /// @FR-C-Ref — a reference reads through to its referent, so a `&τ` is accepted
    /// wherever a `τ` is.  @FR-B-Ref-Uniform — a `&τ` variable is used EXACTLY like a `τ`
    /// variable, because the linkage lives in the TYPE and no operation is special-cased.
    /// Together they make this the question every site asks that wants to know *what a
    /// value IS* rather than *how it is reached*: the `&` records the route, never the
    /// shape.
    ///
    /// Reach for it in preference to `base()` at any site that discriminates on a
    /// CONTAINER kind — `Type::Vector`, the keyed collections, `Type::Reference(File)` —
    /// because such a site is asking the shape question, and a bare `matches!` against
    /// the un-peeled type silently answers "no" for every `&` spelling.  That miss is not
    /// hypothetical: it has now cost the whole `File` surface through a `&File`,
    /// and `insert` / `reverse` / `sort` / `reserve` / `sum` / `min_of` /
    /// `max_of` plus a keyed `+=` through a `&` parameter.
    ///
    /// The loop is a loop rather than one peel because the wrappers nest: a `&τ?` and a
    /// `&&τ` both reach the shape only by peeling until neither wrapper is on top.
    ///
    /// The `Rewritten` marker is peeled too: it says a literal was built in place (#319), a
    /// signal to the expression that parsed it and never part of the shape
    /// (`Type::unrewritten`).  A struct or variant literal carries it on the FIRST pass, so a
    /// shape test that did not peel it dispatched nowhere there — `(Vn { rs: 7 }) is Vn { rs }`
    /// left its capture list unparsed ("Expect token ;"), and a `match` on such a literal typed
    /// `void`.
    #[must_use]
    pub fn peel_link(&self) -> &Type {
        let mut tp = self.base();
        while let Type::RefVar(inner) | Type::Rewritten(inner) = tp {
            tp = inner.base();
        }
        tp
    }

    /// `@FR-N-Shape`'s NULLABILITY question asked through a `&` link: is this `τ?`, or a link to
    /// one?  [`Type::peel_link`] answers the SHAPE and reads through the `?`, so a site that
    /// accepts the shape and must refuse the `?` (`rev()` over a `sorted<…>?`, `@FR-I-NullSrc`)
    /// asks this first.
    #[must_use]
    pub fn link_nullable(&self) -> bool {
        match self {
            Type::Optional(_) => true,
            Type::RefVar(inner) | Type::Rewritten(inner) => inner.link_nullable(),
            _ => false,
        }
    }

    /// Is this a `&` parameter whose whole-value write-back INSTALLS a store the callee
    /// minted and DISPLACES whatever the caller's binding named?
    ///
    /// Every site that asks whether a `&` argument's store may be displaced by the call asks it
    /// here (`scopes::scan_args`, the return-buffer and nested-reference checks), so the answers
    /// cannot disagree: a site that said yes while another said no would either free a store
    /// belonging to a frame below or leak the fresh one — one home rather than several
    /// `matches!` arms, which is how the keyed kinds came to be missing.
    ///
    /// The set is every HEAP kind a binding can be repointed at: a struct, a struct-enum, a
    /// vector, and the five keyed collections.  A scalar is copied and a `&`-tuple's elements
    /// are stack values, so neither displaces a store.
    #[must_use]
    pub fn is_amp_rebindable_heap(&self) -> bool {
        let Type::RefVar(inner) = self else {
            return false;
        };
        matches!(
            inner.base(),
            Type::Reference(_, _)
                | Type::Enum(_, true, _)
                | Type::Vector(_, _)
                | Type::Hash(_, _, _)
                | Type::Sorted(_, _, _)
                | Type::Index(_, _, _)
                | Type::Radix(_, _, _)
                | Type::Trie(_, _, _)
        )
    }

    /// The type the return-buffer machinery should treat this return as (loft#938).
    ///
    /// `Optional(τ)` peels to `τ` for every shape that takes the buffer — a collection, a
    /// record, a record enum: the `?` is a compile-time marker over τ's own storage (C90), so a
    /// nullable return lays out exactly like the bare one and takes the same hidden `__retbuf`
    /// (`@FR-N-Road`, loft#1934).  A `null` answer is a value the caller reads, never a buffer
    /// it fails to receive.  Every other `Optional` stays wrapped.
    ///
    /// Gated on [`keys::nullable_ret_buffer`] (default on, `LOFT_NO_NULLABLE_RETBUF=1` turns it
    /// off): with the switch off this is the IDENTITY, and a nullable return takes no buffer.
    #[must_use]
    pub fn ret_promo_base(&self) -> &Type {
        self.buffered_payload().unwrap_or(self)
    }

    /// The `τ` a `τ?` return looks through its `?` to, when `τ` takes the buffer — `None` for
    /// every other type.  The one answer the peels below share, so "which shapes peel"
    /// cannot drift between them.
    fn buffered_payload(&self) -> Option<&Type> {
        match self {
            Type::Optional(inner)
                if crate::keys::nullable_ret_buffer()
                    && matches!(
                        inner.as_ref(),
                        Type::Vector(_, _) | Type::Reference(_, _) | Type::Enum(_, true, _)
                    ) =>
            {
                Some(inner)
            }
            _ => None,
        }
    }

    /// Does a function returning this type take the caller-allocated hidden `__retbuf`?
    ///
    /// One home for the three sites that reserve one — the signature, the between-passes
    /// sweep and a generic method's stub — so they cannot disagree on a function's arity.
    /// Read through [`ret_promo_base`](Self::ret_promo_base), so `τ?` answers as `τ` does.
    #[must_use]
    pub fn takes_ret_buffer(&self) -> bool {
        matches!(
            self.ret_promo_base(),
            Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
        )
    }

    /// How `ref_return` reads this return type: the heap shape whose DEPS it carries, and
    /// what peeling to reach it means.
    ///
    /// A `τ?` that takes the buffer ([`ret_promo_base`](Self::ret_promo_base)) is
    /// `Delivered`: its base is placed as τ's is.  A nullable KEYED return keeps its own
    /// delivery and is `SignatureOnly`.
    ///
    /// The SIGNATURE half is true whatever the delivery is: *does the returned value borrow a
    /// parameter, and which?* `fn get(b: Bag, k: text) -> Item? { b.items[k] }` hands back a
    /// view into `b` whether or not a `?` is wrapped around it, and losing it makes the CALLER
    /// type the result owned and free the caller's own record at scope exit.
    ///
    /// One function answers both halves, so "which shapes peel" and "did it peel" cannot
    /// drift apart the way two `matches!` did.
    #[must_use]
    pub fn ret_dep_shape(&self) -> (&Type, RetPeel) {
        match self {
            Type::Optional(_) if let Some(inner) = self.buffered_payload() => {
                (inner, RetPeel::Delivered)
            }
            Type::Optional(inner)
                if matches!(
                    inner.as_ref(),
                    Type::Reference(_, _) | Type::Enum(_, true, _)
                ) || is_keyed(inner) =>
            {
                (inner, RetPeel::SignatureOnly)
            }
            other => (other, RetPeel::None),
        }
    }

    /// Does [`ret_promo_base`](Self::ret_promo_base) peel a `?` off this return type?
    ///
    /// The companion to it, so a caller that must RE-WRAP after rebuilding the base asks the
    /// same question instead of re-deriving the rule. `false` whenever the switch is off.
    #[must_use]
    pub fn ret_promo_peels(&self) -> bool {
        self.buffered_payload().is_some()
    }

    /// This type with the `Rewritten` marker removed.
    ///
    /// `Rewritten(τ)` says a value was built in place (a struct literal constructed
    /// straight into its destination slot, #319) — it is a signal to the expression that
    /// PARSED it, not a type any slot can hold.  Once the value is stored anywhere it
    /// outlives that signal, so peel it before the type is recorded as a variable's, a
    /// vector element's, or a tuple member's.  Leaving it on makes every `matches!` over
    /// the type constructor miss (loft#943), which reads as an unsupported operation
    /// rather than a wrapper.
    #[must_use]
    pub fn unrewritten(&self) -> Type {
        self.peel_rewritten().clone()
    }

    /// The type under every `Rewritten` marker, borrowed — [`Type::unrewritten`] without the
    /// clone, for a site asked on every operator of a program, which must not allocate.
    #[must_use]
    pub fn peel_rewritten(&self) -> &Type {
        let mut t = self;
        while let Type::Rewritten(inner) = t {
            t = inner;
        }
        t
    }

    /// Whether this value wears the `Rewritten` marker — it was BUILT IN PLACE (a first-pass
    /// struct literal).  It is a fact about one expression: a join or an adopted expected type
    /// keeps it only when every input carries it (`joined_deps`, `with_deps_of`).
    #[must_use]
    pub fn built_in_place(&self) -> bool {
        match self {
            Type::Rewritten(_) => true,
            // `Type::optional` keeps the marker OUTERMOST, so a `τ?` never wears
            // it — and `unrewritten`, which the callers peel with, peels only the outside.
            Type::Optional(_) => false,
            _ => false,
        }
    }

    /// Pass-2 keystone, the `Type` twin of `Value::for_each_child`
    /// (STABILITY_PASS2.md): the ONE place that knows which `Type`
    /// variants carry child types.  Exhaustive on purpose — a new
    /// variant forces a decision here and every walker inherits it.
    pub fn for_each_child(&self, f: &mut impl FnMut(&Type)) {
        match self {
            Type::RefVar(t) | Type::Vector(t, _) | Type::Rewritten(t) | Type::Optional(t) => f(t),
            Type::Iterator(a, b, _) => {
                f(a);
                f(b);
            }
            Type::Function(args, ret, ..) => {
                args.iter().for_each(&mut *f);
                f(ret);
            }
            Type::Tuple(ts) => ts.iter().for_each(&mut *f),
            // Leaves — def-nr heads carry no child `Type`.
            Type::Unknown(_)
            | Type::Null
            | Type::Void
            | Type::Never
            | Type::Integer(_)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Text(_)
            | Type::Keys
            | Type::Enum(_, _, _)
            | Type::Reference(_, _)
            | Type::Routine(_)
            | Type::Sorted(_, _, _)
            | Type::Index(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
            | Type::Hash(_, _, _) => {}
        }
    }

    /// The SET twin of [`Type::for_each_child`]: rebuild this type with every child
    /// type replaced by `f(child)`.  Leaves come back unchanged.
    ///
    /// Exhaustive for the same reason its GET twin is — a new `Type` variant must
    /// force a decision here, so that a rewrite which descends a type tree cannot
    /// quietly stop at the variant nobody remembered.  Every hand-rolled descent this
    /// replaces knew a different subset: the two `substitute_type` twins knew four
    /// formers, the unifier knew one, and `Data::rewrite_type_opt` knew all seven —
    /// so a type variable under a `fn(T) -> T` was rewritten by one of them and left
    /// parametric by the others.
    ///
    /// `f` decides the LEAVES; this decides the SHAPE.  A caller that must also
    /// rewrite a leaf (`Reference(tv) ↦ C`) tests for it before recursing.
    #[must_use]
    pub fn map_children(&self, f: &mut impl FnMut(&Type) -> Type) -> Type {
        match self {
            Type::RefVar(t) => Type::RefVar(Box::new(f(t))),
            Type::Vector(t, deps) => Type::Vector(Box::new(f(t)), deps.clone()),
            Type::Rewritten(t) => Type::Rewritten(Box::new(f(t))),
            // `Type::optional` rather than the bare constructor: it is idempotent and
            // normalises `Optional(Never|Null)`, so mapping a `τ?` cannot mint a
            // double wrapper the rest of the compiler does not expect.
            Type::Optional(t) => Type::optional(f(t)),
            // BOTH halves of an iterator are mapped.  The state half mentions the same
            // type the step half does, and `retarget_parametric_coroutine_next` reads the
            // PAIR to decide a generator's yield channel — a step rewritten without its
            // state leaves the accessor on the 12-byte DbRef channel for an 8-byte scalar.
            Type::Iterator(a, b, k) => Type::Iterator(Box::new(f(a)), Box::new(f(b)), *k),
            Type::Function(args, ret, deps, consts) => Type::Function(
                args.iter().map(&mut *f).collect(),
                Box::new(f(ret)),
                deps.clone(),
                *consts,
            ),
            Type::Tuple(ts) => Type::Tuple(ts.iter().map(&mut *f).collect()),
            // Leaves — def-nr heads carry no child `Type`.
            Type::Unknown(_)
            | Type::Null
            | Type::Void
            | Type::Never
            | Type::Integer(_)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Text(_)
            | Type::Keys
            | Type::Enum(_, _, _)
            | Type::Reference(_, _)
            | Type::Routine(_)
            | Type::Sorted(_, _, _)
            | Type::Index(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
            | Type::Hash(_, _, _) => self.clone(),
        }
    }

    /// `[holder ↦ bound]` over this type — the one home for substituting a type variable (or
    /// an associated type) wherever it sits.  Every former descends through
    /// [`Type::map_children`], so `vector<T>`, `(T, T)`, `T?`, `iterator<T>` and `fn(T) -> T`
    /// are all reached, and a new former fails the build there rather than staying parametric.
    #[must_use]
    pub fn substitute(self, holder: u32, bound: &Type) -> Type {
        if let Some((payload, stored)) = bound.stored_element(holder) {
            return self.store_elements(payload, &stored);
        }
        match self {
            // `reference<X>` at a substituted `X` stays a POINTER: the marker lives in the
            // replaced reference's deps, and a record bound in its place keeps it — without
            // it `reference<Node<T>>?` in `Node<integer>` became an inline self field.
            Type::Reference(d, deps) if d == holder && deps.is_pointer_marker() => match bound {
                Type::Reference(b, _) => Type::Reference(*b, deps),
                Type::Optional(inner) => match inner.base() {
                    Type::Reference(b, _) => Type::Optional(Box::new(Type::Reference(*b, deps))),
                    _ => bound.clone(),
                },
                other => other.clone(),
            },
            Type::Reference(d, _) if d == holder => bound.clone(),
            // An open instance of a generic ENUM is `Enum(holder, …)`: it becomes the bound
            // instance and keeps its own form (@PLN165 D8).
            Type::Enum(d, mixed, deps) if d == holder => match bound.base() {
                Type::Reference(b, _) | Type::Enum(b, _, _) => Type::Enum(*b, mixed, deps),
                _ => bound.clone(),
            },
            // `T?` at a nullable bound is that bound, not `τ??` (@FR-N-Idem): the
            // wrapper is rebuilt through its idempotent former, which `map_children` is not.
            Type::Optional(inner) => Type::optional(inner.substitute(holder, bound)),
            other => other.map_children(&mut |c| c.clone().substitute(holder, bound)),
        }
    }

    /// The bound of the pair `(__nullable<S>, …)` by which an instance's bindings say how a list
    /// stores the `S?` its variable is bound to (`Data::element_bindings`): `payload` is `S`, or
    /// (`template`) the variable of the template the call stands in, whose list stores a holder.
    #[must_use]
    pub(crate) fn stored_element_rule(payload: u32, template: bool) -> Type {
        let record = Type::Reference(payload, Deps::none());
        Type::Rewritten(Box::new(if template {
            Type::optional(record)
        } else {
            record
        }))
    }

    /// The `S` of such a bound and the element a list stores `S?` as, where `wrapper` is what the
    /// bound is paired with; `None` for every other bound.  A type variable is never bound to a
    /// `Rewritten` type: the unifier strips the marker.
    #[must_use]
    pub(crate) fn stored_element(&self, wrapper: u32) -> Option<(u32, Type)> {
        let Type::Rewritten(rule) = self else {
            return None;
        };
        match rule.as_ref() {
            Type::Reference(record, _) => Some((*record, Type::Enum(wrapper, true, Deps::none()))),
            Type::Optional(var) => match var.as_ref() {
                Type::Reference(var, _) => Some((*var, Type::Reference(wrapper, Deps::none()))),
                _ => None,
            },
            _ => None,
        }
    }

    /// Is this bound such a rule?
    #[must_use]
    pub(crate) fn is_stored_element_rule(&self) -> bool {
        self.stored_element(0).is_some()
    }

    /// `@FR-L-Null-Tag` — this type with each `vector<S?>` in it spelled as it is stored:
    /// `stored` is the element that holds the `S?` of the record `payload`.
    #[must_use]
    pub(crate) fn store_elements(self, payload: u32, stored: &Type) -> Type {
        match self {
            Type::Vector(elem, deps) => match *elem {
                Type::Optional(inner)
                    if matches!(inner.as_ref(), Type::Reference(d, at)
                        if *d == payload && !at.is_pointer_marker()) =>
                {
                    let Type::Reference(_, at) = *inner else {
                        unreachable!("the guard read a record");
                    };
                    Type::Vector(Box::new(stored.with_deps(&at)), deps)
                }
                other => Type::Vector(Box::new(other.store_elements(payload, stored)), deps),
            },
            other => other.map_children(&mut |c| c.clone().store_elements(payload, stored)),
        }
    }

    /// Every `(holder, bound)` pair at once: a bound is never substituted again.  Where one
    /// pair's bound names another pair's holder — the variables of `Pair<V, K>` inside
    /// `Pair<K, V>`, `[K ↦ V, V ↦ K]` — [`Type::substitute_all`]'s fold turned `k: K` into
    /// `V` and back into `K` (@PLN165 D10).
    #[must_use]
    pub fn substitute_simultaneous(self, bindings: &[(u32, Type)]) -> Type {
        bindings
            .iter()
            .filter(|(_, b)| b.is_stored_element_rule())
            .fold(self.substitute_at_once(bindings), |t, (holder, rule)| {
                t.substitute(*holder, rule)
            })
    }

    fn substitute_at_once(self, bindings: &[(u32, Type)]) -> Type {
        let names = |(x, b): &&(u32, Type), h: u32| *x == h && !b.is_stored_element_rule();
        match self {
            Type::Optional(inner) => Type::optional(inner.substitute_at_once(bindings)),
            Type::Reference(h, _) | Type::Enum(h, _, _)
                if bindings.iter().any(|b| names(&b, h)) =>
            {
                let bound = bindings
                    .iter()
                    .find(|b| names(b, h))
                    .map_or(Type::Unknown(0), |(_, b)| b.clone());
                self.substitute(h, &bound)
            }
            other => other.map_children(&mut |c| c.clone().substitute_at_once(bindings)),
        }
    }

    /// [`Type::substitute`] for every `(holder, bound)` pair.  A bound that names another
    /// pair's holder (`A := B, B := A`, a generic calling one whose variables share its names)
    /// is not substituted again.
    #[must_use]
    pub fn substitute_all(self, bindings: &[(u32, Type)]) -> Type {
        let names_a_holder = |b: &Type| {
            b.any_node(
                &mut |t| matches!(t.base(), Type::Reference(d, _) if bindings.iter().any(|(h, _)| h == d)),
            )
        };
        if bindings.len() > 1 && bindings.iter().any(|(_, b)| names_a_holder(b)) {
            return self.substitute_simultaneous(bindings);
        }
        bindings
            .iter()
            .fold(self, |t, (holder, bound)| t.substitute(*holder, bound))
    }

    /// Pair this type's children with `other`'s, for a walk that descends TWO type
    /// trees at once — the unifier's shape of the question `for_each_child` answers
    /// for one tree.
    ///
    /// `None` when the two wear different formers, or the same former with a
    /// different arity: there is nothing to pair, and a caller that unifies reads
    /// that as *"these types do not relate"*.  A leaf pairs with anything and yields
    /// an empty list, so a caller distinguishes *"no children"* from *"no match"*.
    ///
    /// Exhaustive on the same principle as its siblings.
    pub fn zip_children<'a>(&'a self, other: &'a Type) -> Option<Vec<(&'a Type, &'a Type)>> {
        match (self, other) {
            (Type::RefVar(a), Type::RefVar(b))
            | (Type::Vector(a, _), Type::Vector(b, _))
            | (Type::Rewritten(a), Type::Rewritten(b))
            | (Type::Optional(a), Type::Optional(b)) => Some(vec![(&**a, &**b)]),
            (Type::Iterator(a1, a2, _), Type::Iterator(b1, b2, _)) => {
                Some(vec![(&**a1, &**b1), (&**a2, &**b2)])
            }
            (Type::Function(a_args, a_ret, ..), Type::Function(b_args, b_ret, ..)) => {
                (a_args.len() == b_args.len()).then(|| {
                    a_args
                        .iter()
                        .zip(b_args.iter())
                        .chain(std::iter::once((&**a_ret, &**b_ret)))
                        .collect()
                })
            }
            (Type::Tuple(a), Type::Tuple(b)) => {
                (a.len() == b.len()).then(|| a.iter().zip(b.iter()).collect::<Vec<_>>())
            }
            // A leaf pairs with anything: it has no children to disagree about, and
            // whether the two leaves are the same type is the caller's question.
            _ if !self.has_child_types() => Some(Vec::new()),
            // Same tree, different shape.
            _ => None,
        }
    }

    /// Does this type carry child types at all — the predicate
    /// [`Type::zip_children`] uses to tell a LEAF from a former that failed to pair.
    pub fn has_child_types(&self) -> bool {
        let mut any = false;
        self.for_each_child(&mut |_| any = true);
        any
    }

    /// Pre-order search: does `pred` hold on this type or any nested type?
    pub fn any_node(&self, pred: &mut impl FnMut(&Type) -> bool) -> bool {
        if pred(self) {
            return true;
        }
        let mut found = false;
        self.for_each_child(&mut |c| {
            if !found && c.any_node(pred) {
                found = true;
            }
        });
        found
    }

    /// Does this type mention definition `d_nr` anywhere — as a struct /
    /// enum reference, routine, keyed-collection record, or unresolved
    /// forward ref?  Unified from the parser's `type_contains_def` /
    /// `type_contains_tv` twins, whose hand-rolled descents missed the
    /// Tuple / Function / Iterator children that `substitute_type` DOES
    /// rewrite (the GET-side predicate had drifted behind the SET side).
    pub fn contains_def(&self, d_nr: u32) -> bool {
        self.any_node(&mut |t| {
            matches!(t,
                Type::Unknown(d)
                | Type::Enum(d, _, _)
                | Type::Reference(d, _)
                | Type::Routine(d)
                | Type::Sorted(d, _, _)
                | Type::Index(d, _, _)
                | Type::Radix(d, _, _) | Type::Trie(d, _, _)
                | Type::Hash(d, _, _) if *d == d_nr)
        })
    }

    /// Returns the dep list if this is a heap-allocated, store-backed type
    /// (Reference, Vector, struct-enum with is_ref=true, or any keyed
    /// collection: Sorted/Hash/Index/Radix — each `gen_set_first_keyed_null`
    /// allocates a fresh store via `OpDatabase` that needs scope-exit
    /// `OpFreeRef` cleanup).
    /// Use this instead of manual pattern matches to avoid forgetting an arm.
    ///
    /// `@FR-N-Shape` — through `base()`, because a `τ?` has `τ`'s storage and therefore
    /// `τ`'s store-lifetime question.  Four callers in `scopes.rs` peel by hand for exactly
    /// this reason; asking here is what makes a lowering that mints into
    /// a nullable local directly covered by existing rather than by the next walk.
    #[must_use]
    pub fn heap_dep(&self) -> Option<&Vec<u16>> {
        match self.base() {
            Type::Reference(_, dep)
            | Type::Vector(_, dep)
            | Type::Enum(_, true, dep)
            | Type::Sorted(_, _, dep)
            | Type::Hash(_, _, dep)
            | Type::Index(_, _, dep)
            | Type::Radix(_, _, dep)
            | Type::Trie(_, _, dep) => Some(dep),
            _ => None,
        }
    }

    /// The dep list this type carries, for a WRITE — reached through the dep-TRANSPARENT
    /// wrappers.
    ///
    /// `Optional` and `RefVar` do not change what a value aliases, which is why
    /// [`Type::depend`] reads through them and [`Type::with_deps`] writes through them.
    /// This is the third face of that one fact, the one a caller needs to REMOVE a dep,
    /// and it has to peel in lockstep with the other two: while it did not, a nullable
    /// heap local's dep could be read and set but never cleared, so `Function::make_independent`
    /// silently no-opped on `S?` and no `S?` could ever be made an owner — the store it
    /// held at scope exit had nobody to free it.
    ///
    /// `None` for a type that carries no dep list of its own. `Text` is deliberately
    /// absent: it is not in the set the remove side has ever acted on.
    pub fn deps_mut(&mut self) -> Option<&mut Deps> {
        match self {
            Type::RefVar(inner) | Type::Optional(inner) => inner.deps_mut(),
            // `Text` and `Function` are here because [`Self::depend`] READS a dep from both,
            // and a face that can be read and not cleared is a silent no-op at whichever site
            // asks the other question — the shape that once cost an `Optional` its free.  No caller
            // reaches them today: `Function::make_independent` was counted over the 881-file
            // corpus at **13 926 calls, none of them on a `Text` or `Function` variable**, and
            // twelve hand-written text / fn-ref shapes added none.  So the arms are inert now
            // and correct when a caller does arrive, which is the only ordering that does not
            // require someone to debug the no-op first.  `dep_faces_agree` is the gate.
            Type::Text(to)
            | Type::Function(_, _, to, ..)
            | Type::Reference(_, to)
            | Type::Enum(_, _, to)
            | Type::Vector(_, to)
            // Keyed collections carry a lifetime dep list too (`Sorted`/`Hash`/
            // `Index`/`Radix`'s last field). Without these arms `s = ns` left `s`
            // depending on `ns`, so scope analysis suppressed `s`'s own `OpFreeRef`
            // (treating it as a borrow) and deferred `ns`'s free.
            | Type::Sorted(_, _, to)
            | Type::Hash(_, _, to)
            | Type::Index(_, _, to)
            | Type::Radix(_, _, to)
            | Type::Trie(_, _, to) => Some(to),
            _ => None,
        }
    }

    /// True if this type owns a heap store (heap_dep is Some and dep is empty).
    #[must_use]
    pub fn is_heap_owned(&self) -> bool {
        self.heap_dep().is_some_and(Vec::is_empty)
    }

    /// The definition number for struct-like heap types (Reference or struct-enum).
    ///
    /// The one home for *"is this a heap RECORD?"* — the shape a plain whole-value bind
    /// copies (`@FR-B-Copy`), on both backends.  A site that spells `Type::Reference` bare
    /// instead answers "no" for a struct-enum and lets its bind alias.
    ///
    /// `@FR-N-Shape` — and through `base()` for the same reason one step further out: `S?` is
    /// `Optional(Reference(S))`, the same record behind a nullability marker, so a bind off a
    /// nullable local aliased where its dense twin copied.  That was cured at the
    /// local-to-local site by peeling AT the caller; the call-result and fn-ref-result sites
    /// were left bare, which is the drift this answers once.
    #[must_use]
    pub fn heap_def_nr(&self) -> Option<u32> {
        match self.base() {
            Type::Reference(d, _) | Type::Enum(d, true, _) => Some(*d),
            _ => None,
        }
    }

    #[must_use]
    pub fn is_unknown(&self) -> bool {
        if let Type::Vector(tp, _) = self {
            return tp.is_unknown();
        }
        matches!(self, Type::Unknown(_)) || matches!(self, Type::Reference(0, _))
    }

    /// Does an unresolved stub sit ANYWHERE in this type — under an `Optional`, a `RefVar`, a
    /// tuple member, a function's parameter?  [`Self::is_unknown`] answers only for the top and
    /// for a vector's element, which is the right question at a settledness guard (a wrapper
    /// over a stub is a type that has been WRITTEN, and must not be overwritten by a guess);
    /// this is the right question wherever a stub anywhere means "not yet decidable" — the
    /// pass-1 operator deferral, which used to read `Optional(Unknown)` as settled, resolve the
    /// operator against `unknown?`, and report *"No matching operator"* for a forward-declared
    /// alias that pass 2 would have resolved (@PLN153 phase 0).  Walks the keystone, so a new
    /// `Type` variant is covered here by construction.
    pub fn has_unknown(&self) -> bool {
        if self.is_unknown() {
            return true;
        }
        let mut found = false;
        self.for_each_child(&mut |c| found |= c.has_unknown());
        found
    }

    /// Does [`Self::without_deps`] change this type — does it carry a dependency list anywhere it
    /// strips one?  The same arms, asked without building the stripped copy, so a caller that
    /// strips many types (`Function::strip_carried_deps`, every local on every pass 2) allocates
    /// only for the ones that carry a list.
    #[must_use]
    pub fn carries_deps(&self) -> bool {
        match self {
            Type::Text(d)
            | Type::Reference(_, d)
            | Type::Enum(_, _, d)
            | Type::Index(_, _, d)
            | Type::Radix(_, _, d)
            | Type::Trie(_, _, d)
            | Type::Hash(_, _, d)
            | Type::Sorted(_, _, d)
            | Type::Function(_, _, d, _) => !d.is_empty(),
            Type::Vector(t, d) => !d.is_empty() || t.carries_deps(),
            Type::RefVar(t) | Type::Optional(t) => t.carries_deps(),
            Type::Tuple(elems) => elems.iter().any(Type::carries_deps),
            _ => false,
        }
    }

    /// The same type with every dep list emptied — an OWNED reading of the shape.
    ///
    /// For a type used as a HINT (what shape is expected here?) rather than as a
    /// place. A hint is copied out of `Definition.returned` or an attribute typedef,
    /// so its deps are ATTRIBUTE indices; any caller that reads them as caller frame
    /// variables silently borrows from an unrelated local. The shape is
    /// the only part of a hint that means anything, so this keeps exactly that.
    #[must_use]
    pub fn without_deps(&self) -> Type {
        match self {
            Type::Text(_) => Type::Text(Deps::none()),
            Type::Reference(t, _) => Type::Reference(*t, Deps::none()),
            Type::Enum(t, is_ref, _) => Type::Enum(*t, *is_ref, Deps::none()),
            Type::Index(t, keys, _) => Type::Index(*t, keys.clone(), Deps::none()),
            Type::Radix(t, keys, _) => Type::Radix(*t, keys.clone(), Deps::none()),
            Type::Trie(t, key, _) => Type::Trie(*t, key.clone(), Deps::none()),
            Type::Hash(t, keys, _) => Type::Hash(*t, keys.clone(), Deps::none()),
            Type::Sorted(t, keys, _) => Type::Sorted(*t, keys.clone(), Deps::none()),
            Type::Vector(t, _) => Type::Vector(Box::new(t.without_deps()), Deps::none()),
            Type::Function(params, ret, _, consts) => {
                Type::Function(params.clone(), ret.clone(), Deps::none(), *consts)
            }
            Type::RefVar(tp) => Type::RefVar(Box::new(tp.without_deps())),
            Type::Optional(tp) => Type::optional(tp.without_deps()),
            Type::Tuple(elems) => Type::Tuple(elems.iter().map(Type::without_deps).collect()),
            _ => self.clone(),
        }
    }

    /**
    Return the same type but with an additional variable in the dependency list.
    # Panics
    When this extra variable doesn't exist.
    */
    #[must_use]
    /// Rebase this type's borrow onto frame var `on`.
    ///
    /// H2 finding (DEPS_INVENTORY § findings): the original per-arm bodies
    /// carried a dead merge guard — `let mut v = vec![on]; if !v.contains(&on)
    /// { v.append(&mut dep.clone()) }` can never append (`v` always contains
    /// `on`), so `depending()` has ALWAYS meant "deps := [on]" (replace, not
    /// extend); the `Index` arm would even have double-appended had it ever
    /// run.  This rewrite keeps the replace semantics and deletes the fossil.
    /// Every caller passes a frame var (the assert has always rejected the
    /// `u16::MAX` markers).
    pub fn depending(&self, on: u16) -> Type {
        assert_ne!(on, u16::MAX, "Unknown depended on variable");
        self.with_deps(&Deps::frame1(on))
    }

    /// The same type carrying `deps` as ITS OWN borrow list — the one place that
    /// says which variants hold a dep list, so [`Type::depending`] and the branch
    /// join below cannot drift apart about it.
    ///
    /// SHALLOW: a vector's ELEMENT type is left alone, because a container's own
    /// borrow and its elements' are different axes ([`Type::without_deps`] is the
    /// deep, hint-shaped rule and stays separate for that reason).  `Optional` and
    /// `RefVar` are dep-transparent — deps are a lifetime property and a
    /// nullability marker does not change what a value aliases (without this an
    /// `Optional` borrow such as `e = v[i]` under DN1 loses its dep and the deps
    /// pass reads it as OWNING).  A `Tuple` has no list of its own, so the deps
    /// spread to its elements, where [`Type::depend`] unions them back.
    #[must_use]
    pub fn with_deps(&self, deps: &Deps) -> Type {
        let v = deps.clone();
        match self {
            Type::Text(_) => Type::Text(v),
            Type::Reference(t, _) => Type::Reference(*t, v),
            Type::Enum(t, is_ref, _) => Type::Enum(*t, *is_ref, v),
            Type::Index(t, keys, _) => Type::Index(*t, keys.clone(), v),
            Type::Radix(t, keys, _) => Type::Radix(*t, keys.clone(), v),
            Type::Trie(t, key, _) => Type::Trie(*t, key.clone(), v),
            Type::Hash(t, keys, _) => Type::Hash(*t, keys.clone(), v),
            Type::Sorted(t, keys, _) => Type::Sorted(*t, keys.clone(), v),
            Type::Vector(t, _) => Type::Vector(t.clone(), v),
            Type::Function(params, ret, _, consts) => {
                Type::Function(params.clone(), ret.clone(), v, *consts)
            }
            Type::RefVar(tp) => Type::RefVar(Box::new(tp.with_deps(deps))),
            Type::Optional(tp) => Type::optional(tp.with_deps(deps)),
            Type::Tuple(elems) => Type::Tuple(elems.iter().map(|e| e.with_deps(deps)).collect()),
            _ => self.clone(),
        }
    }

    /// What this type BORROWS, looking through the `Rewritten` marker.
    ///
    /// `Rewritten` records that the expression was built in place — a fact about
    /// its construction, not about what it aliases — so a borrow question must
    /// see past it (loft#943 makes the same distinction for signatures).
    #[must_use]
    pub fn borrow_deps(&self) -> Option<Deps> {
        match self {
            Type::Rewritten(inner) => inner.borrow_deps(),
            other => other.deps_ref().cloned(),
        }
    }

    /// [`Type::with_deps`] through a `Rewritten` wrapper, which it preserves.
    #[must_use]
    pub(crate) fn rewrap_deps(&self, deps: &Deps) -> Type {
        match self {
            Type::Rewritten(inner) => Type::Rewritten(Box::new(inner.rewrap_deps(deps))),
            other => other.with_deps(deps),
        }
    }

    /// This type's SHAPE carrying what `src` borrows (loft#978).
    ///
    /// For the places that take an EXPECTED type from their context and hand it
    /// back as the value's type.  An expected type says what shape belongs here;
    /// it cannot say what the value in hand aliases, because it was written
    /// before that value existed.  Adopting it whole silently republishes some
    /// other expression's borrow list — which is how an `if` arm came to carry
    /// its SIBLING's deps.  `src` carrying no dep list at all leaves this type
    /// alone (a diverging or scalar tail has no borrow to state).
    #[must_use]
    pub fn with_deps_of(&self, src: &Type) -> Type {
        // Nor can it say how that value was BUILT: `Rewritten` (built in place) belongs to the
        // value in hand, so an arm beside a struct-literal sibling is not a literal itself.
        // Adopted, the marker hid the arm's borrow from the record-return delivery on pass 1
        // (see `joined_deps`).
        if self.built_in_place() && !src.built_in_place() {
            return self.unrewritten().with_deps_of(src);
        }
        match src.borrow_deps() {
            Some(d) => self.rewrap_deps(&d),
            None => self.clone(),
        }
    }

    /// This type carrying `src`'s deps MEMBER BY MEMBER — the tuple-aware
    /// [`Self::with_deps_of`].
    ///
    /// A tuple has no dep list of its own, so `with_deps_of` cannot reach one and the
    /// tuple-shaped way to say *"the declared type says the SHAPE, the value in hand says
    /// what it owns"* is to pair the members up.  Giving every member the UNION instead says
    /// something weaker and loses a fact: which work-ref backs which member.  That pairing is
    /// what every store-lifetime decision about a single member reads
    /// (`scopes::tuple_member_backing`), and the union cannot be taken apart again — a `text`
    /// member contributes a dep without being a heap leaf, so counting back to the member a
    /// dep belongs to is wrong in both directions.
    ///
    /// Falls back to `with_deps_of` wherever the two are not tuples of the same arity: there
    /// is no pairing to make, and the deps still reach the members through
    /// [`Self::with_deps`].
    #[must_use]
    pub fn with_member_deps_of(&self, src: &Type) -> Type {
        match self {
            Type::RefVar(tp) => Type::RefVar(Box::new(tp.with_member_deps_of(src))),
            Type::Optional(tp) => Type::optional(tp.with_member_deps_of(src)),
            Type::Tuple(mine) => match src.base() {
                Type::Tuple(theirs) if mine.len() == theirs.len() => Type::Tuple(
                    mine.iter()
                        .zip(theirs)
                        .map(|(m, t)| m.with_member_deps_of(t))
                        .collect(),
                ),
                _ => self.with_deps_of(src),
            },
            other => other.with_deps_of(src),
        }
    }

    /// This type widened to borrow whatever EITHER side borrows — the type-level
    /// half of a branch join (loft#978).
    ///
    /// An `if`/`match` arm that yields a fresh record and one that yields a view
    /// into a container deliver the SAME local, and which one ran is a run-time
    /// fact.  Taking one arm's deps therefore under-states what the value can
    /// alias, and an empty dep list is read as owned — so the local was freed at
    /// scope exit and took the container's record with it.  The union is the
    /// conservative reading that no arm can contradict: it can only keep a store
    /// alive longer than one arm needed, never free one another arm still holds.
    ///
    /// `other` must carry only what that arm borrows from OUTSIDE itself — a dep naming
    /// a variable the arm's own body defines is that arm's OWNERSHIP marker (an `[]`
    /// literal types as a dep on the `__vdb_N` it just minted), and importing one here
    /// would tell the return machinery this value views a local. `Parser::arm_join_type`
    /// is what strips them; `self` is kept whole, because its own marker is how the
    /// result carries what IT owns.
    #[must_use]
    pub fn joined_deps(&self, other: &Type) -> Type {
        // `Rewritten` (built in place) is true of a join only when it is true of every arm.
        // Kept from a struct-literal first arm, it hid the join's borrow list from the
        // record-return delivery (`heap_def_nr` peels `Optional` only), so `if c { S { … } }
        // else { s }` published its parameter borrow a pass late, and its callers lowered
        // differently from `if c { s } else { S { … } }` with the same signature
        // (`(O-Move)`, `(O-Deps)`).
        if self.built_in_place() != other.built_in_place() {
            return self.unrewritten().joined_deps(&other.unrewritten());
        }
        // A tuple carries no list of its own — join element-wise, where the deps live.
        if let (Type::Tuple(a), Type::Tuple(b)) = (self, other)
            && a.len() == b.len()
        {
            return Type::Tuple(a.iter().zip(b).map(|(x, y)| x.joined_deps(y)).collect());
        }
        // Nothing to merge, or nowhere on this shape to put it.
        let (Some(mine), Some(theirs)) = (self.borrow_deps(), other.borrow_deps()) else {
            return self.clone();
        };
        if theirs.is_empty() {
            return self.clone();
        }
        self.rewrap_deps(&mine.union(&theirs))
    }

    #[must_use]
    /// The dependency list AS TAGGED (`Deps`) — `None` for dep-less
    /// variants; recurses through `RefVar`.  A `Tuple` has no single list
    /// (its deps are the union of its elements'); use [`Type::depend`]
    /// for the flattened, tag-erased union.
    pub fn deps_ref(&self) -> Option<&Deps> {
        match self {
            Type::Text(dep)
            | Type::Reference(_, dep)
            | Type::Index(_, _, dep)
            | Type::Radix(_, _, dep)
            | Type::Trie(_, _, dep)
            | Type::Hash(_, _, dep)
            | Type::Sorted(_, _, dep)
            | Type::Enum(_, _, dep)
            | Type::Vector(_, dep)
            | Type::Function(_, _, dep, ..) => Some(dep),
            // @PLN25 — `Optional` is dep-transparent (see `depending`).
            Type::RefVar(tp) | Type::Optional(tp) => tp.deps_ref(),
            _ => None,
        }
    }

    /// `self.depend().is_empty()` without building the list: the same variants, the same
    /// `Optional`/`&` transparency and a tuple's union of its members.  The ownership
    /// predicates ask it of every bind the scope pass meets, where the list was built only to be
    /// found empty.
    #[must_use]
    pub fn has_no_deps(&self) -> bool {
        match self {
            Type::Text(dep)
            | Type::Reference(_, dep)
            | Type::Index(_, _, dep)
            | Type::Radix(_, _, dep)
            | Type::Trie(_, _, dep)
            | Type::Hash(_, _, dep)
            | Type::Sorted(_, _, dep)
            | Type::Enum(_, _, dep)
            | Type::Vector(_, dep)
            | Type::Function(_, _, dep, ..) => dep.is_empty(),
            Type::RefVar(tp) | Type::Optional(tp) => tp.has_no_deps(),
            Type::Tuple(elems) => elems.iter().all(Type::has_no_deps),
            _ => true,
        }
    }

    #[must_use]
    /// The single fact @FR-O-Deps names: every store-lifetime decision — free placement,
    /// adopt-vs-copy, move-vs-clone, drop — reads THIS, and re-deriving any of them from a
    /// codegen condition instead is what that rule calls the bug.  Both backends read it,
    /// which is @FR-O-NoDiverge.
    pub fn depend(&self) -> Vec<u16> {
        let mut v = Vec::new();
        match self {
            Type::Text(dep)
            | Type::Reference(_, dep)
            | Type::Index(_, _, dep)
            | Type::Radix(_, _, dep)
            | Type::Trie(_, _, dep)
            | Type::Hash(_, _, dep)
            | Type::Sorted(_, _, dep)
            | Type::Enum(_, _, dep)
            | Type::Vector(_, dep)
            | Type::Function(_, _, dep, ..) => v.append(&mut dep.clone()),
            // @PLN25 — `Optional` is dep-transparent (see `depending`).
            Type::RefVar(tp) | Type::Optional(tp) => return tp.depend(),
            // P197: a tuple's effective dependencies are the union of
            // its elements'.  Dedup to keep the vector compact.
            Type::Tuple(elems) => {
                for e in elems {
                    for d in e.depend() {
                        if !v.contains(&d) {
                            v.push(d);
                        }
                    }
                }
            }
            _ => {}
        }
        v
    }

    #[must_use]
    pub fn content(&self) -> Type {
        match self {
            Type::Index(tp, _, dep)
            | Type::Radix(tp, _, dep)
            | Type::Trie(tp, _, dep)
            | Type::Hash(tp, _, dep)
            | Type::Sorted(tp, _, dep) => Type::Reference(*tp, dep.clone()),
            Type::Vector(tp, _) => *tp.clone(),
            // `Optional(τ)` shares τ's storage (@FR-L-Null), so a nullable collection holds
            // exactly what the bare one holds.  Answering `Unknown` instead leaves a literal
            // with no element hint — which a `vector` survives, because its elements retype
            // it, and a KEYED collection cannot, because the key has nowhere to come from.
            Type::RefVar(tp) | Type::Optional(tp) => tp.content(),
            _ => Type::Unknown(0),
        }
    }

    /// Do these two types belong to the same KIND — *not* are they the same type.
    ///
    /// Any two `Reference`s are "same" here whatever struct they name, and likewise any
    /// two `Enum`s or `Vector`s; only the outer constructor is compared. That is what
    /// callers asking "is this the same shape of thing" want, and it is a trap for
    /// callers asking "may this binding hold that value" — the loop-variable
    /// reuse check once asked with `is_same`, so `for r in as_a { … } for r in as_b { … }`
    /// over two different structs passed, and the second loop then read B's records
    /// through A's layout with no diagnostic and no crash.
    ///
    /// **Use [`Type::is_equal`] for type IDENTITY** — it compares the struct a
    /// `Reference` names and the element of a `Vector`, while still ignoring the
    /// differences that are not type differences (integer ranges, text deps, fn-ref
    /// capture lists).
    #[must_use]
    pub fn is_same(&self, other: &Type) -> bool {
        // Two `Type::Function`s compare by SHAPE (params + return),
        // ignoring the dep list — a fn-ref's dep list records which closure
        // vars it captured, which differs per binding site, so a raw `==`
        // wrongly reports two structurally-identical fn-refs as different
        // (e.g. the loop-var reuse check fired on `for f in a {…}` then
        // `for f in b {…}` even though both are `fn(integer)->integer`).
        if let (Type::Function(sp, sr, _, sc), Type::Function(op, or, _, oc)) = (self, other) {
            return sc.ret_ref() == oc.ret_ref()
                && sp.len() == op.len()
                && sp.iter().zip(op.iter()).all(|(a, b)| a.is_equal(b))
                && sr.is_equal(or);
        }
        // `Optional(τ)` is a COMPILE-TIME wrapper over the same runtime layout, so two
        // nullables are the same kind exactly when their bases are. Peel it, or every
        // dep-ignoring rule below becomes unreachable for a `τ?`: derived `==` on the
        // wrapper compares the INNER deps, so a `text?` handed back through a local and
        // one returned straight from a call read as different types — with the same
        // name, which is how it presents (*"cannot unify: text? and text?"*).
        //
        // Peeled on BOTH sides only. A `τ?` and a bare `τ` stay different kinds, which
        // is the whole of DN1: one admits null and the other refuses it.
        if let (Type::Optional(s), Type::Optional(o)) = (self, other) {
            return s.is_same(o);
        }
        self == other
            || (matches!(self, Type::Enum(_, _, _)) && matches!(other, Type::Enum(_, _, _)))
            || (matches!(self, Type::Reference(_, _)) && matches!(other, Type::Reference(_, _)))
            || (matches!(self, Type::Vector(_, _)) && matches!(other, Type::Vector(_, _)))
            || (matches!(self, Type::Integer(_)) && matches!(other, Type::Integer(_)))
            || (matches!(self, Type::Text(_)) && matches!(other, Type::Text(_)))
            || (matches!(self, Type::Iterator(..)) && matches!(other, Type::Iterator(..)))
    }

    /// `@FR-I-Break` — a cursor type written with `#break`: the parameter it types may end
    /// the loop walking it.
    #[must_use]
    pub fn declares_break(&self) -> bool {
        matches!(self.peel_link().base(), Type::Iterator(_, _, k) if k.has(CursorKeeps::BREAK))
    }

    /// `@FR-I-Keep` — what a cursor of this type keeps (none for anything else).
    #[must_use]
    pub fn cursor_keeps(&self) -> CursorKeeps {
        match self.peel_link().base() {
            Type::Iterator(_, _, k) => *k,
            _ => CursorKeeps::NONE,
        }
    }

    #[must_use]
    pub fn is_equal(&self, other: &Type) -> bool {
        // `Rewritten(T)` is a marker on a variable that has been rewritten
        // into append statements; semantically the type is still T.  Compare
        // through the wrapper so a `vector<T>` LHS matches a `vector<T>` RHS
        // even when only one side carries the marker.
        if let Type::Rewritten(inner) = self {
            return inner.is_equal(other);
        }
        if let Type::Rewritten(inner) = other {
            return self.is_equal(inner);
        }
        match (self, other) {
            (Type::RefVar(s), Type::RefVar(o)) => return s.is_equal(o),
            (Type::Enum(s, s_tp, _), Type::Enum(o, o_tp, _)) => return *s == *o && *s_tp == *o_tp,
            (Type::Reference(r, _), Type::Reference(o, _)) => return r == o,
            (Type::Vector(r, _), Type::Vector(o, _)) => {
                return r.is_equal(o) && r.same_element_storage(o);
            }
            (Type::Hash(r, rf, _), Type::Hash(o, of, _))
            | (Type::Radix(r, rf, _), Type::Radix(o, of, _)) => return r == o && rf == of,
            (Type::Trie(r, rf, _), Type::Trie(o, of, _)) => return r == o && rf == of,
            (Type::Sorted(r, rf, _), Type::Sorted(o, of, _))
            | (Type::Index(r, rf, _), Type::Index(o, of, _)) => return r == o && rf == of,
            // `@FR-I-Keep` — a binding may declare what a generator keeps, so the attributes
            // are not part of an iterator's identity here; an argument is checked against the
            // parameter's apart (`Parser::refuse_missing_keeps`).
            (Type::Iterator(s, si, _), Type::Iterator(o, oi, _)) => {
                return s.is_equal(o) && si.is_equal(oi);
            }
            // A parameter's `#break` is a hidden flag in the call, so two function types agree
            // on it exactly (`@FR-I-Break`).
            (Type::Function(sp, sr, _, sc), Type::Function(op, or, _, oc)) => {
                return sc.ret_ref() == oc.ret_ref()
                    && sp.len() == op.len()
                    && sp
                        .iter()
                        .zip(op.iter())
                        .all(|(a, b)| a.is_equal(b) && a.declares_break() == b.declares_break())
                    && sr.is_equal(or);
            }
            // A `τ?` is the same type as another `τ?` when the types it wraps are the same
            // type.  Derived `==` on the wrapper compares the INNER's deps, so one `Ps?`
            // handed back through a local and another returned straight from a call read as
            // two different types — with the same name, since the renderer omits deps
            // (*"cannot change type from `fn(integer) -> Ps?` to `fn(integer) -> Ps?`"*).
            // [`Self::is_same`] has carried this peel for exactly that presentation.
            //
            // Restricted to inners that CARRY deps, and that restriction is the whole of it:
            // a scalar has none, so for it derived `==` is comparing the SPEC, and an
            // integer's spec is its WIDTH — which this routine deliberately collapses
            // (loft#663, the width is layout-bearing).  Peeling scalars made `u8?` and a
            // wider `integer?` one type and lost the implicit narrowing check with them.
            (Type::Optional(s), Type::Optional(o))
                if s.deps_ref().is_some() && o.deps_ref().is_some() =>
            {
                return s.is_equal(o);
            }
            // T1.7: tuple equality ignores `not_null` on Integer elements (runtime type is same).
            (Type::Tuple(se), Type::Tuple(oe)) => {
                return se.len() == oe.len()
                    && se.iter().zip(oe.iter()).all(|(a, b)| a.is_equal(b));
            }
            _ => {}
        }
        self == other
            || (matches!(self, Type::Integer(_)) && matches!(other, Type::Integer(_)))
            || (matches!(self, Type::Text(_)) && matches!(other, Type::Text(_)))
    }

    /// Do two types occupy the SAME bytes when they are the ELEMENT
    /// of a vector?  In a register an `integer` and a `u8` are one type, which
    /// is why [`Self::is_equal`] compares two scalar integers by kind alone.
    /// In a vector they are not: the element width IS the stride, so handing a
    /// `vector<integer>` to a `vector<u8>` parameter re-reads each 8-byte
    /// element as eight 1-byte ones — silently, since the element COUNT is
    /// stored and still agrees.
    ///
    /// Two integer elements are one storage when their BYTES mean the same values: the same
    /// nullability and width, as the storage home derives them (`Data::narrow_vector_element`
    /// — a null code is reserved for a `τ?` element only), and below 8 bytes the same encoding
    /// base, since a narrow element is stored as `value - part_min`.  So `u8` and
    /// `integer limit(0, 255)` are one storage, `limit(100, 355) size(1)` is not `u8` although
    /// both are one byte, and every 8-byte element is stored raw and is one storage whatever
    /// range it declares (`@FR-C-Refl` decided on storage — D-types-26).
    #[must_use]
    pub fn same_element_storage(&self, other: &Type) -> bool {
        match (self.base(), other.base()) {
            (Type::Integer(a), Type::Integer(b)) => {
                let (a_null, b_null) = (
                    matches!(self, Type::Optional(_)),
                    matches!(other, Type::Optional(_)),
                );
                let (a_w, b_w) = (a.byte_width(a_null), b.byte_width(b_null));
                a_null == b_null
                    && a_w == b_w
                    && (a_w >= 8 || a.part_min(a_w, a_null) == b.part_min(b_w, b_null))
            }
            (Type::Vector(a, _), Type::Vector(b, _)) => a.same_element_storage(b),
            // A tuple element stores its members INLINE at their own widths (`(u8, u8)` is
            // two bytes, `(integer, integer)` sixteen), so two tuples are one layout only
            // when every member is.
            (Type::Tuple(a), Type::Tuple(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b.iter())
                        .all(|(x, y)| x.same_element_storage(y))
            }
            _ => true,
        }
    }

    #[must_use]
    pub fn size(&self, nullable: bool) -> u8 {
        // @PLN25 slice (b): `Optional(τ)` shares its base's storage width — peel the marker.
        if let Type::Integer(spec) = self.base() {
            // H6: derive from the ONE range→width home so the field WRITE width
            // (this, via `set_field_check`) cannot drift from the READ width
            // (`IntegerSpec::byte_width`, via `get_val`).  Honours the value
            // range only — `forced_size` is handled by the callers (they check
            // the alias size before reaching here), matching the prior contract.
            spec.range_to_width(nullable)
        } else {
            0
        }
    }

    /// The type the way the PROGRAM writes it — for a diagnostic a user has to act on.
    ///
    /// Identical to [`Type::name`] everywhere except the keyed collections, whose key list
    /// `name` renders with `{:?}`: `index<Rec,[("id", true)]>` for what the source spells
    /// `index<Rec[id]>`.  A `reduce` refusal naming its accumulator type is what
    /// put that string in front of a user; an earlier refusal worked around it by naming
    /// only the KIND.
    ///
    /// Kept SEPARATE from `name` rather than fixing it in place, and that separation is the
    /// whole point: `name` is not a renderer, it is the SCHEMA KEY.  `typedef.rs`'s wrapper
    /// types are built from it (`main_vector<…>`) and `state` looks stores up by it
    /// (`self.database.name(&tp.name(data))`), so re-spelling a keyed type there re-IDENTIFIES
    /// it — generated `init()` replays a different type order and the emitted Rust references
    /// a temp no line binds (rustc E0425).  Two jobs, two
    /// functions: `name` answers "which type is this?", this answers "what did they write?".
    #[must_use]
    pub fn source_name(&self, data: &Data) -> String {
        self.render(data, true)
    }

    /// Which type is this?  The SCHEMA KEY, not a renderer — see [`Type::source_name`] for
    /// the user-facing spelling and for what changing this one breaks.
    #[must_use]
    pub fn name(&self, data: &Data) -> String {
        self.render(data, false)
    }

    /// The ONE type renderer; `source` picks which of the two jobs above it is doing.
    ///
    /// The two spellings differ at the keyed collections and nowhere else, which is what
    /// makes a single body with one flag the honest shape.  Held apart as two match
    /// statements they drifted three times — and never at a
    /// keyed arm, always at a CONSTRUCTOR that had not learned to recurse: `source_name`
    /// grew arms for `Optional` and `&`, so `hash<It[k]>?` read right, while a
    /// `fn(&hash<It[k]>)` still fell to a catch-all that rendered its parameters through the
    /// schema key.  Here the recursion carries `source` with it, so a type is spelled one
    /// way all the way down and a constructor cannot be forgotten — the arm either recurses
    /// or it is a leaf, and a leaf reads the same under both jobs.
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per form of `Type`, each recursing into what it holds"
    )]
    fn render(&self, data: &Data, source: bool) -> String {
        /// `-` marks a descending field; `parse_fields` stores ascending as `true`.
        fn ordered(keys: &[(String, bool)]) -> String {
            keys.iter()
                .map(|(k, asc)| if *asc { k.clone() } else { format!("-{k}") })
                .collect::<Vec<_>>()
                .join(", ")
        }
        match self {
            Type::Optional(tp) => format!("{}?", tp.render(data, source)),
            Type::Rewritten(tp) => tp.render(data, source),
            Type::RefVar(tp) => format!("&{}", tp.render(data, source)),
            // A type-variable placeholder is the fifth arm where the two jobs differ, and it
            // differs in BOTH directions.  The DIAGNOSTIC names the variable the reader wrote:
            // two headers may both write `T` and bind different placeholders, so the second is
            // minted as `T#2`, which the source cannot write.  The KEY may not take that
            // spelling — `Data::type_var_spelling`'s contract is that "the internal name stays
            // the key everything else looks up", and the collapse erases exactly the
            // distinction a key exists to make.  It also erases the line between a placeholder
            // and a USER type of the same name, which is the sharper half: a generic header's
            // `vector<T>` and a program's `struct T { … }` both keyed `main_vector<T>`, so the
            // program's vector resolved the TEMPLATE's wrapper and every record-level walk read
            // its elements at the placeholder's layout.  The key therefore takes
            // the `__typevar_` row spelling `typedef.rs` already mints for the placeholder's
            // runtime row — one escape, for one reason, so the def table and the type table
            // name a placeholder the same way.
            Type::Enum(t, _, _) | Type::Reference(t, _)
                if data.is_type_var_placeholder(*t) && source =>
            {
                Data::type_var_spelling(&data.def(*t).name).to_string()
            }
            Type::Enum(t, _, _) | Type::Reference(t, _) if data.is_type_var_placeholder(*t) => {
                format!(
                    "{}{}",
                    crate::database::TYPEVAR_ROW_PREFIX,
                    data.def(*t).name
                )
            }
            // An instance of a generic struct (@PLN165 D3/D5) is SHOWN as its template applied to
            // its arguments, each spelled as the reader wrote it — `Box<T>` for the open
            // instance keyed `Box<T#5>`, `Box<u8>` where the key carries the width.  The key
            // keeps the def name.
            Type::Reference(t, _) | Type::Enum(t, _, _)
                if source && data.def(*t).instance_of != u32::MAX =>
            {
                let d = data.def(*t);
                let args: Vec<String> = d
                    .instance_args
                    .iter()
                    .map(|a| a.render(data, true))
                    .collect();
                format!("{}<{}>", data.def(d.instance_of).name, args.join(", "))
            }
            // `__nullable<R>` is how a list or a field stores the `R?` the author wrote.
            Type::Enum(t, _, _) | Type::Reference(t, _)
                if source && let Some(payload) = data.nullable_payload_struct(*t) =>
            {
                format!(
                    "{}?",
                    Type::Reference(payload, Deps::none()).render(data, true)
                )
            }
            // A `__tuple<…>` RECORD is how `(T-Ref-Rep)` stores the tuple a record-backed `&(…)`
            // names; the author wrote the TUPLE, so a message shows `(integer, text)` and not the
            // compiler's record.  The key keeps the def name.
            Type::Reference(t, _) if source && data.def(*t).name.starts_with("__tuple<") => {
                let members: Vec<String> = data
                    .def(*t)
                    .attributes
                    .iter()
                    .map(|a| a.typedef.render(data, true))
                    .collect();
                format!("({})", members.join(", "))
            }
            Type::Enum(t, _, _) | Type::Reference(t, _) => data.def(*t).name.clone(),
            Type::Text(_) => "text".to_string(),
            Type::Vector(tp, _) if matches!(tp as &Type, Type::Unknown(_)) => "vector".to_string(),
            Type::Vector(tp, _) => format!("vector<{}>", tp.render(data, source)),
            // The four keyed arms ARE the difference between the two jobs.  The key list is
            // a `Vec` the schema key renders with `{:?}` — `index<Rec,[("id", true)]>`,
            // carrying a Rust tuple and a boolean whose meaning (ascending) has no spelling
            // in the language — where the author wrote `index<Rec[id]>`.  `trie` carries ONE
            // key and already renders it as written, so it needs no pair.
            Type::Sorted(tp, key, _) if source => {
                format!("sorted<{}[{}]>", data.def(*tp).name, ordered(key))
            }
            Type::Index(tp, key, _) if source => {
                format!("index<{}[{}]>", data.def(*tp).name, ordered(key))
            }
            // `hash` and `spatial` carry no direction, so their keys are plain names.
            Type::Hash(tp, key, _) if source => {
                format!("hash<{}[{}]>", data.def(*tp).name, key.join(", "))
            }
            Type::Radix(tp, key, _) if source => {
                format!("spatial<{}[{}]>", data.def(*tp).name, key.join(", "))
            }
            Type::Sorted(tp, key, _) => {
                format!("sorted<{},{key:?}>", data.def(*tp).name)
            }
            Type::Hash(tp, key, _) => format!("hash<{},{key:?}>", data.def(*tp).name),
            Type::Index(tp, key, _) => format!("index<{},{key:?}>", data.def(*tp).name),
            Type::Radix(tp, key, _) => {
                format!("spatial<{},{key:?}>", data.def(*tp).name)
            }
            Type::Trie(tp, key, _) => format!("trie<{}[{key}]>", data.def(*tp).name),
            Type::Routine(tp) => format!("fn {}[{tp}]", data.def(*tp).name),
            // Plan-07 phase 6.1 — explicit user-facing rendering for the
            // remaining variants.  Pre-fix these fell through to the
            // Display impl which lower-cases the debug format
            // (e.g. `tuple([integer(...), text([])])`); user-visible
            // error messages now render proper loft-surface syntax.
            Type::Unknown(_) => "unknown".to_string(),
            Type::Null => "null".to_string(),
            Type::Void => "void".to_string(),
            Type::Never => "never".to_string(),
            Type::Boolean => "boolean".to_string(),
            Type::Float => "float".to_string(),
            Type::Single => "single".to_string(),
            Type::Character => "character".to_string(),
            // A width declared through a stdlib alias reads as the alias the author wrote
            // (`Box<u8>`): the key's `integer(0, 255)` is no spelling the parser reads, and a
            // debugger seed annotated with it could not be evaluated (@PLN165 D10).
            // Every integer, at any depth (a vector's element, a tuple member, a
            // parameter), by the name `integer_spec_name` gives it: its alias or its range as
            // the parser reads it back.
            Type::Integer(spec) if source => data.integer_spec_name(spec),
            Type::Integer(spec) if spec.source_name().is_some() => {
                spec.source_name().unwrap_or("integer").to_string()
            }
            Type::Integer(spec) => format!("integer({}, {})", spec.min, spec.max),
            Type::Keys => "keys".to_string(),
            Type::Iterator(elem, _, keeps) => {
                format!("iterator<{}{}>", elem.render(data, source), keeps.render())
            }
            Type::Tuple(elems) => {
                let inner = elems
                    .iter()
                    .map(|e| e.render(data, source))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("({inner})")
            }
            Type::Function(params, ret, _, consts) => {
                let p = params
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        let r = t.render(data, source);
                        if consts.is(i) {
                            format!("const {r}")
                        } else {
                            r
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                if matches!(ret.as_ref(), Type::Void) {
                    format!("fn({p})")
                } else {
                    let r_inner = if consts.ret_ref() {
                        if let Type::RefVar(inner) = ret.base() {
                            inner.render(data, source)
                        } else {
                            ret.render(data, source)
                        }
                    } else {
                        ret.render(data, source)
                    };
                    let c_prefix = if consts.ret_const() { "const " } else { "" };
                    let amp = if consts.ret_ref() { "&" } else { "" };
                    format!("fn({p}) -> {c_prefix}{amp}{r_inner}")
                }
            }
        }
    }

    #[must_use]
    pub fn show(&self, data: &Data, vars: &Function) -> String {
        match self {
            Type::RefVar(tp) => format!("&{}", tp.show(data, vars)),
            Type::Enum(t, false, _) => data.def(*t).name.clone(),
            Type::Reference(t, dep) | Type::Enum(t, true, dep) => {
                format!("ref({}){}", data.def(*t).name, Self::dep_var(dep, vars))
            }
            Type::Vector(tp, dep) if matches!(tp as &Type, Type::Unknown(_)) => {
                format!("vector{}", Self::dep_var(dep, vars))
            }
            Type::Vector(tp, dep) => format!(
                "vector<{}>{}",
                tp.show(data, vars),
                Self::dep_var(dep, vars)
            ),
            Type::Sorted(tp, key, dep) => {
                format!(
                    "sorted<{},{key:?}>{}",
                    data.def(*tp).name,
                    Self::dep_var(dep, vars)
                )
            }
            Type::Hash(tp, key, dep) => format!(
                "hash<{},{key:?}>{}",
                data.def(*tp).name,
                Self::dep_var(dep, vars)
            ),
            Type::Index(tp, key, dep) => format!(
                "index<{},{key:?}>{}",
                data.def(*tp).name,
                Self::dep_var(dep, vars)
            ),
            Type::Trie(tp, key, dep) => format!(
                "trie<{}[{key}]>{}",
                data.def(*tp).name,
                Self::dep_var(dep, vars)
            ),
            Type::Radix(tp, key, dep) => {
                format!(
                    "spatial<{},{key:?}>{}",
                    data.def(*tp).name,
                    Self::dep_var(dep, vars)
                )
            }
            Type::Routine(tp) => format!("fn {}[{tp}]", data.def(*tp).name),
            Type::Text(dep) if dep.is_empty() => "text".to_string(),
            Type::Text(dep) => format!("text{}", Self::dep_var(dep, vars)),
            // `τ?` is the base plus the marker.  Without this arm it falls to the `Debug`
            // catch-all, which spells a struct by its def NUMBER and a dep list as
            // `deps { items: [0] }` — and the dump is the primary debugging instrument, so a
            // type rendered by number points the reader at nothing.  [`Type::name`] carries
            // the same arm for the user-facing spelling.
            Type::Optional(tp) => format!("{}?", tp.show(data, vars)),
            Type::Tuple(elems) => {
                let inner = elems
                    .iter()
                    .map(|e| e.show(data, vars))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("({inner})")
            }
            _ => self.to_string(),
        }
    }

    fn dep_var(dep: &Vec<u16>, vars: &Function) -> String {
        let mut ls = BTreeSet::new();
        for d in dep {
            ls.insert(vars.name(*d).to_string());
        }
        let mut res = Vec::new();
        for v in ls {
            res.push(v);
        }
        if res.is_empty() {
            String::new()
        } else {
            format!("{res:?}")
        }
    }

    #[must_use]
    pub fn argument(&self, data: &Data, d_nr: u32) -> String {
        match self {
            Type::Reference(t, link) if link.is_empty() => data.def(*t).name.clone(),
            Type::Reference(t, link) => {
                format!("{}{:?}", data.def(*t).name, Self::dep_att(data, d_nr, link))
            }
            Type::Text(dep) if dep.is_empty() => "text".to_string(),
            Type::Text(dep) => format!("text{:?}", Self::dep_att(data, d_nr, dep)),
            // Recursed rather than left to the `show` fallback below: an argument type's deps
            // name ATTRIBUTES, and `show` renders them as frame variables.
            Type::Optional(tp) => format!("{}?", tp.argument(data, d_nr)),
            _ => {
                let d = data.def(d_nr);
                self.show(data, &Function::new(&d.name, d.position.file.as_str()))
            }
        }
    }

    fn dep_att(data: &Data, d_nr: u32, dep: &Vec<u16>) -> Vec<String> {
        let mut ls = BTreeSet::new();
        for d in dep {
            // A dep list is attribute-indexed only at parse time; after scopes
            // runs it holds FRAME var numbers, which this display helper cannot
            // resolve (no Function at hand).  Render those positionally instead
            // of indexing out of bounds (par-synthesized defs hit this).
            match data.def(d_nr).attributes.get(*d as usize) {
                Some(a) => ls.insert(a.name.clone()),
                None => ls.insert(format!("#{d}")),
            };
        }
        let mut res = Vec::new();
        for v in ls {
            res.push(v);
        }
        res
    }
}

// ── T1.1 — Tuple element layout helpers ─────────────────────────────────────

/// Natural-alignment of a single element type, in bytes.
/// Plan-14 phase 07 (P234 runtime): does this type carry a lifetime
/// concern that requires store-side ownership tracking?  Used by the
/// function-return rewrite in `parser/definitions.rs` to decide
/// whether a `Type::Tuple(elems)` return must be re-routed through
/// the synthetic `__tuple<…>` struct (so the existing struct-return
/// `ref_return` / `text_return` ownership-transfer machinery applies).
///
/// Lifetime-bearing = goes through `text_return` / `ref_return` as a
/// direct function return today: Text, Reference, Vector, Enum-struct,
/// Sorted / Hash / Index / Radix keyed collections, RefVar.  Tuples
/// recursively inherit the concern from any element.
///
/// Pure-value tuples (every element is a scalar value type — Integer,
/// Float, Single, Boolean, Character, Enum-no-payload, Function fn-ref)
/// continue to use Rust's tuple ABI under `--native` (the T1.8a path
/// for `(integer, integer)` and similar shapes).
#[must_use]
pub fn has_lifetime_concern(t: &Type) -> bool {
    // @PLN25 — read through `Optional`: a `τ?` has the SAME storage as `τ` (the reason
    // [`element_stack_align`] below peels it too), so whether a slot may be absent cannot
    // change whether the value in it owns a store.  Without the peel a `-> (W?, integer)`
    // return was not promoted to the synthetic-struct ABI while its DENSE twin
    // `-> (W, integer)` was, and the un-promoted path dropped the tail: the tuple was
    // emitted as a discarded statement and the function returned null, which `--native`
    // read back as `(null, 0)` while `--interpret` answered correctly off stack residue.
    if let Type::Optional(inner) = t {
        return has_lifetime_concern(inner);
    }
    matches!(
        t,
        Type::Text(_)
            | Type::Reference(_, _)
            | Type::Vector(_, _)
            | Type::Enum(_, true, _)
            | Type::Sorted(_, _, _)
            | Type::Hash(_, _, _)
            | Type::Index(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
            | Type::RefVar(_)
    ) || matches!(t, Type::Tuple(elems) if elems.iter().any(has_lifetime_concern))
}

impl Display for Type {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Type::Integer(s) if s.source_name().is_some() => {
                f.write_str(s.source_name().unwrap_or("integer"))
            }
            Type::Integer(IntegerSpec { min, max, .. }) => {
                f.write_str(&format!("integer({min}, {max})"))
            }
            Type::Vector(tp, link) if matches!(tp as &Type, Type::Unknown(_)) => {
                f.write_str(&format!("vector#{link:?}"))
            }
            _ => f.write_str(&format!("{self:?}").to_lowercase()),
        }
    }
}
