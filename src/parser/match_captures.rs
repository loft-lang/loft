// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! The bindings a match pattern makes: the field bindings of a struct-enum arm, forward captures,
//! slice elements read by position, the rest of a slice, and literal-value matches.
//! A part of the match subject split out of `control.rs`; the others are listed there (`@F29`).

use super::is_fields::IsSubject;
use super::match_arms::{SliceGroupKind, max_lookahead};
use super::{
    DefType, Level, LexItem, Parser, Type, Value, diagnostic_format, v_block, v_if, v_loop, v_set,
};
use crate::data::Deps;
use crate::variables::VarName;
use std::collections::HashSet;

impl Parser {
    /// Parse field bindings for a struct-enum match arm.
    pub(super) fn parse_match_enum_field_bindings(
        &mut self,
        variant_def_nr: u32,
        pattern_name: &str,
        subject_val: &Value,
        arm_stmts: &mut Vec<Value>,
        field_conditions: &mut Vec<Value>,
        name_aliases: &mut Vec<(String, Option<u16>)>,
    ) {
        self.lexer.token("{");
        let mut seen_fields: HashSet<String> = HashSet::new();
        while let Some(field_name) = self.lexer.has_identifier() {
            if !self.first_pass && seen_fields.contains(&field_name) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "duplicate field binding '{}' in match arm",
                    field_name
                );
                // Reported: the binding below is this same mistake, not a second one.
                self.pattern_names.retain(|n| *n != field_name);
            }
            seen_fields.insert(field_name.clone());

            let attr_idx_and_type = {
                let variant_def = self.data.def(variant_def_nr);
                variant_def.attributes[1..]
                    .iter()
                    .enumerate()
                    .find(|(_, a)| a.name == field_name)
                    .map(|(i, a)| (i + 1, a.typedef.clone()))
            };

            match attr_idx_and_type {
                Some((attr_idx, field_type)) => {
                    self.check_visibility("pattern-field", variant_def_nr, attr_idx);
                    self.sandbox_read_member(variant_def_nr, &field_name, subject_val);
                    let field_read = self.get_field(variant_def_nr, attr_idx, subject_val.clone());
                    if self.lexer.has_token(":") {
                        // `@FR-P-Point` — a bare lowercase NAME as a field's sub-pattern is a
                        // binding under that name (`Circle { radius: r }`), total like the
                        // shorthand `{ radius }`, and never a comparison with a variable of that
                        // name in scope.  Read through as a value, it compared against an outer
                        // `r` (a silent wrong arm) or refused an unknown one.  Only the plain
                        // name followed by `,` / `}` — `r..5`, `_`, a variant and a literal keep
                        // their sub-pattern meaning.
                        let (bind_name, whole) = self.field_pattern_name(&field_type);
                        if let Some(bind_name) = bind_name {
                            self.bind_match_field_capture(
                                variant_def_nr,
                                attr_idx,
                                &bind_name,
                                &field_type,
                                subject_val,
                                arm_stmts,
                                name_aliases,
                            );
                        }
                        if !whole
                            && let Some(cond) = self.parse_field_sub_pattern(
                                field_read,
                                &field_type,
                                arm_stmts,
                                field_conditions,
                                name_aliases,
                            )
                        {
                            field_conditions.push(cond);
                        }
                    } else {
                        self.bind_match_field_capture(
                            variant_def_nr,
                            attr_idx,
                            &field_name,
                            &field_type,
                            subject_val,
                            arm_stmts,
                            name_aliases,
                        );
                    }
                }
                None => {
                    if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "variant {} has no field '{}'",
                            pattern_name,
                            field_name
                        );
                    }
                }
            }

            if !self.lexer.has_token(",") {
                break;
            }
        }
        self.lexer.token("}");
    }

    /// Pass 1 over a capture list whose subject's enum is not declared yet — `is V { a, b }`, or
    /// a `match` arm `V { a, b: c } =>`: consume the braces when they have a capture list's
    /// SHAPE — names, each optionally renamed, separated by `,` — and leave anything else (a
    /// body, a sub-pattern) where it is, answering `None`.  The same lookahead the known-enum
    /// path uses, minus the field names it cannot see yet.
    ///
    /// Each captured name is bound, for the body after it, to the capture the known-enum path
    /// creates (`_mv_<name>_N`, created in the same order), at `Unknown`: pass 2 knows the
    /// enum and refines that same variable's type.  Stepped over without a binding, the body
    /// read the name as whatever it means OUTSIDE the arm — a function of that name became a
    /// function value, and `limit + 1` was refused on pass 1, where pass 2 would have known
    /// better (loft#2326).  A `_` binds nothing.  Answers the names re-pointed and what each
    /// named before, for the caller's end of scope to restore.
    ///
    /// `in_is_test`: in an `is` test, braces followed by `else` were the BODY — only a body stands
    /// before an `else` — though a unit variant's body can have a capture list's shape
    /// (`if a.k is KA { b } else { c }`, loft#2544).  Any other follower keeps the capture
    /// reading, so a misused capture list still meets pass 2's own message.
    pub(super) fn bind_forward_capture_list(
        &mut self,
        in_is_test: bool,
    ) -> Option<Vec<(String, Option<u16>)>> {
        if !self.lexer.peek_token("{") {
            return None;
        }
        let link = self.lexer.link();
        self.lexer.token("{");
        let mut binds: Vec<String> = Vec::new();
        loop {
            let Some(field) = self.lexer.has_identifier() else {
                self.lexer.revert(link);
                return None;
            };
            let mut bind = field;
            if self.lexer.has_token(":") {
                let Some(alias) = self.lexer.has_identifier() else {
                    self.lexer.revert(link);
                    return None;
                };
                bind = alias;
            }
            // `_` lexes as a name, and binds nothing.
            if bind != "_" {
                binds.push(bind);
            }
            if self.lexer.has_token("}") {
                break;
            }
            if !self.lexer.has_token(",") {
                self.lexer.revert(link);
                return None;
            }
        }
        if in_is_test && self.lexer.peek_token("else") {
            self.lexer.revert(link);
            return None;
        }
        let mut aliases = Vec::new();
        for name in binds {
            let v = self.create_unique(&format!("mv_{name}"), &Type::Unknown(0));
            self.vars.mark_blind_capture(v);
            if v == u16::MAX {
                continue;
            }
            self.vars.defined(v);
            let old = self.name_capture(&name, v);
            aliases.push((name, old));
        }
        Some(aliases)
    }

    /// After `is V {`, is `field: name` (then `,` or `}`) an attempted RENAME of a field of `V`,
    /// rather than a body opening with a declaration?  Only when `field` is a field of the
    /// variant and `name` is not a type — `{ radius: integer }` stays a body.  Called inside a
    /// lookahead the caller reverts, after `field` has been read.
    pub(super) fn is_capture_rename_attempt(
        &mut self,
        variant_def_nr: u32,
        field: Option<&str>,
    ) -> bool {
        let Some(field) = field else {
            return false;
        };
        // The first attribute is the discriminant; a unit variant has none at all.
        let is_field = self
            .data
            .def(variant_def_nr)
            .attributes
            .iter()
            .skip(1)
            .any(|a| a.name == field);
        if !is_field || !self.lexer.has_token(":") {
            return false;
        }
        let Some(alias) = self.lexer.has_identifier() else {
            return false;
        };
        Self::is_binding_name(&alias)
            && self.data.def_nr(&alias) == u32::MAX
            && (self.lexer.peek_token(",") || self.lexer.peek_token("}"))
    }

    /// A field sub-pattern that is a plain binding NAME (`Circle { radius: r }`) — a rename of
    /// the capture, `@FR-P-Point` — consumed and answered; anything else (`r..5`, `_`, a
    /// variant, a literal) is left unread for the sub-pattern parse.  Only a name followed by
    /// `,` or `}` qualifies, and the lexer is linked only when a name is next, so a numeric
    /// range is never re-lexed.  One home for the single-pattern and the listed-pattern arm.
    pub(super) fn field_pattern_rename(&mut self) -> Option<String> {
        if !matches!(
            &self.lexer.peek().has,
            LexItem::Identifier(id) if Self::is_binding_name(id)
        ) {
            return None;
        }
        let link = self.lexer.link();
        let name = self.lexer.has_identifier().unwrap_or_default();
        if self.lexer.peek_token(",") || self.lexer.peek_token("}") {
            Some(name)
        } else {
            self.lexer.revert(link);
            None
        }
    }

    /// `@FR-P-Position` — the name a field's pattern gives the field, consumed: `f: r` (the
    /// whole pattern, [`Self::field_pattern_rename`]) or the `r:` of `f: r: <pattern>`
    /// (`@FR-P-Cap`), which still tests the field.  The flag says the pattern ends there.
    pub(super) fn field_pattern_name(&mut self, field_type: &Type) -> (Option<String>, bool) {
        if let Some(name) = self.field_pattern_rename() {
            return (Some(name), true);
        }
        (self.pattern_capture_name(field_type), false)
    }

    /// `A | w: B =>` — an arm's name stands before its first alternative and holds whichever one
    /// matched (`@FR-P-Cap`); before a later one it is refused by name and stepped over
    /// (`@FR-P-Position`).
    pub(super) fn refuse_later_alternative_name(&mut self, subject_type: &Type) {
        let Some(name) = self.lexer.peek_named_arg() else {
            return;
        };
        if !Self::is_binding_name(&name) {
            return;
        }
        if !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{name}:` stands before one of an arm's later alternatives — write it before the \
                 first, `{name}: A | B`, where it names whichever one matched"
            );
        }
        // Bound all the same, so the body does not report the same mistake again.
        let v = self.pattern_binding(&name, subject_type);
        self.vars.defined(v);
        self.vars.in_use(v, true);
        self.lexer.has_identifier();
        self.lexer.token(":");
    }

    /// `@FR-P-Cap` — the `name:` in front of a pattern over a value of type `tp`, consumed.  A
    /// struct enum's alternatives keep it: their reader gives each branch its own names
    /// ([`Self::parse_slice_alternation_element`]).
    pub(super) fn pattern_capture_name(&mut self, tp: &Type) -> Option<String> {
        let name = self.lexer.peek_named_arg()?;
        if !Self::is_binding_name(&name)
            || (matches!(self.pattern_variant_enum(tp), Some((_, true)))
                && self.sub_pattern_lists_alternatives())
        {
            return None;
        }
        self.lexer.has_identifier();
        self.lexer.token(":");
        Some(name)
    }

    /// The name a pattern stands at — `V`, `Enum::V`, `lib::Enum::V` — consumed; the last name
    /// of the path is the answer, as an arm reads it ([`Self::pattern_path_tail`]).
    pub(super) fn has_pattern_name(&mut self) -> Option<String> {
        let first = self.lexer.has_identifier()?;
        self.pattern_path_tail(&first)
    }

    /// [`Self::has_pattern_name`] as a pure peek, and whether the name is a path.
    pub(super) fn peek_pattern_name(&mut self) -> Option<(String, bool)> {
        if !matches!(&self.lexer.peek().has, LexItem::Identifier(_)) {
            return None;
        }
        let at = self.lexer.link();
        let first = self.lexer.has_identifier()?;
        let path = self.lexer.peek_token("::");
        let last = self.pattern_path_tail(&first);
        self.lexer.revert(at);
        Some((last?, path))
    }

    /// A lowercase identifier other than `_` — the spelling that BINDS in a pattern.
    pub(super) fn is_binding_name(name: &str) -> bool {
        name != "_"
            && name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
    }

    /// `@FR-P-Position`, the NAME clause — the capitalised name the parser stands at, which
    /// never binds: an UPPER_CASE name is a constant, any other a variant or a struct.  A pure
    /// peek; `None` at a lower-case name, `_` and every other token, which name no such thing.
    pub(super) fn peek_capital_name(&self) -> Option<String> {
        match &self.lexer.peek().has {
            LexItem::Identifier(id) if id.starts_with(char::is_uppercase) => Some(id.clone()),
            _ => None,
        }
    }

    /// Is the parser at a CONSTANT, over a value of the scalar type `tp` it is compared with?
    /// Judged by the spelling, not by a lookup: pass 1 has not declared a constant written
    /// below its use, and both passes must read the pattern alike.  False over any other type,
    /// where a capitalised name is a variant or a struct.
    pub(super) fn peek_constant_pattern(&self, tp: &Type) -> bool {
        matches!(
            tp.base(),
            Type::Integer(_)
                | Type::Float
                | Type::Single
                | Type::Boolean
                | Type::Character
                | Type::Text(_)
        ) && self
            .peek_capital_name()
            .is_some_and(|id| super::is_upper(&id))
    }

    /// Refuse the capitalised name `id` over a value of type `tp`, `what` naming the value: it
    /// is no variant of the value's enum, or the value has no variants.  A payload written
    /// after it is stepped over whole, so the arm reaches its `=>` with one diagnostic.
    pub(super) fn refuse_capital_name(&mut self, id: &str, tp: &Type, what: &str) {
        if !self.first_pass {
            if let Some((e_nr, _)) = self.pattern_variant_enum(tp) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "'{}' is not a variant of {}",
                    id,
                    self.data.def(e_nr).name()
                );
            } else {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "'{}' is not a variant — this {} is {}, which has no variants; a binding is \
                     lower_case",
                    id,
                    what,
                    tp.source_name(&self.data)
                );
            }
        }
        // Step INSIDE the group first: `recover_to` skips a nested group as a unit, so asked
        // from the `{` it would walk past the matching `}` and on through what follows it.
        if self.lexer.has_token("{") {
            self.lexer.recover_to(&["}"]);
            self.lexer.has_token("}");
        }
    }

    /// `@FR-P-Linear` inside a slice group, whose branches bind their names together once the
    /// group is read: `added` against the names its branch bound at `earlier` positions.
    pub(super) fn note_branch_names<'a>(
        &mut self,
        earlier: impl Iterator<Item = &'a (String, usize, Type)>,
        added: &[(String, usize, Type)],
    ) {
        let outer = std::mem::replace(
            &mut self.pattern_names,
            earlier.map(|(n, _, _)| n.clone()).collect(),
        );
        for (name, _, _) in added {
            self.note_pattern_name(name);
        }
        self.pattern_names = outer;
    }

    /// `@FR-P-Linear` — the pattern binds `name` here; a name it bound already is refused.
    /// Every capture is made by `pattern_binding` or `bind_match_field_capture`, which ask this,
    /// as does an alternative that writes an earlier one's slot.  An arm's next alternative, its
    /// guard (`in_guard`) and its `=>` each start from no names (`pattern_names.clear()`).
    pub(super) fn note_pattern_name(&mut self, name: &str) {
        if !self.pattern_names.iter().any(|n| n == name) {
            self.pattern_names.push(name.to_string());
            return;
        }
        if !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Error,
                "'{}' is bound twice in this pattern — give each value a name of its own, and \
                 compare them in a guard: `if a == b`",
                name
            );
        }
    }

    /// The discriminant integer for `variant_def_nr` (a variant of enum `e_nr`).
    /// Struct-enum variants store it in their own `attributes[0]`; unit variants
    /// and plain enums read it from the parent enum's attribute for the name.
    /// Mirrors the inline lookup the first pattern of an arm uses, factored out so
    /// the extra patterns of a `@PLN35` multi-pattern arm resolve their discs the
    /// same way.
    pub(crate) fn variant_disc(
        &self,
        e_nr: u32,
        is_struct: bool,
        variant_def_nr: u32,
        variant_name: &str,
    ) -> i32 {
        if is_struct
            && let Some(first) = self.data.def(variant_def_nr).attributes().first()
            && let Value::Enum(nr, _) = first.value
        {
            return i32::from(nr);
        }
        if let Some(a_nr) = self.data.def(e_nr).attr_names.get(variant_name)
            && let Value::Enum(nr, _) = self.data.def(e_nr).attributes()[*a_nr].value
        {
            return i32::from(nr);
        }
        0
    }

    /// The variant a pattern names after its first name `first`: `V`, `Enum::V`, `lib::V` or
    /// `lib::Enum::V` — the last name of the path, which the arm resolves within the matched
    /// enum (`@FR-F-Surface`: a library's enum is reached by either spelling, loft#2863).  None
    /// when a `::` is not followed by a name.
    pub(super) fn pattern_path_tail(&mut self, first: &str) -> Option<String> {
        let mut last = first.to_string();
        while self.lexer.has_token("::") {
            last = self.lexer.has_identifier()?;
        }
        Some(last)
    }

    /// The enum whose VARIANTS a pattern names when it is written against a value of type
    /// `tp` — `@FR-M-Unit` / `@FR-M-Variant` asked of a SLOT type rather than of a value.  The
    /// second half of the answer says whether it is a struct-enum, which is what the branches
    /// that need a payload (a repetition, an alternation, a `#lexeme` literal) require.
    ///
    /// A NULLABLE element names the same enum.  `@FR-L-Null` gives `E?` the layout of `E` —
    /// variants are numbered from 1 because 0 is the absent value — so the tag test a variant
    /// pattern builds already answers false for an absent element, which is exactly
    /// `(M-Variant)`: an absence is no variant.  Asking `Type::Enum` of the WRAPPER instead
    /// made a `vector<Tok?>` stop being a token stream: `[Id { x }]` was a parse error naming
    /// nothing, and the unit spelling `[Id]` fell through to the bare-name branch and became a
    /// BINDING that matched every element, absent ones included (loft#1410).
    ///
    /// The tagged `__nullable<S>` is NOT such an enum: its discriminant is `@FR-L-Null-Tag`'s
    /// presence bit and its two variants are the compiler's, so a pattern naming one would ask
    /// a variant question of an absence bit.  `None` keeps the element's own refusal there,
    /// which names the type the author wrote rather than the synthetic.
    pub(super) fn pattern_variant_enum(&self, tp: &Type) -> Option<(u32, bool)> {
        // Through a `&` too: a tuple element taken from a `&T` binding is that `T`'s value,
        // and a variant pattern asks its enum exactly as a direct subject does (loft#1526).
        // A value typed as one VARIANT (`w = Vn { rs: 7 }` infers `Vn`) is still a record of
        // its enum, tag and all, so its patterns name the enum's variants — the mapping the
        // top-level subject dispatch in `parse_match_inner` makes.  Asked of `Enum` alone, a
        // tuple element of variant type refused `(Vn { rs }, k)` as "Vn, which has no variants".
        if let Type::Reference(d_nr, _) = tp.peel_link()
            && self.data.def_type(*d_nr) == DefType::EnumValue
        {
            return Some((self.data.def(*d_nr).parent(), true));
        }
        // A `reference<E>` to a struct-enum (the recursive shape loft#1579's cycle refusal asks
        // for, `Add { l: reference<Expr>, … }`) is a pointer to a record of `E`: its read is
        // the record (`OpGetDbRef`), so a variant pattern asks it exactly as it asks an
        // inline field.  Unrecognised, `l: Lit { v: 0 }` fell to the scalar path, which built
        // a `Lit` and tested THAT: the arm never matched on the interpreter, `--native`
        // refused its own output, and the binding form did not parse (loft#1870).
        if let Type::Reference(d_nr, _) = tp.peel_link()
            && self.data.def_type(*d_nr) == DefType::Enum
            && self.data.def(*d_nr).attributes().iter().any(|a| {
                matches!(a.value, Value::Enum(_, _))
                    && self.data.def_type(self.data.variant_of(*d_nr, &a.name))
                        == DefType::EnumValue
            })
        {
            return Some((*d_nr, true));
        }
        let Type::Enum(e_nr, is_struct, _) = tp.peel_link() else {
            return None;
        };
        if self.nullable_payload_struct(*e_nr).is_some() {
            return None;
        }
        Some((*e_nr, *is_struct))
    }

    /// How a slice element's type is SPELLED to the author.  The tagged `__nullable<S>` is the
    /// compiler's spelling of `S?` and never belongs in a message: a repetition over a
    /// `vector<S?>` reported *"'S' is not a variant of __nullable<S>"*, which names a type the
    /// program cannot write and a question the author did not ask (loft#1410).
    pub(super) fn slice_element_name(&self, elm_tp: &Type) -> String {
        if matches!(elm_tp, Type::Enum(_, true, _))
            && let Some(struct_d) = self.data.nullable_struct_payload(elm_tp)
        {
            return format!("{}?", self.data.def(struct_d).name());
        }
        elm_tp.source_name(&self.data)
    }

    /// Consume a match arm's body without parsing it — for an arm whose PATTERN was refused, so
    /// the names that pattern would have bound do not come back as a second, misleading
    /// *"Unknown variable 'x'"* pointing into a body that is fine.  Stops after the arm's own
    /// `,`, or at the `}` that closes the match.
    pub(super) fn skip_match_arm_body(&mut self) {
        let mut depth = 0i32;
        loop {
            match &self.lexer.peek().has.clone() {
                LexItem::None => break,
                LexItem::Token(t) if depth == 0 && *t == "," => {
                    self.lexer.cont();
                    break;
                }
                LexItem::Token(t) if depth == 0 && *t == "}" => break,
                LexItem::Token(t) if *t == "{" || *t == "(" || *t == "[" => {
                    depth += 1;
                    self.lexer.cont();
                }
                LexItem::Token(t) if *t == "}" || *t == ")" || *t == "]" => {
                    depth -= 1;
                    self.lexer.cont();
                }
                _ => self.lexer.cont(),
            }
        }
    }

    /// @PLN35 L2 — is the next element a VARIANT sub-pattern of the element enum type
    /// (`Ship { carrier }` / bare `Ship`)?
    ///
    /// Peeks without consuming, so a plain binding name still falls through to the
    /// binding branch.  Asked in the TAIL as well as the head: `@FR-P-Rest` counts the fixed
    /// patterns after the rest and `@FR-P-Point` makes a variant one of them, so the tail
    /// takes the forms the head does — it just reads at a negative index.
    pub(super) fn peek_is_variant_subpattern(&mut self, elm_tp: &Type) -> bool {
        // @FR-P-Point — a plain struct `S { f… }` is a point pattern too: the element's own
        // struct name opens it, and `parse_field_sub_pattern` parses it as a field's would —
        // over a `S?` element's tagged slot and a forward-declared `S` alike.
        let rec = self
            .tagged_pointer_type(elm_tp)
            .map(|(_, pointer)| pointer)
            .or_else(|| self.forward_field_type(elm_tp));
        let elm_tp = rec.as_ref().unwrap_or(elm_tp);
        if self.undeclared_struct_pattern(elm_tp) {
            return true;
        }
        if let Type::Reference(s_nr, _) = elm_tp.peel_link()
            && self.data.def_type(*s_nr) == DefType::Struct
        {
            let s_nr = *s_nr;
            return self
                .peek_pattern_name()
                .is_some_and(|(id, _)| id == self.data.def(s_nr).name());
        }
        let Some((elm_e_nr, payload)) = self.pattern_variant_enum(elm_tp) else {
            return false;
        };
        // `a: V | b: W` — each branch of a struct enum's alternatives keeps its own name.
        if payload && self.lexer.peek_named_arg().is_some() {
            return self.sub_pattern_lists_alternatives();
        }
        // A path (`E::V`) names a variant and nothing else, so a wrong one is refused by the
        // reader that knows the enum.
        self.peek_pattern_name()
            .is_some_and(|(id, path)| path || self.data.variant_of(elm_e_nr, &id) != u32::MAX)
    }

    /// How many fixed elements follow a slice `..`, counted without consuming them.
    ///
    /// A tail element is read from the END (`-(tail_len - j)`), so its position is not known
    /// until the whole tail has been seen — which is why only a BARE NAME was ever accepted
    /// there.  A bare name defers trivially, because the bind loop runs after `]`; a variant
    /// sub-pattern or a literal emits its test AS it parses and needs the index in hand.
    /// Counting first gives every branch the index it needs, so the tail admits the element
    /// forms the head does — which is what `@FR-P-Rest` says, `t` being the count of fixed
    /// patterns after the rest, with `@FR-P-Point` making a variant one of them.
    ///
    /// ONE look-ahead over the region, reverted before the real parse.  Deliberately not a
    /// second peek over ground `peek_group_kind` has already covered: that is what corrupts
    /// the replay buffer, and this runs where no group peek has been.
    pub(super) fn count_slice_tail_elements(&mut self) -> i32 {
        let link = self.lexer.link();
        let mut depth = 0i32;
        let mut commas = 0i32;
        let mut seen_any = false;
        loop {
            if matches!(self.lexer.peek().has, LexItem::None) {
                break;
            }
            if depth == 0 && self.lexer.peek_token("]") {
                break;
            }
            if self.lexer.peek_token("{")
                || self.lexer.peek_token("(")
                || self.lexer.peek_token("[")
            {
                depth += 1;
                seen_any = true;
            } else if self.lexer.peek_token("}")
                || self.lexer.peek_token(")")
                || self.lexer.peek_token("]")
            {
                depth -= 1;
            } else if depth == 0 && self.lexer.peek_token(",") {
                commas += 1;
            } else {
                seen_any = true;
            }
            self.lexer.cont();
        }
        self.lexer.revert(link);
        if seen_any { commas + 1 } else { 0 }
    }

    /// Recover from a REFUSED slice element by swallowing the rest of the pattern through its
    /// closing `]` — what the group parsers do on the paths that succeed.
    ///
    /// Without it the refusal is followed by a first-pass cascade (*"Expect token ,"*, *"Expect
    /// token }"*, *"unexpected ')'"*) that aborts the run before the second pass emits the real
    /// reason, so the author is told about a comma instead of about the element type.  Measured
    /// on a repetition over a NON-enum element, which has always landed here.
    /// Pass 1's reading of a pattern over a subject it cannot type yet (loft#2522): every token
    /// up to the arm's `=>` at bracket depth 0.  The names the pattern binds are bound at an
    /// unknown type, as `bind_forward_capture_list` binds a variant's, so the body that reads
    /// them parses; pass 2 binds them by the real pattern.
    pub(super) fn skip_unresolved_pattern(&mut self) {
        let mut depth = 0i32;
        loop {
            match &self.lexer.peek().has.clone() {
                LexItem::None => break,
                LexItem::Token(t) if depth == 0 && (*t == "=>" || *t == "->") => break,
                LexItem::Token(t) if *t == "[" || *t == "(" || *t == "{" => {
                    depth += 1;
                    self.lexer.cont();
                }
                // A closing bracket at depth 0 is the enclosing match's own: the arm has no
                // `=>` (a malformed body), and skipping past it ran the skip to the end of the
                // file, where the arm loop never met its `}` again and spun.
                LexItem::Token(t) if depth == 0 && (*t == "]" || *t == ")" || *t == "}") => break,
                LexItem::Token(t) if *t == "]" || *t == ")" || *t == "}" => {
                    depth -= 1;
                    self.lexer.cont();
                }
                LexItem::Identifier(name) if name != "_" && name != "if" => {
                    let name = name.clone();
                    self.lexer.cont();
                    // A name followed by `(` or `{` is a variant or a struct, not a capture.
                    if !self.lexer.peek_token("(") && !self.lexer.peek_token("{") {
                        // Not marked defined: pass 2 binds the name to a variable of its own
                        // pattern, and this one stays unknown and unread.
                        let v = self.create_var(
                            crate::variables::VarName::written(&name),
                            &Type::Unknown(0),
                        );
                        if v != u16::MAX {
                            let before = self.name_capture(&name, v);
                            self.pattern_binds_pending.push((name, before));
                        }
                    }
                }
                _ => self.lexer.cont(),
            }
        }
    }

    pub(super) fn skip_rest_of_slice(&mut self) {
        // A slice pattern may hold another one, whose `]` is not this one's.
        let mut inner = 0;
        while !matches!(self.lexer.peek().has, LexItem::None) {
            if self.lexer.peek_token("[") {
                inner += 1;
            } else if self.lexer.peek_token("]") {
                if inner == 0 {
                    break;
                }
                inner -= 1;
            }
            self.lexer.cont();
        }
        self.lexer.token("]");
    }

    /// The integer-discriminant read `OpConvIntFromEnum(OpGetEnum(elem, 0))` for a
    /// struct-enum element value — the same tag read a top-level struct-enum match
    /// emits, used by a slice-element alternation to tag-test each branch.
    pub(crate) fn elem_tag_int(&mut self, elem: Value) -> Value {
        let get_enum = self.cl("OpGetEnum", &[elem, Value::Int(0)]);
        self.cl("OpConvIntFromEnum", &[get_enum])
    }

    /// @PLN35 Phase 4.3 — the single `read(pos)` seam for a slice element.  EVERY element
    /// read in a slice pattern goes through here: `get_field(elm_type, whole, OpGetVector(v,
    /// size, pos))`.  `pos` is a `Value` — a compile-time `Int` for a fixed position today, a
    /// runtime `Var` (or `pos + offset`) once a variable-width alternation advances a cursor.
    /// Funnelling all reads here is what lets a streamed/accumulating backing (Phase 7)
    /// replace the read without touching the match logic — so do NOT open-code
    /// `OpGetVector` + `get_field` at a slice element site; call this.
    pub(super) fn read_slice_elem(
        &mut self,
        v: u16,
        elm_size: &Value,
        elm_tp: &Type,
        pos: Value,
    ) -> Value {
        // @PLN35 PC1 — in CURSOR mode a forward read `v[i]` is relative to the cursor's current
        // `pos`, so it becomes `source[pos + i]`.  Only non-negative literal positions are offset
        // (a negative/tail read has no meaning for a prefix cursor and is rejected upstream).
        let pos = match self.match_cursor {
            Some((_, _, _, pos_var)) if matches!(&pos, Value::Int(i) if *i >= 0) => self.conv_op(
                "+",
                Value::Var(pos_var),
                pos,
                self.count_type(),
                self.count_type(),
            ),
            _ => pos,
        };
        // `@FR-H-Stride` — a linked element's slot is its record id, so the read derefs it, as
        // `v[i]` and the walk of a `for` do; read at the stride, the id's bytes were taken for
        // the record and every pattern over a vector of a linked struct failed to match.
        let get = if self.element_is_linked(elm_tp) {
            self.cl("OpVectorRef", &[Value::Var(v), pos])
        } else {
            self.cl("OpGetVector", &[Value::Var(v), elm_size.clone(), pos])
        };
        // `@FR-G-Mono` — a TYPE VARIABLE's element has no width or read until an instance
        // binds it: the read stays bare at the variable's stride marker, and the monomorph
        // gives it both, as it does `v[i]`'s (P7-D3).
        if self.type_var_elem_stride(elm_tp).is_some() {
            return match self.element_value(get.clone(), elm_tp) {
                Some((read, _)) => read,
                None => get,
            };
        }
        // @FR-H-Stride — the WIDTH of the read is the declared TYPE's.  The general path below
        // reaches `get_val` through `get_field(_, usize::MAX, _)`, which re-derives the type from
        // the DEF (`attr_type` answers `def.returned` for `usize::MAX`) — and a def cannot carry a
        // width, because the one `integer` def serves all seven.  So a narrow element was read
        // EIGHT bytes wide however the vector was declared, and `[a, .., z]` over a `vector<u8>`
        // answered `21542142465` = `0x05_04_03_02_01`, the five elements swallowed whole.
        // `get_val` already selects the narrow read op from the spec when the alias
        // is absent; it just has to be given the type the caller still holds.
        if let Some((_, nullable, _)) = crate::data::Data::narrow_vector_element(elm_tp) {
            self.expr_not_null = !nullable;
            self.expr_not_null_name.clear();
            return self.get_val(elm_tp, nullable, 0, get, u32::MAX);
        }
        // A function value's element is its number, read as the pair a local of the type holds.
        if matches!(elm_tp.base(), Type::Function(..)) {
            return self.get_val(elm_tp, false, 0, get, u32::MAX);
        }
        // A TUPLE element is stored as a `__tuple<…>` record and lives on the stack as its
        // members (`@FR-T-Record`), so the read unboxes the element's DbRef member by member —
        // the one read `v[i]` makes.  Handed the DbRef itself, a `vector<(…)>` slice binding
        // read garbage on the interpreter's stack layout and failed to compile on `--native`.
        if let Type::Tuple(elems) = elm_tp.base() {
            return self.unbox_tuple_from_dbref(get, elems);
        }
        let td = self.data.type_def_nr(elm_tp);
        self.get_field(td, usize::MAX, get)
    }

    /// `@FR-G-Mono` — the stride marker a slice pattern reads a TYPE VARIABLE's element at:
    /// the variable, an open instance or an open tuple names it (`Parser::type_var_stride`,
    /// @PLN165 C2), as `parse_vector_index` does for `v[i]`.  `None` for an element whose
    /// type is known here.  Measured with `element_store_size` instead, the placeholder's
    /// own 12 bytes were baked in, which the monomorph does not recognise: a rest in a
    /// generic slice match crashed on a `text` and was refused by the C backend on a scalar
    /// (P7-D3).
    pub(super) fn type_var_elem_stride(&mut self, elm_tp: &Type) -> Option<i32> {
        if let Some(open) = self.open_tuple_of(elm_tp) {
            return Some(Self::type_var_stride(open));
        }
        match elm_tp.base() {
            Type::Reference(tv, _) | Type::Enum(tv, _, _)
                if self.data.is_type_var_placeholder(*tv) || self.data.is_open_instance(*tv) =>
            {
                Some(Self::type_var_stride(*tv))
            }
            _ => None,
        }
    }

    /// @PLN35 Phase 7 — the LENGTH half of the match Cursor seam (`read_slice_elem` is the READ
    /// half).  The match engine asks the subject "how long are you?" ONLY through here, so a future
    /// STREAMING cursor can answer differently (pull-to-exhaustion / `max_lookahead`-bounded)
    /// without any match logic changing.  The vector cursor emits `OpLengthVector`, byte-identical
    /// to the inline calls this replaced.
    pub(super) fn cursor_len(&mut self, v: u16) -> Value {
        self.cl("OpLengthVector", &[Value::Var(v)])
    }

    /// @PLN35 Phase 7 (Path B, step 2a) — materialise a coroutine `iterator<T>` match subject into a
    /// fresh `vector<T>` buffer (EAGER pull), so the existing vector-match machinery runs over it.
    /// Emits `gen = subject; done = false; buf = []; while !done { x = next(gen); if exhausted(gen)
    /// { done = true } else { buf += [x] } }` and returns `(buf_var, setup_ops)`.  The pull uses
    /// explicit `OpCoroutineNext`/`OpCoroutineExhausted` in a `while` — a `for` over a STORED
    /// coroutine hangs.  A lazy per-read pull is the step-2b refinement behind the Cursor seam.
    pub(super) fn collect_iterator_subject(
        &mut self,
        subject: Value,
        iter_tp: &Type,
        elm_tp: &Type,
        match_pos: &crate::lexer::Position,
    ) -> (u16, Type, Vec<Value>) {
        let vec_tp = Type::Vector(Box::new(elm_tp.clone()), Deps::none());
        let buf = self.create_unique("stream_buf", &vec_tp);
        self.vars.defined(buf);
        let gen_var = self.create_unique("stream_gen", iter_tp);
        self.vars.defined(gen_var);
        let done = self.create_unique("stream_done", &Type::Boolean);
        self.vars.defined(done);
        let x = self.create_unique("stream_x", elm_tp);
        self.vars.defined(x);
        // A RECORD-valued yield hands back a DbRef into the coroutine's own frame, which
        // lives in the STACK store — `x` names it, and the append below deep-copies it into
        // the buffer (`OpCopyRecord`), so the buffer owns the copy and `x` owns nothing.
        // Scope cleanup did not know that and emitted `OpFreeRef(_stream_x_1)` at the end of
        // every pull iteration, whole-store freeing a stack-record ref: `BUG (#306)` on each
        // run of `match <iterator<StructEnum>>`, and only the store-0 guard stopped it from
        // taking the eval stack with it.  Same fact as `elm` below, one step
        // earlier in the same loop.
        //
        // Gated on the record case rather than set for every element type: `skip_free` is one
        // bit for all free kinds, and a `text` element's `x` holds a String the caller DOES
        // own — suppressing its `OpFreeText` would trade this wrong free for a leak of one
        // string per yield.  A scalar emits no free at all, so it never reaches either.
        if matches!(
            elm_tp.base(),
            Type::Reference(_, _) | Type::Enum(_, true, _) | Type::Vector(_, _)
        ) {
            self.vars.set_skip_free(x);
        }
        let ed_nr = self.data.type_def_nr(elm_tp);
        let elm = self.create_unique("stream_elm", &Type::Reference(ed_nr, Deps::none()));
        self.vars.defined(elm);
        // `elm` is a TRANSIENT ref to the record just appended into `buf` — it belongs to the
        // buffer, not to `elm`.  Without skip_free, scope cleanup emits `OpFreeRef(elm)` after the
        // append and frees that record (harmless for an inline int, but it frees the string for a
        // `text` element — the null-value bug).  The comprehension avoids this via a buffer-db dep.
        self.vars.set_skip_free(elm);

        // `vector_db` takes the ELEMENT type: handed `vec_tp`, the buffer's store was typed
        // `vector<vector<E>>`, and its release could not see the records it holds.
        let mut setup: Vec<Value> = self.vector_db(elm_tp, buf);
        setup.push(v_set(gen_var, subject));
        setup.push(v_set(done, Value::Boolean(false)));

        let mut next_args = vec![Value::Var(gen_var)];
        next_args.extend(self.step_operands(elm_tp));
        let next_call = self.cl("OpCoroutineNext", &next_args);
        let exhausted = self.cl("OpCoroutineExhausted", &[Value::Var(gen_var)]);
        // The append a `[for x in <iter> { x }]` comprehension emits, through its one home:
        // this buffer carried its own copy, which wrote a `vector<T>` element as a scalar and
        // so refused every element type but a scalar, text or struct-enum.
        let mut append_ops = self.append_element_ops(buf, elm_tp, elm, Value::Var(x));
        // `@FR-G-Own`: a value the generator hands over is `x`'s own, so the append MOVES it
        // into the buffer — the copy frees `x`'s store (`COPY_FREE_SOURCE`) and runs no drop
        // hook, since the resource went with the copy the buffer releases.  `x` stays
        // `skip_free`: nothing is left for its scope end to release.
        if crate::coroutine_layout::yield_handed_over(elm_tp) {
            let copy_d = self.data.def_nr("OpCopyRecord");
            for op in &mut append_ops {
                if let Value::Call(d, args) = op.unspan_mut()
                    && *d == copy_d
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if *v == x)
                    && let Some(Value::Int(tp)) = args.get_mut(2).map(Value::unspan_mut)
                {
                    *tp |= i32::from(crate::keys::COPY_FREE_SOURCE);
                }
            }
        }
        let append = v_block(append_ops, Type::Void, "stream append");
        // `@FR-P-IterBound` — the pull is BOUNDED by `max_lookahead`, and exceeding it is a
        // defined runtime error, never a hang.  The subject is materialised before
        // the patterns run (`35p-iterator-match.loft`), so an endless source had no ceiling and
        // filled memory on both backends — 2 GB in 18 s on `--native`.  The count is of
        // elements APPENDED, and the stop is `panic`, the language's defined error: it names
        // the `match`, the bound and the switch, and runs on both backends alike.  The bound is
        // a compile-time constant, `LOFT_MAX_LOOKAHEAD` (default one million, `0` = unbounded):
        // far above any pattern a program matches over a finite source, far below an
        // allocation that takes the machine down.
        let limit = max_lookahead();
        let append = if limit > 0 {
            let n = self.create_unique("stream_n", &self.count_type());
            self.vars.defined(n);
            setup.push(v_set(n, Value::Int(0)));
            let bump = self.cl("OpAddInt", &[Value::Var(n), Value::Int(1)]);
            let over = self.cl("OpLtInt", &[Value::Int(limit), Value::Var(n)]);
            let stop = Value::Call(
                self.data.def_nr("n_panic"),
                vec![
                    Value::str(&format!(
                        "a `match` over an iterator read more than {limit} elements (max_lookahead) — \
                         the source may be endless; bound it, or raise LOFT_MAX_LOOKAHEAD"
                    )),
                    self.site_file(match_pos.file.as_str()),
                    Value::Int(match_pos.line as i32),
                ],
            );
            v_block(
                vec![v_set(n, bump), v_if(over, stop, Value::Null), append],
                Type::Void,
                "stream bounded append",
            )
        } else {
            append
        };
        let loop_body = vec![
            v_if(Value::Var(done), Value::Break(0), Value::Null),
            v_set(x, next_call),
            v_if(exhausted, v_set(done, Value::Boolean(true)), append),
        ];
        setup.push(v_loop(loop_body, "stream pull"));
        // `@FR-B-View`: the buffer views the `__vdb` store `vector_db` minted for it, and its
        // type now says so.  The match subject is typed from what this returns, so handing back
        // the dep-less `vec_tp` made `_match_subj_N` an owner of `__vdb_N`'s store beside
        // `__vdb_N` itself — two frees of one store at the match's end.
        let buf_tp = self.vars.tp(buf).clone();
        (buf, buf_tp, setup)
    }

    /// @PLN35 (`@FR-P-Cap-Fresh`) — materialise a named `..rest` sub-slice `v[lo .. hi]` into a
    /// FRESH independent `vector<T>` (`rest_var`), by reusing the proven compile-time
    /// slice-materialise path
    /// (`materialize_iterator` over a minimal index-range `Iter`).  `lo`/`hi` are `Value`s: a
    /// compile-time `Int(head_len)` / `len − tail_len` for a fixed-arity slice, or a runtime
    /// cursor `Var(pos)` / `len` once a variable-width alternation determines the head width
    /// (Phase 4.3 step 5).  Reads from the subject SOURCE var `v` (not the `_match_subj` copy),
    /// matching the `x = v[lo..hi]` path.  Pushes the materialisation into `bindings`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn materialize_named_rest(
        &mut self,
        v: u16,
        elm_tp: &Type,
        elm_size: &Value,
        rest_var: u16,
        vec_tp: &Type,
        lo_val: Value,
        hi_val: Value,
        step: i32,
        bindings: &mut Vec<Value>,
    ) {
        // A pattern binding is a NEW binding (`@FR-B-Scope`): the arm binds its names fresh, and
        // an earlier `match` that bound the same name in a block that has ended left only a type
        // carrying ITS store's dep.  Read through that dep, `vector_needs_db` lowered this bind as
        // a reassignment (`OpClearVector` + refill) with no declaring `Set`, so the scope pass had
        // nothing to split and native — which declares the first binding inside its own arm —
        // could not see the name: two `match`es binding one `..rest` or `(xs: V)*` did not
        // compile.  Starting from the owned type makes it the fresh bind it is.
        self.vars
            .set_type(rest_var, vec_tp.with_deps(&Deps::none()));
        let lo_slot = self.create_unique("rest_lo", &self.count_type());
        let hi_slot = self.create_unique("rest_hi", &self.count_type());
        let idx = self.create_unique("rest_idx", &self.count_type());
        let null_idx = self.null(&self.count_type());
        let init = Value::Insert(vec![
            v_set(lo_slot, lo_val),
            v_set(hi_slot, hi_val),
            v_set(idx, null_idx),
        ]);
        // index step: `idx = !idx ? lo : idx + step ; if hi <= idx break ; idx`.  `step` is 1 for
        // a contiguous sub-slice (`..rest`, a bare `(V)*` run) and 2 for a SEPARATED run
        // `(V)*(Sep)` — the V's sit at every other index (V Sep V Sep …), so a stride of 2 skips
        // the separators.  `!idx` is a NULL test (the null sentinel is i32::MIN, not 0), so a `lo`
        // of 0 seeds correctly and never re-triggers the first-iteration branch.
        let bump = self.conv_op(
            "+",
            Value::Var(idx),
            Value::Int(step),
            self.count_type(),
            self.count_type(),
        );
        let not_idx = self.single_op("!", Value::Var(idx), self.count_type());
        let advance = v_set(idx, v_if(not_idx, Value::Var(lo_slot), bump));
        let past_end = self.conv_op(
            "<=",
            Value::Var(hi_slot),
            Value::Var(idx),
            self.count_type(),
            self.count_type(),
        );
        let brk = v_if(past_end, Value::Break(0), Value::Null);
        let idx_block = v_block(
            vec![advance, brk, Value::Var(idx)],
            self.count_type(),
            "Iter range",
        );
        // Element read must match the slice-subscript builder in `fields.rs`
        // (`parse_vector_index`): a linked struct derefs its record pointer, a
        // base/primitive wraps with `get_val` (e.g. `OpGetInt`/`OpGetText`), a
        // tuple unboxes, and an inline struct stays the RAW record DbRef so
        // `materialize_iterator`'s `OpCopyRecord` deep-copies it.
        let elm_type_def = match self.data.type_elm(elm_tp) {
            u32::MAX => self.data.source_nr(0, "reference"),
            e => e,
        };
        let known = self.data.def(elm_type_def).known_type();
        let elm_read = if self.database.is_linked(known) {
            self.cl("OpVectorRefNullable", &[Value::Var(v), idx_block])
        } else {
            let mut r = self.cl(
                "OpGetVectorNullable",
                &[Value::Var(v), elm_size.clone(), idx_block],
            );
            if self.database.is_base(known) || matches!(elm_tp.base(), Type::Function(..)) {
                r = self.get_val(elm_tp, matches!(elm_tp, Type::Optional(_)), 0, r, u32::MAX);
            } else if let Type::Tuple(elems) = elm_tp {
                let elems = elems.clone();
                r = self.unbox_tuple_from_dbref(r, &elems);
            }
            r
        };
        let next = v_block(vec![elm_read], elm_tp.clone(), "Vector Index");
        let mut mat = Value::Iter(
            u16::MAX,
            Box::new(init),
            Box::new(next),
            Box::new(Value::Null),
        );
        // A VIEW-read element type (a DbRef INTO the subject) needs a borrow dep on the transient
        // per-iteration read temp so the free-analysis frees each read once (via the copy source),
        // not double-freeing the subject; text/scalar take NO dep (owned copy / no DbRef).
        let elm_borrowed = Self::element_view_of(elm_tp, v);
        let iter_tp = Type::Iterator(
            Box::new(elm_borrowed),
            Box::new(Type::Null),
            crate::data::CursorKeeps::NONE,
        );
        self.materialize_iterator(
            &mut mat,
            &iter_tp,
            &Value::Var(rest_var),
            vec_tp,
            rest_var,
            "=",
        );
        // `rest`'s elements are deep-copied (OpCopyRecord) into its own store — INDEPENDENT of the
        // subject — so reset the ELEMENT type to the clean `elm_tp` while PRESERVING `rest`'s
        // vector-level deps (the fresh-store dep `materialize_iterator` set); leaving the element
        // borrow-dep would make the analysis treat `rest` as borrowing the subject → a leak.
        if let Type::Vector(_, vdeps) = self.vars.tp(rest_var).clone() {
            self.vars
                .set_type(rest_var, Type::Vector(Box::new(elm_tp.clone()), vdeps));
        }
        bindings.push(mat);
    }

    /// @PLN35 slice 2 — collect a per-iteration FIELD projection from a struct-enum repetition
    /// run `( V { field } )*`.  Like `materialize_named_rest`, but the per-element read projects
    /// `variant.field` (`get_field`) instead of the whole element, so the result is a fresh
    /// `vector<field_type>`.  The run already tag-tested every element against
    /// `variant_def_nr`, so the field read is valid at each index.  A scalar/text field is an
    /// OWNED value; a heap field is a view into the subject and is read under a borrow dep, as a
    /// whole element is — either way `materialize_iterator` copies it into the projection.
    /// Reads `v[lo..hi]` with `step` (2 for a separated run `(V)*(Sep)`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn materialize_field_projection(
        &mut self,
        v: u16,
        elm_size: &Value,
        elm_tp: &Type,
        variant_def_nr: u32,
        attr_idx: usize,
        field_type: &Type,
        proj_var: u16,
        proj_vec_tp: &Type,
        lo_val: Value,
        hi_val: Value,
        step: i32,
        bindings: &mut Vec<Value>,
    ) {
        // A fresh binding, for `materialize_named_rest`'s reason.
        self.vars
            .set_type(proj_var, proj_vec_tp.with_deps(&Deps::none()));
        let lo_slot = self.create_unique("proj_lo", &self.count_type());
        let hi_slot = self.create_unique("proj_hi", &self.count_type());
        let idx = self.create_unique("proj_idx", &self.count_type());
        let null_idx = self.null(&self.count_type());
        let init = Value::Insert(vec![
            v_set(lo_slot, lo_val),
            v_set(hi_slot, hi_val),
            v_set(idx, null_idx),
        ]);
        // Same index step as `materialize_named_rest`: `idx = !idx ? lo : idx + step; if hi <= idx
        // break; idx`.  `!idx` is a NULL test (sentinel i32::MIN), so a `lo` of 0 seeds correctly.
        let bump = self.conv_op(
            "+",
            Value::Var(idx),
            Value::Int(step),
            self.count_type(),
            self.count_type(),
        );
        let not_idx = self.single_op("!", Value::Var(idx), self.count_type());
        let advance = v_set(idx, v_if(not_idx, Value::Var(lo_slot), bump));
        let past_end = self.conv_op(
            "<=",
            Value::Var(hi_slot),
            Value::Var(idx),
            self.count_type(),
            self.count_type(),
        );
        let brk = v_if(past_end, Value::Break(0), Value::Null);
        let idx_block = v_block(
            vec![advance, brk, Value::Var(idx)],
            self.count_type(),
            "Iter range",
        );
        // Read the enum element at `idx` the same way the head sub-pattern path does
        // (`read_slice_elem` → an enum value `get_field` can read from), then project the field.
        let elm_read = self.read_slice_elem(v, elm_size, elm_tp, idx_block);
        let field_read = self.get_field(variant_def_nr, attr_idx, elm_read);
        let next = v_block(vec![field_read], field_type.clone(), "Field projection");
        let mut mat = Value::Iter(
            u16::MAX,
            Box::new(init),
            Box::new(next),
            Box::new(Value::Null),
        );
        // `@FR-H-Alloc` — a HEAP field (a vector, a struct, a struct-enum) is a VIEW into the
        // subject's store, exactly as a whole element is, so the per-element read carries the
        // same borrow dep `materialize_named_rest` gives it: typed as an owned value, its
        // scope-end free released the SUBJECT's record on every iteration.  Each one
        // is deep-copied into the projection; a scalar or text field is unchanged.
        let field_borrowed = Self::element_view_of(field_type, v);
        let iter_tp = Type::Iterator(
            Box::new(field_borrowed),
            Box::new(Type::Null),
            crate::data::CursorKeeps::NONE,
        );
        self.materialize_iterator(
            &mut mat,
            &iter_tp,
            &Value::Var(proj_var),
            proj_vec_tp,
            proj_var,
            "=",
        );
        // The copies are the projection's own, so its ELEMENT type drops the borrow again while
        // keeping the vector-level deps `materialize_iterator` set — as `materialize_named_rest`.
        if let Type::Vector(_, vdeps) = self.vars.tp(proj_var).base().clone() {
            self.vars
                .set_type(proj_var, Type::Vector(Box::new(field_type.clone()), vdeps));
        }
        bindings.push(mat);
    }

    /// @PLN35 Phase 6.3 — is the next token the start of a LITERAL slice element (`[ 1, … ]`,
    /// `[ "kw", … ]`, `[ 'c', … ]`, `[ -1, … ]`)?  A pure peek — consumes nothing.
    pub(super) fn peek_is_slice_literal(&self) -> bool {
        matches!(
            self.lexer.peek().has,
            LexItem::Integer(..)
                | LexItem::Long(_)
                | LexItem::Float(..)
                | LexItem::Single(_)
                | LexItem::CString(_)
                | LexItem::Character(_)
        ) || self.lexer.peek_token("-")
            // A boolean literal is one too (`slice_literal_compatible` takes it): without
            // these the element read `[true]` as nothing and the arm did not parse (P7-G1).
            || self.lexer.peek_token("true")
            || self.lexer.peek_token("false")
    }

    /// `@FR-P-Alt`, `@FR-P-Range` — does the literal the parser stands at go on as an alternation
    /// (`7 | 8`) or a range (`7..9`, `7..=9`)?  One token past the literal is read and given
    /// back: nothing is consumed.  False at any token that starts no literal.
    pub(super) fn peek_literal_goes_on(&mut self) -> bool {
        if !self.peek_is_slice_literal() {
            return false;
        }
        let link = self.lexer.link();
        if self.lexer.peek_token("-") {
            self.lexer.cont();
        }
        self.lexer.cont();
        let on = self.lexer.peek_token("|")
            || self.lexer.peek_token("..")
            || self.lexer.peek_token("..=");
        self.lexer.revert(link);
        on
    }

    /// @PLN35 Phase 6.3 — may a literal of `lit_tp` match a slice element of `elm_tp`?  Same
    /// category (numeric / text / character / boolean), allowing the int→float widening the
    /// expression parser already applies to a numeric literal.
    fn slice_literal_compatible(elm_tp: &Type, lit_tp: &Type) -> bool {
        matches!(
            (elm_tp.base(), lit_tp.base()),
            (Type::Integer(_), Type::Integer(_))
                | (Type::Float, Type::Float | Type::Integer(_))
                | (Type::Single, Type::Single | Type::Float | Type::Integer(_))
                | (Type::Text(_), Type::Text(_))
                | (Type::Character, Type::Character)
                | (Type::Boolean, Type::Boolean)
        )
    }

    /// @PLN35 Phase 6.3 (`#lexeme`) — desugar a LITERAL slice element `[ "fn", … ]` on a
    /// struct-enum (token) element into a match against the `#lexeme` field.  A bare `"fn"`
    /// matches iff the element is SOME variant whose `#lexeme` field (compatible with the
    /// literal's type) equals the literal — an OR over the eligible variants of
    /// `tag(v[pos]) == disc && v[pos].<lexeme> == lit`.  The field read sits inside the tag
    /// test's `then`, so a non-matching variant never reads at the wrong offset.  Returns the
    /// condition, or `None` if the enum has no `#lexeme` field the literal can match.
    #[allow(clippy::too_many_arguments)]
    fn build_lexeme_literal_match(
        &mut self,
        e_nr: u32,
        v: u16,
        elm_size: &Value,
        elm_tp: &Type,
        pos: &Value,
        lit: &Value,
        lit_tp: &Type,
    ) -> Option<Value> {
        let variant_names: Vec<String> = self
            .data
            .def(e_nr)
            .attributes()
            .iter()
            .map(|a| a.name.clone())
            .collect();
        let mut acc: Option<Value> = None;
        for vname in variant_names {
            let vdef = self.data.variant_of(e_nr, &vname);
            if vdef == u32::MAX {
                continue;
            }
            // The variant's `#lexeme` field (skip attr 0, the discriminant) of a type the
            // literal can match.
            let lex = self
                .data
                .def(vdef)
                .attributes()
                .iter()
                .enumerate()
                .skip(1)
                .find(|(_, a)| a.lexeme && Self::slice_literal_compatible(&a.typedef, lit_tp))
                .map(|(i, a)| (i, a.typedef.clone()));
            let Some((lex_idx, lex_tp)) = lex else {
                continue;
            };
            let disc = self.variant_disc(e_nr, true, vdef, &vname);
            let tag_elem = self.read_slice_elem(v, elm_size, elm_tp, pos.clone());
            let tag = self.elem_tag_int(tag_elem);
            let tag_eq = self.cl("OpEqInt", &[tag, Value::Int(disc)]);
            let field_elem = self.read_slice_elem(v, elm_size, elm_tp, pos.clone());
            let field = self.get_field(vdef, lex_idx, field_elem);
            let field_eq = self.conv_op("==", field, lit.clone(), lex_tp, lit_tp.clone());
            let branch = v_if(tag_eq, field_eq, Value::Boolean(false)); // tag && field
            acc = Some(match acc {
                Some(a) => v_if(a, Value::Boolean(true), branch), // a || branch
                None => branch,
            });
        }
        acc
    }

    /// @PLN35 Phase 6.3 — the equality condition for a LITERAL element at `pos` (a position
    /// VALUE, so callers pass `Int(i)` for a head element or `Int(-(tail_len-j))` for a tail
    /// element read from the end).  A SCALAR element compares directly; a STRUCT-ENUM element
    /// matches its `#lexeme` field.  `None` = the literal cannot match this element type.
    pub(super) fn build_literal_match(
        &mut self,
        v: u16,
        elm_size: &Value,
        elm_tp: &Type,
        pos: &Value,
        lit: &Value,
        lit_tp: &Type,
    ) -> Option<Value> {
        if let Some((e_nr, true)) = self.pattern_variant_enum(elm_tp) {
            self.build_lexeme_literal_match(e_nr, v, elm_size, elm_tp, pos, lit, lit_tp)
        } else if Self::slice_literal_compatible(elm_tp, lit_tp) {
            let read = self.read_slice_elem(v, elm_size, elm_tp, pos.clone());
            Some(self.conv_op("==", read, lit.clone(), elm_tp.clone(), lit_tp.clone()))
        } else {
            None
        }
    }

    /// @PLN35 — the diagnostic when a literal slice element cannot match `elm_tp` (raised when
    /// `build_literal_match` returns `None`): a `#lexeme` hint for a struct-enum, a type mismatch
    /// for a scalar.
    pub(super) fn slice_literal_mismatch(&mut self, elm_tp: &Type, lit_tp: &Type) {
        if let Some((e_nr, true)) = self.pattern_variant_enum(elm_tp) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "{} has no `#lexeme` field a {} literal can match — mark a field `#lexeme` or write the variant pattern",
                self.data.def(e_nr).name(),
                lit_tp.source_name(&self.data)
            );
        } else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "a {} literal cannot match a {} slice element",
                lit_tp.source_name(&self.data),
                elm_tp.source_name(&self.data)
            );
        }
    }

    /// @PLN35 — ONE lexical look-ahead (no parser side effects) at a `(` in a slice pattern
    /// that classifies the group in a single save/revert.  (Two sequential peeks over the same
    /// region corrupt the lexer's replay buffer — a later peek reads stale state — so all the
    /// group kinds share this one scan.)  Skips an optional `name:` capture prefix and a
    /// balanced `{ … }` body, then decides from the token following the FIRST variant
    /// sub-pattern — stopping there so a non-routed group `(A | B)` does not over-scan and
    /// shift a downstream diagnostic column (`revert` restores `peek` but, by design, not the
    /// forward scan `position` that error rendering reads):
    ///   • another identifier    → branch 1 is a sequence         → `Alt` (multi-element)
    ///   • `)` then `?`           → optional `(A)?`                → `Alt` (degenerate `(A|ε)`)
    ///   • `)` then `*` / `+`     → repetition `(A)*` / `(A)+`     → `Repetition`
    ///   • anything else (`|`, `)` bare, `,`) → single-element alt / bare group → `Other`
    pub(super) fn peek_group_kind(&mut self) -> SliceGroupKind {
        let save = self.lexer.link();
        self.lexer.cont(); // past `(`
        let mut kind = SliceGroupKind::Other;
        if matches!(self.lexer.peek().has, LexItem::Identifier(_)) {
            self.lexer.cont(); // first identifier (a `name:` prefix or the variant itself)
            if self.lexer.peek_token(":") {
                // it was a `name:` capture prefix — the variant name follows.
                self.lexer.cont(); // `:`
                if matches!(self.lexer.peek().has, LexItem::Identifier(_)) {
                    self.lexer.cont(); // variant name
                }
            }
            while self.lexer.peek_token("::") {
                self.lexer.cont();
                if matches!(self.lexer.peek().has, LexItem::Identifier(_)) {
                    self.lexer.cont();
                }
            }
            if self.lexer.peek_token("{") {
                let mut depth = 0i32;
                loop {
                    match &self.lexer.peek().has.clone() {
                        LexItem::Token(t) if *t == "{" => {
                            depth += 1;
                            self.lexer.cont();
                        }
                        LexItem::Token(t) if *t == "}" => {
                            depth -= 1;
                            self.lexer.cont();
                            if depth == 0 {
                                break;
                            }
                        }
                        LexItem::None => break,
                        _ => self.lexer.cont(),
                    }
                }
            }
            if matches!(self.lexer.peek().has, LexItem::Identifier(_)) {
                // a second variant name → branch 1 is a sequence (multi-element alt).
                kind = SliceGroupKind::Alt;
            } else if self.lexer.peek_token(")") {
                // `(A)` — the suffix after `)` decides: `?` optional, `*`/`+` repetition.
                self.lexer.cont();
                if self.lexer.peek_token("?") {
                    kind = SliceGroupKind::Alt;
                } else if self.lexer.peek_token("*") || self.lexer.peek_token("+") {
                    kind = SliceGroupKind::Repetition;
                }
            }
        }
        self.lexer.revert(save);
        kind
    }

    /// @PLN35 slice 1 — is the upcoming slice element a scalar type-annotated capture
    /// `name : Type` (optionally with a `*` / `+` repetition postfix)?  Returns
    /// `Some(is_repetition)` when the shape matches, else `None`, also for a constant behind the
    /// name (`w: LOW`), a pattern of its own (`@FR-P-Position`).  ONE save/revert look-ahead —
    /// robust to the `peek_named_arg` that follows it now the `cont()` replay-buffer duplicate
    /// is fixed (see `lexer::test::link_revert_repeatable_same_region`).
    pub(super) fn peek_scalar_type_capture(&mut self, elm_tp: &Type) -> Option<bool> {
        if !matches!(self.lexer.peek().has, LexItem::Identifier(_)) {
            return None;
        }
        let save = self.lexer.link();
        let mut res = None;
        self.lexer.cont(); // name
        if self.lexer.peek_token(":") {
            self.lexer.cont(); // `:`
            // A `_` after `:` is the wildcard sub-pattern (`name:_`), not a type — leave it to
            // the `name:pat` path.  A real type name identifies the scalar capture.
            if matches!(&self.lexer.peek().has, LexItem::Identifier(id) if id != "_")
                && !self.peek_constant_pattern(elm_tp)
            {
                self.lexer.cont(); // Type
                // A `{` after the name opens a plain-struct PATTERN (`p: Pt { x: 3 }`): that is
                // `name: pattern`, not a type annotation.
                if !self.lexer.peek_token("{") {
                    res = Some(self.lexer.peek_token("*") || self.lexer.peek_token("+"));
                }
            }
        }
        self.lexer.revert(save);
        res
    }

    /// A second variable-length part of a slice pattern is refused; its name is still declared
    /// (as the `vector` it would have bound) so the arm body parses without a cascade.
    pub(super) fn declare_refused_rest(&mut self, name: &str, elm_tp: &Type) {
        let vec_tp = Type::Vector(Box::new(elm_tp.clone()), Deps::none());
        let nr = self.pattern_binding(name, &vec_tp);
        self.vars.defined(nr);
    }

    /// `@FR-E-Is` × `@FR-N-Guard` — `expr is [not] [Qual::]V₁ [{ f̄₁ }] | [Qual::]V₂ [{ f̄₂ }] | …`.
    pub(crate) fn parse_is_variant(
        &mut self,
        code: &mut Value,
        subject_type: &Type,
        first_variant: &str,
        negated: bool,
    ) -> Type {
        let raw_subject = subject_type.peel_link();
        let Some((e_nr, is_struct)) = self.resolve_is_subject_enum(raw_subject, negated) else {
            return Type::Boolean;
        };
        let mut arms: Vec<IsVariantArm> = Vec::new();
        let mut subject = IsSubject {
            place: code.clone(),
            tp: raw_subject.clone(),
            held: Vec::new(),
        };
        let Some(mut cur_name) = self.resolve_is_variant_ref(first_variant, e_nr) else {
            self.skip_remaining_is_arms();
            return Type::Boolean;
        };
        loop {
            let Some(arm) = self.parse_is_arm(e_nr, is_struct, &cur_name, &mut subject) else {
                return Type::Boolean;
            };
            arms.push(arm);
            if !self.lexer.has_token("|") {
                break;
            }
            let Some(next_ident) = self.lexer.has_identifier() else {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Expected variant name after `|` in `is` test"
                    );
                }
                break;
            };
            let Some(next_name) = self.resolve_is_variant_ref(&next_ident, e_nr) else {
                self.skip_remaining_is_arms();
                return Type::Boolean;
            };
            cur_name = next_name;
        }
        let any_capture = arms.iter().any(|a| a.has_capture);
        if arms.len() > 1 || any_capture {
            self.hold_is_subject(&mut subject);
        }
        let IsSubject {
            place: stable_subject,
            held: mut condition,
            ..
        } = subject;
        if any_capture {
            if negated && self.is_neg_capture_pos.is_none() {
                self.is_neg_capture_pos = arms.iter().find_map(|a| a.capture_pos);
            }
            self.bind_is_captures(&arms, &stable_subject, negated);
            if let Some(last_cap) = arms.last().filter(|a| a.has_capture) {
                self.check_is_capture_follower(last_cap, &stable_subject, negated);
            }
        }
        let check = self.build_is_disc_check(&stable_subject, is_struct, &arms, negated);
        if condition.is_empty() {
            *code = check;
        } else {
            condition.push(check);
            // `@FR-E-Is` — the answer is a value wherever one may stand, so the bind of the subject
            // and the test are one block.  Where a field is captured they lie in the condition
            // itself: the branch below reads the subject.
            *code = if any_capture {
                Value::Insert(condition)
            } else {
                v_block(condition, Type::Boolean, "is")
            };
        }
        Type::Boolean
    }

    fn resolve_is_subject_enum(
        &mut self,
        raw_subject: &Type,
        negated: bool,
    ) -> Option<(u32, bool)> {
        let base_subject = raw_subject.base();
        match base_subject {
            Type::Enum(nr, is_s, _) => Some((*nr, *is_s)),
            Type::Reference(d_nr, _)
                if self.data.def_type(*d_nr) == DefType::EnumValue
                    && matches!(
                        self.data.def(self.data.def(*d_nr).parent).returned(),
                        Type::Enum(_, true, _)
                    ) =>
            {
                Some((self.data.def(*d_nr).parent(), true))
            }
            Type::Reference(d_nr, _)
                if self.data.def_type(*d_nr) == DefType::Enum
                    && matches!(self.data.def(*d_nr).returned(), Type::Enum(_, true, _)) =>
            {
                Some((*d_nr, true))
            }
            _ => {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "'is' requires an enum type, got {}",
                        raw_subject.source_name(&self.data)
                    );
                    self.skip_is_qualifier_tail();
                    self.skip_remaining_is_arms();
                } else if matches!(base_subject, Type::Unknown(_)) {
                    self.forward_is_captures(negated);
                }
                None
            }
        }
    }

    fn resolve_is_variant_ref(&mut self, first_ident: &str, e_nr: u32) -> Option<String> {
        if self.lexer.has_token("::") {
            let Some(mut vname) = self.lexer.has_identifier() else {
                if !self.first_pass {
                    diagnostic!(self.lexer, Level::Error, "expect variant name after '::'");
                }
                return None;
            };
            // `lib::Enum::V` (`@FR-F-Surface`, loft#2863): the middle name is the library's enum.
            let mut via_enum: Option<String> = None;
            if self.lexer.has_token("::") {
                let Some(v) = self.lexer.has_identifier() else {
                    if !self.first_pass {
                        diagnostic!(self.lexer, Level::Error, "expect variant name after '::'");
                    }
                    return None;
                };
                via_enum = Some(std::mem::replace(&mut vname, v));
            }
            let mut source = self.data.get_source(first_ident);
            if source == u16::MAX && self.own_lib.as_deref() == Some(first_ident) {
                source = self.data.source;
            }
            let at = *self.lexer.pos();
            self.note_qualifier(first_ident, source, &at);
            if source != u16::MAX {
                if !self.first_pass
                    && source != self.data.source
                    && let Some(msg) = self.data.qualified_refusal(
                        source,
                        first_ident,
                        via_enum.as_deref().unwrap_or(&vname),
                        &self.lexer.pos().file,
                    )
                {
                    diagnostic!(self.lexer, Level::Error, "{msg}");
                }
                let other_enum = via_enum.as_deref().is_some_and(|q| {
                    e_nr != u32::MAX
                        && q != self.data.def(e_nr).name().split('<').next().unwrap_or("")
                });
                if !self.first_pass
                    && e_nr != u32::MAX
                    && (self.data.def(e_nr).source != source || other_enum)
                {
                    let written = via_enum.as_deref().map_or_else(
                        || format!("{first_ident}::{vname}"),
                        |q| format!("{first_ident}::{q}::{vname}"),
                    );
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "'{written}' is not a variant of {}",
                        self.data.def(e_nr).name()
                    );
                    let _ = self.scan_forward_capture_names(true);
                    return None;
                }
            } else if !self.first_pass && via_enum.is_some() {
                self.unknown_library(first_ident);
                let _ = self.scan_forward_capture_names(true);
                return None;
            } else if !self.first_pass && e_nr != u32::MAX {
                let enum_name = self.data.def(e_nr).name().to_string();
                let base_enum = enum_name.split('<').next().unwrap_or(&enum_name);
                if first_ident != enum_name && first_ident != base_enum {
                    if self.data.def_nr(first_ident) == u32::MAX {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Unknown library or enum '{first_ident}'"
                        );
                    } else {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "'{first_ident}::{vname}' is not a variant of {enum_name}"
                        );
                    }
                    let _ = self.scan_forward_capture_names(true);
                    return None;
                }
            }
            Some(vname)
        } else if self.lexer.has_token(".") {
            let Some(vname) = self.lexer.has_identifier() else {
                if !self.first_pass {
                    diagnostic!(self.lexer, Level::Error, "expect variant name after '.'");
                }
                return None;
            };
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "qualify a variant in `is` with `::` (`{first_ident}::{vname}`), or write bare `{vname}`"
                );
            }
            Some(vname)
        } else {
            Some(first_ident.to_string())
        }
    }

    fn skip_is_qualifier_tail(&mut self) {
        while self.lexer.has_token("::") || self.lexer.has_token(".") {
            let _ = self.lexer.has_identifier();
        }
    }

    fn skip_remaining_is_arms(&mut self) {
        while self.lexer.has_token("|") {
            if self.lexer.has_identifier().is_some() {
                self.skip_is_qualifier_tail();
                let _ = self.scan_forward_capture_names(true);
            }
        }
    }

    fn forward_is_captures(&mut self, negated: bool) {
        let mut minted = false;
        loop {
            self.skip_is_qualifier_tail();
            if let Some(binds) = self.scan_forward_capture_names(true)
                && !minted
            {
                minted = true;
                for name in binds {
                    let v = self.create_unique(&format!("mv_{name}"), &Type::Unknown(0));
                    self.vars.mark_blind_capture(v);
                    if v == u16::MAX {
                        continue;
                    }
                    self.vars.defined(v);
                    if negated {
                        self.is_neg_captures.push((name, v));
                    } else {
                        let old = self.name_capture(&name, v);
                        self.is_capture_aliases.push((name, old));
                    }
                }
            }
            if !self.lexer.has_token("|") {
                break;
            }
            let _ = self.lexer.has_identifier();
        }
    }

    fn scan_forward_capture_names(&mut self, in_is_test: bool) -> Option<Vec<String>> {
        if in_is_test && let Some(alone) = self.peek_tested_fields() {
            self.skip_braced_block();
            return Some(alone);
        }
        if !self.lexer.peek_token("{") {
            return None;
        }
        let link = self.lexer.link();
        self.lexer.token("{");
        let mut binds: Vec<String> = Vec::new();
        loop {
            let Some(field) = self.lexer.has_identifier() else {
                self.lexer.revert(link);
                return None;
            };
            let mut bind = field;
            if self.lexer.has_token(":") {
                let Some(alias) = self.lexer.has_identifier() else {
                    self.lexer.revert(link);
                    return None;
                };
                bind = alias;
            }
            if bind != "_" {
                binds.push(bind);
            }
            if self.lexer.has_token("}") {
                break;
            }
            if !self.lexer.has_token(",") {
                self.lexer.revert(link);
                return None;
            }
        }
        if in_is_test && self.lexer.peek_token("else") {
            self.lexer.revert(link);
            return None;
        }
        Some(binds)
    }

    fn parse_is_arm(
        &mut self,
        e_nr: u32,
        is_struct: bool,
        vname: &str,
        subject: &mut IsSubject,
    ) -> Option<IsVariantArm> {
        let variant_def_nr = self.data.variant_of(e_nr, vname);
        if variant_def_nr != u32::MAX && self.data.def_type(variant_def_nr) == DefType::EnumValue {
            self.check_visibility("variant", variant_def_nr, usize::MAX);
        }
        if variant_def_nr == u32::MAX || self.data.def_type(variant_def_nr) != DefType::EnumValue {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "'{}' is not a variant of {}",
                    vname,
                    self.data.def(e_nr).name()
                );
            }
            self.skip_remaining_is_arms();
            return None;
        }
        let disc = self.variant_disc(e_nr, is_struct, variant_def_nr, vname);
        let has_fields = is_struct && self.data.def(variant_def_nr).attributes().len() > 1;
        let tested = has_fields && self.peek_tested_fields().is_some();
        let listed = tested
            || has_fields && self.lexer.peek_token("{") && {
                let link = self.lexer.link();
                self.lexer.token("{");
                let first = self.lexer.has_identifier();
                let is_cap = first.is_some()
                    && (self.lexer.peek_token(",")
                        || self.lexer.peek_token("}")
                        || self.is_capture_rename_attempt(variant_def_nr, first.as_deref()));
                self.lexer.revert(link);
                is_cap
            };
        let mut fields: Vec<(String, Option<String>)> = Vec::new();
        let mut capture_pos = None;
        let mut tests: Vec<Value> = Vec::new();
        if listed {
            capture_pos = Some(*self.lexer.peek_pos());
            self.lexer.token("{");
            let mut seen: HashSet<String> = HashSet::new();
            while let Some(field_name) = self.lexer.has_identifier() {
                let attr = self.find_variant_attr(variant_def_nr, &field_name);
                if let Some((attr, _)) = attr {
                    self.check_visibility("pattern-field", variant_def_nr, attr);
                    self.sandbox_read_member(variant_def_nr, &field_name, &subject.place);
                }
                if !self.first_pass && seen.contains(&field_name) {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "duplicate field binding '{}' in is-capture",
                        field_name
                    );
                }
                let asked = self.lexer.has_token(":");
                let rename = self.consume_is_capture_rename(asked, variant_def_nr, &field_name);
                if asked && rename.is_none() {
                    seen.insert(field_name.clone());
                    if let Some((attr, _)) = attr {
                        let test = self.is_field_test(variant_def_nr, attr, &field_name, subject);
                        tests.extend(test);
                    } else {
                        self.report_missing_variant_field(variant_def_nr, &field_name);
                        self.lexer.recover_to(&[",", "}"]);
                    }
                } else if seen.insert(field_name.clone()) {
                    fields.push((field_name, rename));
                }
                if !self.lexer.has_token(",") {
                    break;
                }
            }
            self.lexer.token("}");
        }
        Some(IsVariantArm {
            def_nr: variant_def_nr,
            disc,
            has_capture: !fields.is_empty(),
            capture_pos,
            fields,
            test: tests
                .into_iter()
                .reduce(|a, b| v_if(a, b, Value::Boolean(false))),
        })
    }

    fn consume_is_capture_rename(
        &mut self,
        asked: bool,
        variant_def_nr: u32,
        field_name: &str,
    ) -> Option<String> {
        if !asked {
            return None;
        }
        let alias = self.field_pattern_rename()?;
        if !self.first_pass {
            let vn = self.data.def(variant_def_nr).name().to_string();
            diagnostic!(
                self.lexer,
                Level::Error,
                "an `is` capture binds a field under its own name — write `is {vn} \
                 {{ {field_name} }}`; to bind it as `{alias}`, use `match`: \
                 `{vn} {{ {field_name}: {alias} }} => …`"
            );
        }
        Some(alias)
    }

    fn bind_is_captures(&mut self, arms: &[IsVariantArm], stable_subject: &Value, negated: bool) {
        if let [arm] = arms {
            self.bind_single_is_captures(arm, stable_subject, negated);
        } else {
            self.bind_multi_is_captures(arms, stable_subject, negated);
        }
    }

    fn bind_single_is_captures(
        &mut self,
        arm: &IsVariantArm,
        stable_subject: &Value,
        negated: bool,
    ) {
        for (field_name, rename) in &arm.fields {
            let Some((attr_idx, field_type)) = self.find_variant_attr(arm.def_nr, field_name)
            else {
                self.report_missing_variant_field(arm.def_nr, field_name);
                continue;
            };
            let field_read = self.get_field(arm.def_nr, attr_idx, stable_subject.clone());
            let v_nr = self.create_unique(&format!("mv_{field_name}"), &field_type);
            if v_nr == u16::MAX {
                continue;
            }
            self.vars.defined(v_nr);
            self.vars.is_captures.insert(v_nr);
            self.vars.mv_field_origin.insert(
                v_nr,
                (
                    field_read.clone(),
                    Type::Reference(arm.def_nr, Deps::none()),
                ),
            );
            if matches!(field_type.base(), Type::Text(_)) {
                self.record_text_payload_view(v_nr, &field_read);
            } else {
                self.vars.set_skip_free(v_nr);
            }
            self.attach_is_borrow_dep(v_nr, &field_type, stable_subject);
            let bound = self.pattern_field_value(arm.def_nr, attr_idx, stable_subject.clone());
            self.push_is_capture_var(field_name, rename.as_deref(), v_nr, negated);
            if negated {
                self.is_neg_capture_bindings.push(v_set(v_nr, bound));
            } else {
                self.is_capture_bindings.push(v_set(v_nr, bound));
            }
        }
    }

    fn bind_multi_is_captures(
        &mut self,
        arms: &[IsVariantArm],
        stable_subject: &Value,
        negated: bool,
    ) {
        let Some(ref_arm) = arms.iter().find(|a| a.has_capture) else {
            return;
        };
        let mut slots: Vec<(String, u16, Type)> = Vec::new();
        for (field_name, rename) in &ref_arm.fields {
            let Some((_, field_type)) = self.find_variant_attr(ref_arm.def_nr, field_name) else {
                self.report_missing_variant_field(ref_arm.def_nr, field_name);
                continue;
            };
            let v_nr = self.create_unique(&format!("mv_{field_name}"), &field_type);
            if v_nr == u16::MAX {
                continue;
            }
            self.vars.defined(v_nr);
            self.vars.is_captures.insert(v_nr);
            if !matches!(field_type.base(), Type::Text(_)) {
                self.vars.set_skip_free(v_nr);
            }
            self.attach_is_borrow_dep(v_nr, &field_type, stable_subject);
            self.push_is_capture_var(field_name, rename.as_deref(), v_nr, negated);
            slots.push((field_name.clone(), v_nr, field_type));
        }
        for arm in arms {
            for (fname, _, want_tp) in &slots {
                if !arm.fields.iter().any(|(n, _)| n == fname) {
                    if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "every variant in `is` capture must bind `{fname}` — `{}` omits it",
                            self.data.def(arm.def_nr).name()
                        );
                    }
                } else if let Some((_, got_tp)) = self.find_variant_attr(arm.def_nr, fname) {
                    if !self.first_pass && got_tp.without_deps() != want_tp.without_deps() {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "field `{fname}` has type `{}` in `{}` but `{}` in `{}`",
                            want_tp.source_name(&self.data),
                            self.data.def(ref_arm.def_nr).name(),
                            got_tp.source_name(&self.data),
                            self.data.def(arm.def_nr).name()
                        );
                    }
                } else {
                    self.report_missing_variant_field(arm.def_nr, fname);
                }
            }
        }
        if slots.is_empty() {
            return;
        }
        let branch_ops = |this: &mut Self, arm: &IsVariantArm| -> Value {
            let mut stmts = Vec::new();
            for (fname, v_nr, _) in &slots {
                if let Some((attr_idx, _)) = this.find_variant_attr(arm.def_nr, fname) {
                    let b = this.pattern_field_value(arm.def_nr, attr_idx, stable_subject.clone());
                    stmts.push(v_set(*v_nr, b));
                }
            }
            v_block(stmts, Type::Void, "is_multi_cap")
        };
        let mut chain = branch_ops(self, &arms[arms.len() - 1]);
        for arm in arms[..arms.len() - 1].iter().rev() {
            let get_enum = self.cl("OpGetEnum", &[stable_subject.clone(), Value::Int(0)]);
            let disc_expr = self.cl("OpConvIntFromEnum", &[get_enum]);
            let cond = self.cl("OpEqInt", &[disc_expr, Value::Int(arm.disc)]);
            let then_bl = branch_ops(self, arm);
            chain = v_if(cond, then_bl, chain);
        }
        if negated {
            self.is_neg_capture_bindings.push(chain);
        } else {
            self.is_capture_bindings.push(chain);
        }
    }

    fn find_variant_attr(&self, variant_def_nr: u32, field_name: &str) -> Option<(usize, Type)> {
        self.data.def(variant_def_nr).attributes[1..]
            .iter()
            .enumerate()
            .find(|(_, a)| a.name == field_name)
            .map(|(i, a)| (i + 1, a.typedef.clone()))
    }

    fn report_missing_variant_field(&mut self, variant_def_nr: u32, field_name: &str) {
        if !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Error,
                "variant {} has no field '{}'",
                self.data.def(variant_def_nr).name(),
                field_name
            );
        }
    }

    fn attach_is_borrow_dep(&mut self, v_nr: u16, field_type: &Type, stable_subject: &Value) {
        if matches!(
            field_type.base(),
            Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
        ) && let Some(src) = self.match_borrow_source(stable_subject)
        {
            let bound_tp = Self::element_view_of(&self.vars.tp(v_nr).clone(), src);
            self.vars.set_type(v_nr, bound_tp);
        }
    }

    /// The filter of a loop, `for x in c if t { … }`, or null where there is none — in the
    /// statement, a comprehension and a formatted text alike.  It is a CONDITION, read as `if` and
    /// `while` read theirs (@C130): a store is refused, a heap handle is present or absent.  The
    /// fields an `is V { f }` in it binds are the body's ([`Self::take_is_captures`]).  The loop
    /// variable is one here as it is in the body, so no link is made of it (`@FR-B-Ref-Source`).
    pub(crate) fn loop_filter(&mut self, for_var: u16) -> Value {
        if !self.lexer.has_token("if") {
            return Value::Null;
        }
        let mut test = Value::Null;
        let at = self.lexer.peek().position;
        self.names_for_body = true;
        self.vars.set_filter_var(for_var);
        let tp = self.expression(&mut test);
        self.convert_condition_at(&mut test, &tp, "the filter of a loop", Some(&at));
        self.refuse_negated_captures();
        test
    }

    /// The fields an `is not V { f }` binds are for the `else` of an `if`, or for what follows it
    /// (`@FR-E-Is`): a loop has neither, so there they are refused.
    pub(crate) fn refuse_negated_captures(&mut self) {
        if self.is_neg_captures.is_empty() {
            return;
        }
        let names: Vec<String> = self.is_neg_captures.drain(..).map(|(n, _)| n).collect();
        self.is_neg_capture_bindings.clear();
        let pos = self.is_neg_capture_pos.take();
        if self.first_pass {
            return;
        }
        let msg = diagnostic_format(
            Level::Error,
            format_args!(
                "`is not … {{ {} }}` field capture is only supported in an `if` statement",
                names.join(", ")
            ),
        );
        if let Some(p) = pos {
            self.lexer.pos_diagnostic(Level::Error, &p, &msg);
        } else {
            diagnostic!(self.lexer, Level::Error, "{msg}");
        }
    }

    /// `@FR-E-Is` — the fields the condition just read binds, taken before the body it guards is
    /// parsed, so that a test inside the body does not find them.
    pub(crate) fn take_is_captures(&mut self) -> IsCaptures {
        IsCaptures {
            aliases: std::mem::take(&mut self.is_capture_aliases),
            bindings: std::mem::take(&mut self.is_capture_bindings),
        }
    }

    /// `@FR-E-Is` — `body` ran where the condition holds: it reads the fields first, and their
    /// names end with it.
    pub(crate) fn place_is_captures(&mut self, captures: IsCaptures, body: &mut Value) {
        if !captures.bindings.is_empty()
            && let Value::Block(bl) = body
        {
            bl.operators.splice(0..0, captures.bindings);
        }
        for (name, old) in captures.aliases.iter().rev() {
            if let Some(old_nr) = old {
                self.vars.set_name(VarName::written(name), *old_nr);
            } else {
                self.vars.remove_name(VarName::written(name));
            }
        }
    }

    /// `@FR-E-Is` — the fields the left operand of `and` binds are bound where it holds, which is
    /// before the right one runs (`a is V { f } and f > 3`): taken here and handed back with the
    /// right operand's own by [`Self::names_of_both_operands`].  Beside an `or` they are refused,
    /// as beside a `??`:
    /// what follows it also runs where the test does not hold.
    pub(crate) fn names_of_left_operand(&mut self, is_or: bool) -> IsCaptures {
        if is_or {
            self.refuse_names_beside("or");
        }
        self.take_is_captures()
    }

    /// The right operand `right` has been read: it runs behind the binds of `left`, and the names
    /// of both stand for what follows the condition.
    pub(crate) fn names_of_both_operands(
        &mut self,
        left: IsCaptures,
        right: &mut Value,
        is_or: bool,
    ) {
        if is_or {
            self.refuse_names_beside("or");
        } else if !self.first_pass && !self.is_neg_captures.is_empty() {
            let names: Vec<&str> = self.is_neg_captures.iter().map(|(n, _)| &**n).collect();
            let names = names.join(", ");
            diagnostic!(
                self.lexer,
                Level::Error,
                "`is not … {{ {names} }}` cannot stand behind `and` — it binds its fields where the \
                 condition fails, and that is also where the other side of the `and` fails.  Nest \
                 the tests, or write the condition the other way round with `is` and its fields \
                 for the body"
            );
        }
        if !left.bindings.is_empty() {
            let mut bound = left.bindings;
            bound.push(std::mem::replace(right, Value::Null));
            *right = Value::Insert(bound);
        }
        let twice = left
            .aliases
            .iter()
            .find(|(n, _)| self.is_capture_aliases.iter().any(|(m, _)| m == n));
        if let Some((name, _)) = twice
            && !self.first_pass
        {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{name}` is bound twice in one condition — use a `match`, which names a field \
                 itself: `match (a, b) {{ (V {{ {name} }}, V {{ {name}: other }}) => …, _ => … }}`"
            );
        }
        let mut names = left.aliases;
        names.append(&mut self.is_capture_aliases);
        self.is_capture_aliases = names;
    }

    /// The fields bound by a test on either side of `op`, an `or` or a `??`, are refused.
    pub(crate) fn refuse_names_beside(&mut self, op: &str) {
        if self.first_pass || self.is_capture_aliases.is_empty() {
            return;
        }
        let names: Vec<&str> = self
            .is_capture_aliases
            .iter()
            .map(|(n, _)| n.as_str())
            .collect();
        let names = names.join(", ");
        diagnostic!(
            self.lexer,
            Level::Error,
            "a field capture cannot be combined with `{op}` — `{{ {names} }}` is bound only where \
             its test holds, and what stands behind the `{op}` also runs where it does not.  Nest \
             the tests, or use a `match`"
        );
    }

    fn push_is_capture_var(
        &mut self,
        field_name: &str,
        rename: Option<&str>,
        v_nr: u16,
        negated: bool,
    ) {
        if negated {
            self.is_neg_captures.push((field_name.to_string(), v_nr));
            if let Some(alias) = rename.filter(|a| !a.is_empty()) {
                self.is_neg_captures.push((alias.to_string(), v_nr));
            }
        } else {
            let old = self.name_capture(field_name, v_nr);
            self.is_capture_aliases.push((field_name.to_string(), old));
            if let Some(alias) = rename.filter(|a| !a.is_empty()) {
                let old = self.name_capture(alias, v_nr);
                self.is_capture_aliases.push((alias.to_string(), old));
            }
        }
    }

    fn check_is_capture_follower(
        &mut self,
        arm: &IsVariantArm,
        stable_subject: &Value,
        negated: bool,
    ) {
        let variant = self.data.def(arm.def_nr).name().to_string();
        let names: Vec<&str> = arm.fields.iter().map(|(n, _)| n.as_str()).collect();
        let captured = names.join(", ");
        let is_kw = if negated { "is not" } else { "is" };
        let joined = ["and", "or", "&&", "||"]
            .iter()
            .any(|op| self.lexer.peek_token(op));
        // What a guard binds is the arm's, and what stands beside `and` or `or` is asked there
        // (`names_of_left_operand`).
        if !negated && (joined || self.lexer.peek_token("=>")) {
            return;
        }
        if joined {
            let subject = match stable_subject.unspan() {
                Value::Var(v) if !self.vars.label(*v).starts_with('_') => {
                    self.vars.name(*v).to_string()
                }
                _ => "…".to_string(),
            };
            diagnostic!(
                self.lexer,
                Level::Error,
                "a field capture cannot be combined with a condition — `{is_kw} {variant} \
                 {{ {captured} }}` binds its fields for the body that follows it, and \
                 nowhere else.  Nest the test, `if {subject} is {variant} {{ {captured} }} \
                 {{ if … {{ … }} }}`, or use a `match` guard, `match {subject} {{ \
                 {variant} {{ {captured} }} if … => …, _ => … }}`"
            );
        } else if !self.lexer.peek_token("{") {
            let not_fields: Vec<&str> = names
                .iter()
                .copied()
                .filter(|n| {
                    !self.data.def(arm.def_nr).attributes[1..]
                        .iter()
                        .any(|a| a.name == *n)
                })
                .collect();
            if not_fields.is_empty() {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`{{ {captured} }}` after `{is_kw} {variant}` is the field-capture list, not \
                     the body — a block has to follow it. Write `{is_kw} {variant} {{ {captured} \
                     }} {{ … }}`, repeating the name if the body is just that value, or use \
                     `match`, which takes captures and IS an expression"
                );
            } else {
                let missing = not_fields.join(", ");
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`{{ {captured} }}` after `{is_kw} {variant}` reads as a field-capture list, \
                     and `{variant}` has no field `{missing}` — to make the braces the \
                     then-branch, put the test in parentheses: `if (… {is_kw} {variant}) {{ \
                     {captured} }} else {{ … }}`"
                );
            }
            self.capture_took_body = Some(self.lexer.peek().position);
        }
    }

    fn build_is_disc_check(
        &mut self,
        stable_subject: &Value,
        is_struct: bool,
        arms: &[IsVariantArm],
        negated: bool,
    ) -> Value {
        // `@FR-E-Report` — the first test evaluated reports a place that is not there, each
        // later one asks again without a line.
        let eq_for = |this: &mut Self, nr: usize| -> Value {
            let disc = arms[nr].disc;
            let mut disc_expr = if is_struct {
                let get_enum = this.cl("OpGetEnum", &[stable_subject.clone(), Value::Int(0)]);
                this.cl("OpConvIntFromEnum", &[get_enum])
            } else {
                this.cl("OpConvIntFromEnum", std::slice::from_ref(stable_subject))
            };
            if nr > 0 {
                super::report_once::silence_all(&this.data, &mut disc_expr);
            }
            let eq = this.cl("OpEqInt", &[disc_expr, Value::Int(disc)]);
            match &arms[nr].test {
                Some(test) => v_if(eq, test.clone(), Value::Boolean(false)),
                None => eq,
            }
        };
        let mut pos_check = eq_for(self, arms.len() - 1);
        for nr in (0..arms.len() - 1).rev() {
            let eq = eq_for(self, nr);
            pos_check = v_if(eq, Value::Boolean(true), pos_check);
        }
        if negated {
            self.cl("OpNot", &[pos_check])
        } else {
            pos_check
        }
    }
}

/// What the `is V { f }` of a condition binds for the body behind it: each name with the variable
/// it hid, and the reads that fill them.
pub(crate) struct IsCaptures {
    pub(super) aliases: Vec<(String, Option<u16>)>,
    pub(super) bindings: Vec<Value>,
}

struct IsVariantArm {
    def_nr: u32,
    disc: i32,
    has_capture: bool,
    capture_pos: Option<crate::lexer::Position>,
    fields: Vec<(String, Option<String>)>,
    /// The tests its fields add (`V { f: p }`), where any can say no.
    test: Option<Value>,
}
