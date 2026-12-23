<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/operators.md — operator syntax on a user type (strict)

**Catalogue:** @PLN182 (the plan that builds it; its draft rules for the forms not built yet are
[plans/182-user-operator-methods/RULES.md](../plans/182-user-operator-methods/RULES.md)), @C132.

> **Rules then deviations** (see [README](README.md)).  A user type — a `struct`, `value
> struct` or `enum` declared outside `default/` — reaches an operator form through ONE method
> on that type, written with the keyword `operator` in place of `fn`.  This chapter holds the
> rules for the forms that are built; each further form moves here from the plan's draft in
> the phase that builds it.  It extends [dispatch.md](dispatch.md) (which member a call
> reaches) and [interfaces.md](interfaces.md) (`G-Sat`).

## The rules

```
  (Op-Back)    form on a user type τ         is ONE call of        the operator definition
               a <=> b, a < b, a <= b, …     compare(a, b)         operator compare(self: τ, other: U) -> Ordering
               a + b                         plus(a, b)            operator plus(self: τ, other: U) -> V
               a - b                         minus(a, b)           operator minus(self: τ, other: U) -> V
               a * b                         times(a, b)           operator times(self: τ, other: U) -> V
               a / b                         divided_by(a, b)      operator divided_by(self: τ, other: U) -> V
               a % b                         remainder(a, b)       operator remainder(self: τ, other: U) -> V
               -a                            negate(a)             operator negate(self: τ) -> V
               x as T                        to_t(x)               operator to_t(self: S) -> T   (Op-Conv)
               for e in x                    next(x), per item     operator next(self: τ) -> E?
               "{x}", "{x:spec}"             to_text(x), to_text(x, spec)
                                                                   operator to_text(self: τ) -> text,
                                                                   operator to_text(self: τ, spec: text) -> text

               A plain enum is no such τ for `compare`: its order forms are its declaration's
               ((Op-EnumNum)), and an `operator compare` on it is refused where it is written.
               Every other form above is open to it.

  (Op-Def)     an `operator` definition is checked where it is written, and refused there
               unless its name is a form in (Op-Back) — a form of the table not built yet is
               refused by name, saying what it will back — its first parameter is `self` of a
               user type (Op-Home), and its shape is the form's (Op-Shape).  So a definition
               that compiles backs its form.

  (Op-Home)    the `self` type of an `operator` definition is declared in the same source as
               the definition; on a built-in type it is refused, with one exception (@C206): a
               two-operand form (`compare`, `plus`, `minus`, `times`, `divided_by`,
               `remainder`) may take a built-in `self` (a number, a boolean, a character or a
               text) when its other operand is a struct or enum declared in the same source —
               `operator times(self: float, v: V2) -> V2` is what `2.0 * v` calls (Op-Left).  Only
               the source of the right operand's type can write the pair, and the stdlib names
               no type of a program, so no two definitions can claim it; nothing is commuted, and
               `10.0 - v` is its own definition.  A text's `+` already appends any value
               (F-Render), so `text + T` takes none.

  (Op-Shape)   `compare` takes `self` and one more parameter and answers `Ordering`; `plus`,
               `minus`, `times`, `divided_by` and `remainder` take `self` and one more parameter
               and answer a value; `negate` takes `self` alone and answers a value; `next` takes
               `self` alone and answers the item, null when the walk is done; `to_text` takes
               `self`, or `self` and `spec: text`, and answers `text`.

  (Op-Const)   an operator that answers a value — `compare`, `plus`, `minus`, `times`,
               `divided_by`, `remainder`, `negate` and every `to_t` — holds its heap operands
               read-only: a write through one (`self.f = v`, `self.v += [x]`, `o[i] = v`) is
               refused where it is written, naming the cure, a bind of the operand (`r = self`)
               written and answered.  So `a + b` leaves `a` and `b` as they were, as `+` does
               on a number.  A heap operand is one (F-ParamHeap) shares with the caller (a struct
               that is not a value struct, a vector, a keyed collection); a value struct, a
               scalar and a text are the operator's own values already, and a write to one is
               admitted and stays inside the body.  Such an operand IS a `const` parameter, in
               the definition's signature too, whatever order the operand's type is declared in:
               it goes on to another operator's operand or a `const` parameter, a caller may
               hand the operator a `const` value, and a hand-off to a plain record parameter is
               refused as any `const` value's is (C124) — the helper declares the parameter
               `const` when it only reads it.  The forms that change their receiver by
               design are not bound by it: `next` takes an item from its source, `lit` and
               `hole_<kind>` append to a format target, and the `copy` and `drop` hooks adjust
               the record they are called on.  @C205.

  (Op-Mark)    only an `operator` definition backs a form.  A plain `fn` of the same name is
               an ordinary method; a use of the form on a type that has only such a method,
               and no other way to answer it, is refused naming the method and the keyword.

  (Op-Name)    an `operator` definition is reached only through its form: the calls of the
               (Op-Back) table are what the form does, never a spelling a program writes.  A
               written call of the name — `a.plus(b)`, `plus(a, b)`, `x.to_text()`, in a
               generic through a bound too — is refused naming the form to write (`a + b`,
               `-a`, `a <=> b`, `x as T`).  `operator next`'s forms are `for x in c` and the step
               `c#next` ((I-Cursor)); `next(c)` and `c.next()` are refused naming `c#next`.  The name is not taken: a plain `fn` of it on
               the same type and a free `fn` of it are ordinary functions beside the
               definition (Op-Mark, F-OneBody), the stdlib's operators on the built-in types
               included.  @C176.

  (Op-Hook)    the three definitions the compiler calls on its own are operators, keyed by their
               form as every operator is: `operator drop(self: T)` runs when the value's owner
               ends ((H-Drop)), `operator copy(self: T)` on the new value a copy makes
               ((H-Copy-Lease)), and `operator lit(self: T, s: text)` / `operator
               hole_<kind>(self: T, v: τ)` with each piece of a format string aimed at `T`.  None
               is called by name (Op-Name); `drop`, `copy`, `lit` and `hole_<kind>` stay free as
               ordinary names beside them.  `T` is the type `self` names: a type of the same
               name in another source has only its own hooks.  `fn OpDrop` and `fn OpCopy` on
               `self` are no hooks: they are refused, naming the `operator` to write; a method
               `fn lit` / `fn hole_<kind>` is an ordinary method (C23-R1).  A value struct with
               a drop has a copy as well ((H-Drop-Value)).

  (Op-Left)    `a ⊕ b` calls the method of the LEFT operand's type, chosen among that name's
               members by the right operand's type as the call `a.m(b)` chooses (Disp-Select).
               The right operand's type is never asked and no form is commuted; each operand
               is evaluated once, left to right.  A VARIANT on the left is its enum's member as
               it is for `a.m(b)` (C-Var), unless the variant declares the operator itself.
               An operand reached through a `&` link is the type the link names (B-Ref-Uniform):
               the `&` says how it is bound, so `p + d`, `-p`, `p += d` and `p as T` on `p: &τ`
               are τ's forms.

  (Op-Order)   `a <=> b` IS the `compare` call, its `Ordering`, at the precedence of the order
               forms and like them not chained; the four order forms read that ONE call:
                 a < b  ≡ (a <=> b) == Less           a <= b ≡ (a <=> b) != Greater
                 a > b  ≡ (a <=> b) == Greater        a >= b ≡ (a <=> b) != Less
               On a built-in type `<=>` is the stdlib's `operator compare`; inside a generic,
               the bound's (`Ordered`).

  (Op-Result)  the form is the call: its type is the method's return type — no wrap is added for
               a nullable operand — and an operand of nullable type is discharged, and warned
               about, exactly as the same argument of `a.m(b)` is.

  (Op-Compound) `a ⊕= b` for ⊕ in `+ - * / %` composes `a.m(b)` for ⊕'s method m, with the place
               read once, and writes the answer INTO the place `a` stands for — a local, a
               field, an element, or the place a shared name was handed (a record parameter, a
               loop variable, a pattern capture): it never rebinds that name, so the caller's
               record takes the answer.  The place keeps its key fields: a record a collection
               keys on is written under the key it holds (Col-Assign).  Through an absent name
               it is no step: the operator is not called and the name stays absent
               (H-WriteNull).  A place typed as one variant is not handed to a struct-enum
               parameter written so: the answer may be another variant, which that place
               cannot hold, and the call is refused as a `&` parameter refuses it.

  (Op-Eq)      `==` and `!=` are (E-Eq), structural, on every type at every depth, and no type
               defines them: `operator equals` is refused at the definition, naming the cure — a
               named method (`same_second(self, other)`) for a comparison of the type's own.  A
               plain `fn equals` is an ordinary method.  `!a` is the presence test on every type.
               `Equatable` declares nothing; every type meets it.  @C134.

  (Op-Std)     a type declared in `default/` keeps the stdlib's operator definitions, and the
               stdlib's own bodies reach no user `operator` definition.  The stdlib marks its own
               `operator to_text` on the built-in types; (Op-Home) binds the programs.  The
               internal names (`OpLt`, `OpAdd`, `OpIndex`, `OpConv…`) back an operator only as
               the stdlib's own definitions (@C132).  A program's function name is lower case,
               `Op…` included: `fn OpAdd` is refused for its capitals as `fn FooBar` is, and the
               refusal names what to write where the name was meant for an operator (`operator
               plus`, `operator to_<type>`, a named method for `OpEq`) (C23-R6).  `[…]` belongs to the
               built-in collections: a program's type is not subscripted, and an interface
               cannot require `op []`.

  (Op-Fold)    `for e in x` reaches only an `operator next`, and `"{x}"` only an `operator
               to_text`; a plain `fn next` / `fn to_text` is an ordinary method, and the form on
               a type with only such a method is refused naming it.

  (Op-Conv)    `x as T` is one call of `operator to_t(x)` where `t` is T's name in snake case (`DateTime` →
               `date_time`; an all-capital run is one word, `HTTPRequest` → `http_request`; a
               digit stays with the word before it, `Vec2` → `vec2`), and the definition answers
               T — or T? for a conversion that can fail (`operator to_money(self: text) ->
               Money?`), whose form is then a `Money?` (Op-Result): `"x" as Money` answers null,
               discharged as any nullable value.  T is one of the six base types or a non-generic struct or enum; a
               generic instance and a narrowed integer have no `to_` name.  `x as σ` into a
               narrowed integer σ (a regime file's `integer`, an `i32`, a `u8`, a `limit`) is
               `operator to_integer(x)`, the conversion to the 64-bit integer, crossing at the
               file's width (W-Call), then narrowed as (I-Narrow) narrows any integer: a bare
               `as σ` is refused where the value may not fit, `as σ?` and `as σ ?? v` are
               checked.  A regime file declares that conversion `-> i64`.  The one exception to
               (Op-Home): a conversion INTO a type of this source may take a foreign `self`
               (`operator to_date_time(self: text) -> DateTime`), so no two packages claim one
               conversion.  `x as text` of a value that is not a text IS `"{x}"` — (F-Render), or
               the type's own `operator to_text` (Op-Fold) — and never null (an absent value
               renders `null`); a text casts as itself.  A plain `fn to_<t>` is an ordinary method; an `as` it
               would have answered is refused naming it.

  (Op-EnumNum) between a plain enum E (no variant carries fields) and an integer: `e as integer`
               is e's variant number — declaration order, from 1 — and `i as E` is the variant
               numbered i when 1 ≤ i ≤ n (E's n variants), `null` otherwise (0, a negative,
               past the last, a null integer).  Both backends; the order the order forms and a
               walk over E use ((I-Enum)).  That order is E's only one (`@C204`): `a <=> b` is
               `(a as integer) <=> (b as integer)`, E meets `Ordered` with no definition
               ((Op-Bound)), and an `operator compare(self: E, …)` is refused, naming `sort_by`
               with a key and a struct holding an E as the two ways to sort otherwise.  `<=>`
               against another type is refused.  The number is ASKED for: `as` is the one
               conversion of E into an integer.  Where an integer is expected — an argument,
               an operand beside a number, a unary `-`, a local declared `integer`, a field,
               an element, an index, a range bound, a return — an E is refused, naming
               `as integer` (`as u8` for a `u8` slot).  Two values of one E (a `&E`, an `E?`,
               a `never` beside one) compare and order with no `as`: the program writes no
               number there.

               In words: `Cold as integer` is 2, `Cold + 1` is refused, and `d > North` needs
               no `as` (cells `a-plain-enum-is-a-number-where-as-says-so`,
               `a-plain-enum-is-a-number-only-where-as-says-so-refused`).

  (Op-Iface)   an interface member written `operator` (`Printable`'s `operator to_text`) is met
               only by an `operator` definition; a member written `fn` by a plain method.

  (Op-Bound)   `Ordered` extends `Equatable`, so its `==` is (G-Sat-Eq)'s content comparison and
               never `(a <=> b) == Equal`; its `op <` is met by
               `operator compare(self: C, other: C) -> Ordering`,
               and by every plain enum, through its declaration ((Op-EnumNum)),
               `Addable`'s `op +` by `operator plus(self: C, other: C) -> C`, `Subtractable`'s
               binary `op -` by `operator minus(…) -> C`, and `Numeric`'s `op *` by `operator
               times(…) -> C`; a monomorph's operator at such a `C` is that one call (`<` read
               as `(a <=> b) == Less`).  `Numeric` also asks for unary `-`, met by `operator
               negate(self: C) -> C`, so a user type with `times` and `negate` meets `Numeric`.
```

**In words.**  `operator compare(self: Date, other: Date) -> Ordering` makes `<`, `<=`, `>` and
`>=` work on `Date`, each as one call of that method with the operands in the order they are
written; `sort` and every generic bounded by `Ordered` read it too.  `operator plus`, `minus` and
`times` do the same for `+`, `-` and `*`, and `a += b` is `a = a + b`; the left operand's
type decides, so `w * 3` can work where `3 * w` is refused.  The keyword is what opts a
type in: the same method declared with `fn` is just a method, and `<` on that type is refused
saying so.  `a <=> b` is the comparison itself, the `Ordering` a field-by-field order chains
(`(self.a <=> o.a).then(self.b <=> o.b)`).  A definition is reached through its form alone:
`a.plus(b)` is refused saying `a + b`, so the name `plus` stays free for a program's own
`fn plus`.

## Where each rule is kept

| rule | site | guard |
|---|---|---|
| Op-Def, Op-Home, Op-Shape | `Parser::check_operator_definition` (`parser/definitions.rs`) | `tests/parse_errors.rs` (`operator_*`) |
| Op-Const | `Parser::const_operand` (`parser/definitions.rs`) marks the operands, `Data::operator_form_answers_value` names the forms, `Parser::report_const_write` (`parser/operators.rs`) words the refusal | `loft-suite/rules/operators/Op-Const/` |
| Op-Mark, Op-Left, Op-Back | `Parser::operator_compare`, a variant on the left read as its enum by `Parser::op_left_enum` (`parser/operators.rs`) | `tests/parse_errors.rs` (`a_plain_compare_does_not_make_less_than_work`), `loft-suite/rules/operators/Op-Order/an-operator-compare-gives-a-type-every-order-form.loft`, `loft-suite/rules/operators/Op-Left/a-variant-on-the-left-takes-its-enums-operator.loft` |
| Op-Order, Op-Result | `Parser::order_through_compare` | the same script |
| Op-Back (arithmetic), Op-Compound | `Parser::operator_member`, `arith_through_operator`, the arithmetic and compound sites (`parser/operators.rs`) | `loft-suite/rules/operators/Op-Back/an-operator-plus-minus-or-times-is-one-call-of-the-left-operand.loft`, `tests/parse_errors.rs` (`operator_plus_*`, `a_plain_plus_does_not_make_plus_work`) |
| Op-Bound | `Data::operator_member_for` (a set's member counts only on its own receiver), `Parser::satisfaction_failures`, `substitute_type_in_value` | both scripts (`sort`, `min_of`, `max_of`, `sum`, user generics), `tests/parse_errors.rs` (`another_types_compare_set_does_not_meet_a_bare_variables_bound` and its control) |
| Op-Name | the key an `operator` definition is registered under, `Data::op_key` (`#<form>`), read by every form site; the refusal, `Parser::operator_called_by_name` (`parser/visibility.rs`), at the method call (`parser/fields.rs`), the free call (`parser/calls.rs`) and the bound (`parser/fields.rs`) | `loft-suite/rules/operators/Op-Name/an-operator-is-not-called-by-name-refused.loft`, `…/an-operator-name-stays-free-for-a-program-s-own-function.loft` |
| Op-Order (`<=>`) | the `<=>` token (`lexer.rs`), `Parser::three_way_compare` | `loft-suite/rules/operators/Op-Order/a-three-way-comparison-is-the-compare-call.loft` |
| Op-Fold | the `next` lookups (`parser/collections.rs`, `parser/control.rs`) and the format route (`try_bound_to_text_call`, the spec reader in `parser/objects.rs`) | `loft-suite/attic/scripts/a-programs-own-iterator-works-like-a-built-in-one.loft` and the format guards, migrated; refusals in `tests/parse_errors.rs` |
| Op-Conv | `Data::conversion_name`, `Parser::check_conversion_definition`, `Parser::operator_conversion` (the `as` site) | `loft-suite/rules/operators/Op-Fold/operator-next-to-text-and-to-type-drive-for-format-and-as.loft`, `tests/parse_errors.rs` (`operator_conversion_*`, `a_plain_to_integer_does_not_drive_as`) |
| Op-Iface | the interface body (`parser/definitions.rs`), `Parser::satisfaction_failures` | `tests/scripts/845-generic-format.loft` (Printable through a user type) |
| Op-Std | `Parser::operator_member` (no lookup while `default/` is parsed), `Data::backs_operator` (the stdlib's `Op…` only: `user_op_method`, `call_op`, `re_resolve_call`, satisfaction, the conversion registry), `Parser::refuse_op_named_function`, the subscript refusal (`parser/fields.rs`) | `tests/frontend_counts.rs` (the cold stdlib parse holds its pin), `loft-suite/rules/operators/Op-Std/2554b-a-fn-named-for-an-operator-names-the-operator-refused.loft` and `2554-a-fn-op-not-or-op-ne-names-a-method-refused.loft` (the refusal), `a-named-function-beside-an-operator-is-reached-by-no-form.loft`, `996-opindex-composite-subscript.loft` and `tests/parse_errors.rs` (`assigning_through_op_index_is_refused`, `an_interface_cannot_require_a_subscript`) |

## Deviations

**OPEN: 0.**  The closed entries are recorded in [operators-history.md](operators-history.md).
