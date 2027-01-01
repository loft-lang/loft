// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! Selection over a name's OVERLOAD SET (@PLN162): which of several definitions a call
//! reaches, decided from the argument types alone.  The rules: `formal/dispatch.md`.
//!
//! `@FR-Disp-Applicable` — a definition takes the call when every argument may satisfy its
//! parameter, which is the parser's own [`Parser::can_convert`] and not a second spelling of
//! it.  `@FR-Disp-Specific` — per position, an exact spelling beats a widening (a variant to its
//! enum, `τ` into `τ?`), which beats a lossy discharge (`τ?` into `τ`, `(N-Store)`), which
//! beats any other conversion; one definition is more specific than another when it is no
//! worse at every position and better at one.  `@FR-Disp-Select` — the unique most-specific
//! applicable definition.  `@FR-Disp-Ambiguous` — two minimal ones that nothing ranks are refused
//! naming both; `@FR-Disp-Exhaustive` — none applicable is refused naming what was passed and what
//! is declared.  The nullability routing of `(F-Recv)`'s argument clause runs FIRST
//! ([`crate::data::Data::routed_types`]), so a nullable argument anywhere reaches the `τ?`
//! overload where one is declared.
//!
//! A name with no overload set — one definition, or a bound holder's stubs — is not decided
//! here at all: the caller falls through to [`crate::data::Data::select`], today's ladder,
//! which is why every program that compiled before overload sets existed is untouched.

use crate::data::{Argument, DefType, Deps, Type, Value};
use crate::diagnostics::diagnostic_format;
use crate::parser::named_arguments::GAP;
use crate::parser::{Function, Parser, v_block, v_if};

/// How far a call's argument is from a parameter's declared type, per position.
/// Smaller is more specific — except that `GENERIC` and a conversion are not ordered at all
/// ([`rank_no_worse`]).  A concrete rank is the SUM of its base step and its nullability step,
/// and carries [`CONVERSION`] when the base step is a conversion: `D-Rank`'s incomparability is
/// the conversion's, so a widening with a nullability step on top (`u8?` into `integer`, which
/// sums to `CONVERTED`) is no conversion and ranks above a generic member.
pub(super) type Rank = u8;
const EXACT: Rank = 0;
const WIDENED: Rank = 1;
const LOSSY: Rank = 2;
const CONVERTED: Rank = 3;
/// The bit a rank carries when its BASE step is a conversion (`Disp-Specific`'s CONVERTED);
/// read by [`rank_no_worse`] and masked off by [`rank_order`].
const CONVERSION: Rank = 0x40;
/// `@FR-D-Rank` (@PLN165) — a template's parameter that names a type variable, where the
/// variable binds.  Worse than `EXACT`, `WIDENED` and `LOSSY`: a concrete definition that
/// takes the argument as it is wins.  Apart from the concrete ranks' sums (a conversion with
/// a nullability step on top reaches 5), so no concrete rank ever reads as this one.
const GENERIC: Rank = 0x80;

/// `D-Rank`'s order on one position: is `a` no worse than `b`?  The concrete ranks are
/// ordered by size and `GENERIC` sits above `LOSSY`, but `GENERIC` against any conversion is
/// INCOMPARABLE — one definition needs an implicit conversion, the other an instantiation,
/// and neither is derivable as more specific from the signatures.
fn rank_no_worse(a: Rank, b: Rank) -> bool {
    let converted = |x: Rank| x != GENERIC && x & CONVERSION != 0;
    if (a == GENERIC && converted(b)) || (b == GENERIC && converted(a)) {
        return false;
    }
    rank_order(a) <= rank_order(b)
}

/// The order key of a rank: a concrete rank's sum with the conversion bit masked off, and
/// `GENERIC` above every concrete rank (it is ordered against those [`rank_no_worse`] lets
/// through: the non-converting ones).
fn rank_order(r: Rank) -> u8 {
    if r == GENERIC {
        u8::MAX
    } else {
        r & !CONVERSION
    }
}

/// What selection over an overload set answered.
pub(crate) enum Selection {
    /// The unique most-specific applicable definition.
    One(u32),
    /// Two or more minimal definitions that nothing ranks.
    Ambiguous(Vec<u32>),
    /// An overload set exists and no definition takes the call.
    NoneApplicable,
    /// The name has no overload set (or an argument no spelling): not decided here.
    NotDecidable,
}

impl Selection {
    /// An overload set exists and no definition takes the call.
    pub(crate) fn is_none_applicable(&self) -> bool {
        matches!(self, Selection::NoneApplicable)
    }
}

impl Parser {
    /// The rank of passing an argument of type `arg` to a parameter of type `param`, or
    /// `None` when the argument cannot satisfy the parameter.
    fn dispatch_rank(&mut self, arg: &Type, param: &Type) -> Option<Rank> {
        // `@FR-F-ParamRef` / `@FR-Disp-Applicable` — a `&τ` parameter links to a place of type
        // `τ`, so it ranks on `τ`'s identity without value conversions or integer width steps
        // (and a `null` literal has no place to link).
        let param_is_ref = matches!(param.base(), Type::RefVar(_));
        let (arg_opt, param_opt) = (arg.link_nullable(), param.link_nullable());
        let (a, p) = (arg.peel_link(), param.peel_link());
        // A `null` literal fits a `τ?` slot as it is, and a dense one only by storing a null
        // where none is declared — `(N-Store)`'s step, LOSSY.  So a declared `τ?` member is
        // the selection, and two of them tie (`@FR-Disp-Applicable`).
        if matches!(a.base(), Type::Null) {
            if param_is_ref {
                return None;
            }
            return Some(if param_opt { EXACT } else { LOSSY });
        }
        let same = self.data.key_identity(a).is_some()
            && self.data.key_identity(a) == self.data.key_identity(p);
        // The base relation first, then the nullability step on top of it.
        let base: Rank = if same {
            EXACT
        } else if param_is_ref {
            // The one cross-spelling place link `convert` honours (`__nullable<S>` into `&S`).
            if let (Type::Enum(enum_d, true, _), Type::Reference(struct_d, _)) =
                (a.base(), p.base())
                && self.data.def(*enum_d).name
                    == format!("__nullable<{}>", self.data.def(*struct_d).name())
            {
                LOSSY
            } else {
                return None;
            }
        } else if let (Type::Integer(_), Type::Integer(_)) = (a.base(), p.base())
            && crate::keys::element_key_enabled()
        {
            // `@FR-C-Int` — an integer into a range that holds all of it is the widening the
            // integer lattice has, as a variant into its enum is below: two widths are two
            // types (@PLN165 B1), and the wider one takes the narrower without loss.  "Holds"
            // is asked of `is_narrowing_int_store`, the one home every implicit integer store
            // asks (`@FR-I-Sub`), never of the raw bounds: a plain `integer` REPORTS the 32-bit
            // bounds while it holds the 64-bit range, so a bound comparison read a `u32` as no
            // widening into `integer` and an `integer` as a widening into `i32`.
            // A store that narrows is no candidate (`@FR-Disp-Applicable`: the lone twin
            // refuses it), and is answered here rather than by `can_convert`, whose integer
            // equality ignores the width and would rank `integer` into `i32` CONVERTED.
            if Self::is_narrowing_int_store(a, p) {
                return None;
            }
            WIDENED
        } else if let (Type::Reference(v_nr, _), Type::Enum(e_nr, _, _)) = (a.base(), p.base())
            && self.data.def_type(*v_nr) == DefType::EnumValue
            && self.data.def(*v_nr).parent() == *e_nr
        {
            // @FR-C-Var — a variant satisfies its enum: the one widening the enum lattice has.
            WIDENED
        } else if matches!(p.base(), Type::Boolean) && !arg_opt && !a.is_unknown() {
            // `@FR-E-Truthy` — only a value with a `?` becomes a `boolean` by itself, so the lone
            // twin refuses any other.
            return None;
        } else if self.can_convert(a, p)
            || self.converts_implicitly(a, p)
            || (matches!(p.base(), Type::Boolean) && Self::is_heap_handle(a))
        {
            CONVERTED
        } else {
            return None;
        };
        let step: Rank = match (arg_opt, param_opt) {
            (false, true) => WIDENED, // (N-Intro): a present value into a nullable slot, free
            (true, false) => LOSSY,   // (N-Store): a nullable value into a dense slot, warned
            _ => EXACT,
        };
        let rank = base.saturating_add(step);
        Some(if base == CONVERTED {
            rank | CONVERSION
        } else {
            rank
        })
    }

    /// `@FR-Disp-Applicable` — does a call's argument of type `arg` reach a `param` slot through
    /// one of the stdlib's implicit conversions (`integer` into `float` or `single`, a value
    /// into `boolean`, …)?  [`Parser::can_convert`] answers the
    /// conversions that emit nothing; these are the ones `convert` emits an `OpConv…` for, and a
    /// lone definition takes them, so a member of a set must too.  Asked through the same
    /// predicate `convert` scans with ([`crate::data::Data::converts_with`]), the handle and
    /// plain-enum flattening included, so the two cannot disagree about which conversion exists.
    /// `@FR-Op-EnumNum` — a plain enum given where a member of the set takes a number: the cure
    /// is `as` that number type.  Empty when no such member is declared.
    fn enum_member_cure(&self, given: &[Type], routines: &[u32]) -> String {
        for (i, g) in given.iter().enumerate() {
            for &r in routines {
                if let Some(a) = self.data.def(r).attributes.get(i) {
                    let cure = self.enum_number_cure(g, &a.typedef);
                    if !cure.is_empty() {
                        return cure;
                    }
                }
            }
        }
        String::new()
    }

    fn converts_implicitly(&self, arg: &Type, param: &Type) -> bool {
        // `@FR-Op-EnumNum`: a plain enum reaches an integer slot only by `as`.
        if matches!(arg.base(), Type::Enum(_, false, _))
            && matches!(param.base(), Type::Integer(..))
        {
            return false;
        }
        // `@FR-C-Only`: a character and a number are each other's only by `as`.
        if matches!(
            (arg.base(), param.base()),
            (Type::Character, Type::Integer(_)) | (Type::Integer(_), Type::Character)
        ) {
            return false;
        }
        let check = match arg.base() {
            Type::Reference(_, _) => Type::Reference(self.data.def_nr("reference"), Deps::none()),
            Type::Enum(_, false, _) => Type::Enum(0, false, Deps::none()),
            _ => arg.clone(),
        };
        self.data
            .get_possible("OpConv", &self.lexer)
            .iter()
            .any(|&d| {
                !self.data.def(d).name().ends_with("FromNull")
                    && self.data.converts_with(d, &check, arg, param)
            })
    }

    /// Every overload of `name` that takes the routed argument types, with its rank vector,
    /// or `None` when the name has no overload set or an argument has no spelling.
    fn ranked_overloads(
        &mut self,
        source: u16,
        name: &str,
        routed: &[Type],
        own_only: bool,
    ) -> Option<Vec<(u32, Vec<Rank>)>> {
        let routines = self.overload_members(source, name, routed, own_only)?;
        // A `null` literal has no spelling of its own, yet it is the plainest argument a call
        // can be written with: it ranks against every parameter (`dispatch_rank`), so the
        // set decides it rather than the pre-dispatch ladder, which ranks no nullability.
        if routed.iter().enumerate().any(|(i, t)| {
            !matches!(t.base(), Type::Null)
                && !self.is_named_gap(i)
                && self.data.key_identity(t).is_none()
        }) {
            return None;
        }
        let mut ranked = Vec::new();
        for r in routines {
            if self.placed_as(r)
                && let Some(ranks) = self.definition_ranks(r, routed)
            {
                ranked.push((r, ranks));
            }
        }
        Some(ranked)
    }

    /// The definitions a call of `name` chooses between: the members of its overload set, and
    /// the default bodies of visible interfaces.  `None` when it has neither.
    pub(super) fn overload_members(
        &self,
        source: u16,
        name: &str,
        routed: &[Type],
        own_only: bool,
    ) -> Option<Vec<u32>> {
        let on_bound_holder = routed.first().is_some_and(|t| {
            let tn = self.data.type_def_nr(t.base());
            tn != u32::MAX && self.data.def(tn).bound_holder
        });
        let defaults = if on_bound_holder {
            Vec::new()
        } else {
            self.data.visible_iface_defaults(source, own_only, name)
        };
        let main = self.data.source_nr(source, name);
        let has_dynamic = main != u32::MAX && self.data.def_type(main) == DefType::Dynamic;
        if !has_dynamic && defaults.is_empty() {
            return None;
        }
        let mut routines: Vec<u32> = if has_dynamic {
            self.data
                .def(main)
                .attributes
                .iter()
                .filter_map(|a| match a.typedef.base() {
                    Type::Routine(r) => Some(*r),
                    _ => None,
                })
                .collect()
        } else {
            Vec::new()
        };
        // `@FR-G-Default` × `@FR-G-Select` — when visible interface defaults participate, also
        // pull any concrete `t_` method or free candidate on the receiver so concrete overrides
        // (`EXACT`..`LOSSY`) always rank alongside and strictly beat `GENERIC` defaults.
        if !defaults.is_empty() {
            if let Some(first) = routed.first() {
                for c in self.data.candidates(source, name, first) {
                    if matches!(self.data.def_type(c), DefType::Function | DefType::Generic)
                        && !routines.contains(&c)
                    {
                        routines.push(c);
                    }
                }
            }
            for d in defaults {
                if !routines.contains(&d) {
                    routines.push(d);
                }
            }
        }
        if own_only && source != u16::MAX {
            routines.retain(|r| self.data.def(*r).source == source);
        }
        Some(routines)
    }

    /// How far each routed argument is from definition `r`'s parameter, or `None` when `r`
    /// does not take the call (`Disp-Applicable`): more arguments than parameters, a trailing
    /// parameter with no default, or an argument its parameter cannot accept.
    pub(crate) fn definition_ranks(&mut self, r: u32, routed: &[Type]) -> Option<Vec<Rank>> {
        if self.data.def_type(r) == DefType::Generic {
            return self.template_ranks(r, routed);
        }
        if !self.takes_arity(r, routed.len()) {
            return None;
        }
        let declared: Vec<Type> = self
            .data
            .def(r)
            .attributes
            .iter()
            .filter(|p| !p.hidden)
            .map(|p| p.typedef.clone())
            .collect();
        routed
            .iter()
            .zip(&declared)
            .enumerate()
            .map(|(i, (arg, param))| {
                if self.is_named_gap(i) {
                    Some(EXACT)
                } else {
                    self.dispatch_rank(arg, param)
                }
            })
            .collect()
    }

    /// `D-Rank` for a TEMPLATE member of a set (@PLN165 B3, @FR-G-Select): it takes the call where every
    /// type variable binds — [`Parser::bind_template`], the binding its instantiation will
    /// use — and the bound type satisfies the bounds ([`Parser::satisfies`], which reports
    /// nothing: a template whose bounds fail is simply not a candidate).  A position whose
    /// parameter names a variable ranks `GENERIC` where the argument takes the parameter as
    /// bound without a conversion; any other position ranks as a concrete definition's does.
    fn template_ranks(&mut self, r: u32, routed: &[Type]) -> Option<Vec<Rank>> {
        if self.refused_templates.contains(&r) || !self.takes_arity(r, routed.len()) {
            return None;
        }
        let bindings = Self::bind_template(&self.data, r, routed)?;
        // An argument typed by the CALLER's own type variable (a call written inside another
        // generic) ranks the template like any other binding: the variable's bounds answer
        // `satisfies` through the stubs they minted.  What the call reaches in each instance
        // is decided again there ([`Parser::defer_set_call`]) — this answer only types the
        // generic body.
        if bindings.iter().any(|(_, b)| {
            b.is_unknown()
                || (self.data.mentions_type_var(b) && !crate::keys::set_reselect_enabled())
        }) {
            return None;
        }
        if !self.satisfies(r, &bindings) {
            return None;
        }
        // `Box<T>` and `B.Item` rank as the concrete types the binding names (@PLN165 D5,
        // `@FR-G-Companion`).
        let mut bindings = bindings;
        let (assoc, _) = self.infer_associated(r, &bindings);
        let elements = self.element_bindings(&bindings);
        bindings.extend(assoc);
        bindings.extend(elements);
        let open = self.open_instance_bindings(&bindings, r);
        bindings.extend(open);
        let declared: Vec<Type> = self
            .data
            .def(r)
            .attributes
            .iter()
            .filter(|p| !p.hidden)
            .map(|p| p.typedef.clone())
            .collect();
        routed
            .iter()
            .zip(&declared)
            .enumerate()
            .map(|(i, (arg, param))| {
                if self.is_named_gap(i) {
                    Some(EXACT)
                } else if self.data.mentions_type_var(param) {
                    let bound = Self::substitute_all(param.clone(), &bindings);
                    // `@FR-G-Default` × `@FR-B-RefType` — a `&Self` / `&T` parameter links to the
                    // caller's place rather than running an `OpConv…` value conversion; compare the
                    // underlying data shapes when the caller passed a plain value/lvalue.
                    let bound_cmp = match bound.base() {
                        Type::RefVar(inner) if !matches!(arg.base(), Type::RefVar(_)) => {
                            inner.as_ref()
                        }
                        _ => &bound,
                    };
                    // `D-Rank`: where the argument takes the parameter AS BOUND without a
                    // conversion — a nullability step on top included.
                    self.dispatch_rank(arg, bound_cmp)
                        .filter(|rank| rank & CONVERSION == 0)
                        .map(|_| GENERIC)
                } else {
                    self.dispatch_rank(arg, param)
                }
            })
            .collect()
    }

    /// Does definition `r` take a call of `given` arguments: no more than it declares, and a
    /// default on every parameter past them (the one optionality a definition carries —
    /// owner, 2026-09-14)?
    fn takes_arity(&self, r: u32, given: usize) -> bool {
        let declared = self.data.def(r).attributes.iter().filter(|p| !p.hidden);
        if given > declared.clone().count() {
            return false;
        }
        declared
            .skip(given)
            .all(|p| p.value != crate::data::Value::Null)
    }

    /// File `source`, held in a template's body as a definition it declares: `likely` where
    /// that is one.  A header renumbers every definition a travelling body names, while a
    /// file's own number differs per program.  `Int(-1)` for no file (`u16::MAX`).
    fn file_member(&self, source: u16, likely: u32) -> Value {
        let declares = |d: u32| self.data.def(d).source == source;
        let member = if source == u16::MAX {
            None
        } else if likely < self.data.definitions() && declares(likely) {
            Some(likely)
        } else {
            (0..self.data.definitions()).find(|&d| declares(d) && self.data.def(d).pub_visible)
        };
        Value::Int(member.map_or(-1, |d| d as i32))
    }

    /// `(G-Mono)` for a call written inside a generic (@PLN165 B3b, @FR-G-Select): where an argument is typed
    /// by a type VARIABLE, which member of the name's overload set the call reaches depends on
    /// what the variable becomes — `wrap<U>` calling `show(x)` reaches `show(x: Cat)` in the
    /// instance at `Cat`, as `wrap`'s concrete twin would.  The selection made here, over the
    /// members that apply at the variable (`selected`), only types the generic body; the site
    /// is stamped [`Parser::TV_SELECT`] with each argument and its static type, and every
    /// instance lowers it again through [`Parser::call`] with its own argument types.
    /// `None` when no argument mentions a variable: the call is decided now, as always.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn defer_set_call(
        &mut self,
        code: &mut Value,
        source: u16,
        name: &str,
        list: &[Value],
        types: &[Type],
        named_args: &[(String, Value, Type)],
        routed: &[Type],
        selected: u32,
    ) -> Option<Type> {
        // Only a TEMPLATE body defers.  An instance bound to a variable (`i_1V_n_wrap`, minted
        // while another template's body was parsed) is never instantiated from — its callers
        // are re-aimed at the template — so its call is made the ordinary way, and compiles.
        let in_template = self.context != u32::MAX
            && (self.context as usize) < self.data.definitions.len()
            && self.data.def_type(self.context) == DefType::Generic;
        if !crate::keys::set_reselect_enabled()
            || !in_template
            || !routed.iter().any(|t| self.data.mentions_type_var(t))
        {
            return None;
        }
        let ret = if self.data.def_type(selected) == DefType::Generic {
            self.predict_template_return(selected, name, types)
        } else {
            self.data.def(selected).returned().clone()
        };
        if ret.is_unknown() {
            return None;
        }
        let ret = ret.without_deps();
        let mut ops = vec![
            self.file_member(source, selected),
            self.file_member(self.data.source, self.context),
            Value::Text(name.to_string()),
        ];
        for (i, (v, t)) in list.iter().zip(types).enumerate() {
            // (Each instance puts the named arguments in place again, `Parser::place_named`.)
            match self.placed_names.get(i) {
                Some(n) if n == GAP => {}
                Some(n) if !n.is_empty() => ops.push(v_block(
                    vec![Value::Text(n.clone()), v.clone()],
                    t.clone(),
                    Self::TV_SELECT_NAMED,
                )),
                _ => ops.push(v_block(vec![v.clone()], t.clone(), Self::TV_SELECT_ARG)),
            }
        }
        for (param, v, t) in named_args {
            ops.push(v_block(
                vec![Value::Text(param.clone()), v.clone()],
                t.clone(),
                Self::TV_SELECT_NAMED,
            ));
        }
        *code = v_block(ops, ret.clone(), Self::TV_SELECT);
        Some(ret)
    }

    /// Does a definition the PROGRAM declares — anything outside the stdlib prelude, a
    /// library's included — take a call of `name` with these argument types?  A compiler
    /// special case for a call name (`sort` over a vector, `type_of`, `assert`, …) is a
    /// candidate of last resort: it is taken only when this answers `false`, so no special
    /// name limits what a program may define, and the call reaches the definition the type
    /// system selects.  Asked the way the ordinary call asks: the name's overload set first,
    /// then the ladder.
    pub(crate) fn program_definition_applies(
        &mut self,
        source: u16,
        name: &str,
        types: &[Type],
    ) -> bool {
        let routed = self.data.routed_types(types);
        let d = match self.select_overload(source, name, &routed) {
            Selection::One(d) => d,
            // Several of the set's definitions tie: the ordinary call reports that.
            Selection::Ambiguous(_) => return true,
            Selection::NoneApplicable => return false,
            Selection::NotDecidable => self.data.select_fn(source, name, types),
        };
        // `@FR-F-Std` (C23-R6): the name as the program wrote it — its own definition where the
        // stdlib's of that name is private.
        let d = if self.default || source != u16::MAX {
            d
        } else {
            self.data.written_or_own(d, &format!("n_{name}"))
        };
        // A program's GENERIC is as much a definition as its function: `fn reverse<T>(v:
        // vector<T>)` is what `reverse(a)` reaches.  Accepting only a `Function` left the
        // special form to answer a call the first pass had typed through the program's
        // template — refused as a type change where the result was bound, and answered by the
        // builtin, in silence, where it was not.  `definition_ranks` asks a template whether
        // it binds and its bounds hold.
        d != u32::MAX
            && matches!(self.data.def_type(d), DefType::Function | DefType::Generic)
            && !crate::file_access::is_stdlib_source(self.data.def(d).position().file.as_str())
            && self.definition_ranks(d, &routed).is_some()
    }

    /// Does the PROGRAM declare a function named `name` at all?  Asked where a special form
    /// is recognised before its argument is parsed (`sizeof(…)`, `type_name(…)`,
    /// `typedef(…)`), so the argument cannot yet say which definition the call reaches: a
    /// declared function sends the call down the ordinary path, where
    /// [`Self::program_definition_applies`] decides by the argument's type.
    pub(crate) fn program_declares_fn(&self, name: &str) -> bool {
        // A GENERIC is as much a definition as a function (`program_definition_applies`).
        self.data.definitions.iter().any(|d| {
            matches!(d.def_type, DefType::Function | DefType::Generic)
                && d.original_name().as_str() == name
                && !crate::file_access::is_stdlib_source(d.position().file.as_str())
        })
    }

    /// Does a bracketed type-argument list follow, and then a call's `(` — `<integer>(` or
    /// `<vector<text>, P>(`?  A lexical look ahead that consumes nothing: every token up to
    /// the `>` that closes the first `<` may belong to a type (a name, `,`, `?`, `[`, `]`,
    /// `(`, `)`, `.`, `::`, a nested `<…>`), and the token after it is `(`.
    pub(crate) fn type_arguments_then_call(&mut self) -> bool {
        let lnk = self.lexer.link();
        let mut depth = 0u32;
        let mut ok = false;
        if self.lexer.has_token("<") {
            depth = 1;
            loop {
                if self.lexer.has_token("<") {
                    depth += 1;
                } else if self.lexer.has_closing_angle() {
                    depth -= 1;
                    if depth == 0 {
                        ok = self.lexer.peek_token("(");
                        break;
                    }
                } else if !self.skip_type_token() {
                    break;
                }
            }
        }
        self.lexer.revert(lnk);
        ok && depth == 0
    }

    /// Consume one token that can sit inside a type-argument list other than an angle.
    fn skip_type_token(&mut self) -> bool {
        self.lexer.has_identifier().is_some()
            || [",", "?", "[", "]", "(", ")", ".", "::"]
                .iter()
                .any(|t| self.lexer.has_token(t))
    }

    /// Consume the type-argument list [`Self::type_arguments_then_call`] recognised.
    pub(crate) fn skip_type_arguments(&mut self) {
        let mut depth = 0u32;
        if self.lexer.has_token("<") {
            depth = 1;
        }
        while depth > 0 {
            if self.lexer.has_token("<") {
                depth += 1;
            } else if self.lexer.has_closing_angle() {
                depth -= 1;
            } else if !self.skip_type_token() {
                break;
            }
        }
    }

    /// Is the next argument a TYPE name closing the call — `sizeof(Roster)` — which no
    /// function can take, so the special form keeps it whatever the program declares?
    /// Reads ahead and restores the lexer.
    pub(crate) fn next_is_type_name_argument(&mut self) -> bool {
        let lnk = self.lexer.link();
        let is_type = match self.lexer.has_identifier() {
            Some(id) => {
                let d_nr = self.data.def_nr(&id);
                d_nr != u32::MAX
                    && !matches!(
                        self.data.def_type(d_nr),
                        DefType::EnumValue
                            | DefType::Function
                            | DefType::Dynamic
                            | DefType::Generic
                            | DefType::Unknown
                    )
                    && self.lexer.has_token(")")
            }
            None => false,
        };
        self.lexer.revert(lnk);
        is_type
    }

    /// Does the current program source FILE declare a function named `name` that pass 1 has
    /// not reached yet — one BELOW this call?  Pass 1 meets a call before the definitions
    /// that follow it, so [`Self::program_definition_applies`] cannot see them — and a special
    /// form answering ITS type on pass 1 while the program's definition answers another on
    /// pass 2 refuses the program (*"cannot change type from void to text"*).  The file's
    /// `fn <name>` declarations are counted by a lexical scan and compared with the ones of
    /// this file already registered: while some are still ahead, the special form waits for
    /// pass 2, exactly as any call of a later definition waits.  Once all are registered the
    /// exact type check decides on pass 1 too, so both passes answer alike.  Comments,
    /// string/backtick/character literals, and anonymous `fn(…)` lambdas or types are skipped
    /// so `"fn filter"` or `fn(integer) -> boolean` never defers a special form on pass 1 and
    /// desynchronises chained lambda numbering; the stdlib's own files are never scanned.
    pub(crate) fn file_has_pending_fn(&mut self, name: &str) -> bool {
        let file = self.lexer.pos().file;
        if crate::file_access::is_stdlib_source(file.as_str()) {
            return false;
        }
        if !self.declared_fn_names.contains_key(file.as_str()) {
            let counts = if let Some(text) = self.lexer.source_text(file.as_str()) {
                count_declared_fn_names(text)
            } else {
                let owned = self.read_source(file.as_str());
                count_declared_fn_names(&owned)
            };
            self.declared_fn_names.insert(file.to_string(), counts);
        }
        let declared = self
            .declared_fn_names
            .get(file.as_str())
            .and_then(|counts| counts.get(name))
            .copied()
            .unwrap_or(0);
        if declared == 0 {
            return false;
        }
        let reached = self
            .data
            .definitions
            .iter()
            .filter(|d| {
                matches!(d.def_type, DefType::Function | DefType::Generic)
                    && d.original_name().as_str() == name
                    && d.position().file == file
            })
            .count();
        declared > reached
    }

    /// `Disp-Select` over an overload set for the routed argument types.
    pub(crate) fn select_overload(
        &mut self,
        source: u16,
        name: &str,
        routed: &[Type],
    ) -> Selection {
        self.select_overload_from(source, name, routed, false)
    }

    /// [`Self::select_overload`] for a call that NAMED its package (`kd::hit(b)`): only the
    /// definitions that package declares take part.  A consumer's member of a new spelling
    /// joins the library's set for a BARE call (`@FR-Disp-Key`), and a qualified call is the
    /// author saying which package's definition they mean — so what it reaches does not
    /// depend on whether the consumer imported with `*`.
    pub(crate) fn select_qualified_overload(
        &mut self,
        source: u16,
        name: &str,
        routed: &[Type],
    ) -> Selection {
        self.select_overload_from(source, name, routed, true)
    }

    fn select_overload_from(
        &mut self,
        source: u16,
        name: &str,
        routed: &[Type],
        own_only: bool,
    ) -> Selection {
        let Some(ranked) = self.ranked_overloads(source, name, routed, own_only) else {
            return Selection::NotDecidable;
        };
        self.least(&ranked, &|_, i| i)
    }

    /// The minimal elements of the pointwise order: a definition no other applicable one is
    /// strictly better than.  `place` is the parameter of a definition the `i`th rank is of.
    pub(super) fn least(
        &self,
        ranked: &[(u32, Vec<Rank>)],
        place: &dyn Fn(u32, usize) -> usize,
    ) -> Selection {
        if ranked.is_empty() {
            return Selection::NoneApplicable;
        }
        let minimal: Vec<u32> = ranked
            .iter()
            .filter(|a| !ranked.iter().any(|b| self.strictly_better(b, a, place)))
            .map(|(r, _)| *r)
            .collect();
        match minimal.as_slice() {
            [one] => Selection::One(*one),
            _ => Selection::Ambiguous(minimal),
        }
    }

    /// Is definition `b` strictly better than `a` for the call both were ranked on: no worse at
    /// any position and better at one (`Disp-Specific`)?  Where both rank `GENERIC` at a
    /// position, `D-Specific` orders them ([`Self::generic_position_order`]); elsewhere the
    /// ranks' own order does ([`rank_no_worse`]).
    fn strictly_better(
        &self,
        b: &(u32, Vec<Rank>),
        a: &(u32, Vec<Rank>),
        place: &dyn Fn(u32, usize) -> usize,
    ) -> bool {
        let mut better = false;
        for (i, (x, y)) in a.1.iter().zip(&b.1).enumerate() {
            if *x == GENERIC && *y == GENERIC {
                match self.generic_position_order(b.0, a.0, place(b.0, i), place(a.0, i)) {
                    Some(std::cmp::Ordering::Less) => better = true,
                    Some(std::cmp::Ordering::Equal) => {}
                    _ => return false,
                }
            } else if rank_no_worse(*y, *x) {
                better |= rank_order(*y) != rank_order(*x);
            } else {
                return false;
            }
        }
        better
    }

    /// `D-Specific` (@PLN165 B5, B6, @FR-G-Select) between two TEMPLATES at one argument (parameter `i` of `a`, `j` of `b`) where both rank
    /// `GENERIC`: `Less` when `a`'s parameter admits strictly fewer types than `b`'s,
    /// `Greater` the reverse, `Equal` when they admit the same, `None` when neither contains
    /// the other.  Two orders are read and must agree: the PATTERN (`vector<T>` admits fewer
    /// than `T`, being a substitution instance of it and not the reverse), and the BOUND SET
    /// (a strict superset admits fewer).  Where one says fewer and the other more, or either
    /// says neither, the pair is not ordered — the refusing side, which a later rule can
    /// broaden without moving a program.
    fn generic_position_order(
        &self,
        a: u32,
        b: u32,
        i: usize,
        j: usize,
    ) -> Option<std::cmp::Ordering> {
        use std::cmp::Ordering;
        let param = |d: u32, i: usize| {
            self.data
                .def(d)
                .attributes
                .iter()
                .filter(|p| !p.hidden)
                .nth(i)
                .map(|p| p.typedef.clone())
        };
        let (pa, pb) = (param(a, i)?, param(b, j)?);
        let a_in_b = self.pattern_instance(&pb, &pa, &mut Vec::new());
        let b_in_a = self.pattern_instance(&pa, &pb, &mut Vec::new());
        let pattern = match (a_in_b, b_in_a) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => return None,
        };
        let (ba, bb) = (self.position_bounds(&pa), self.position_bounds(&pb));
        let bounds = match (ba.is_superset(&bb), bb.is_superset(&ba)) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => return None,
        };
        match (pattern, bounds) {
            (Ordering::Equal, either) | (either, Ordering::Equal) => Some(either),
            (by_pattern, by_bounds) if by_pattern == by_bounds => Some(by_pattern),
            _ => None,
        }
    }

    /// Is `specific` a substitution instance of `general` — does some assignment of
    /// `general`'s type variables make it `specific`?  A variable in `specific` is an opaque
    /// atom; a variable of `general` met twice must meet the same type twice (`binds` holds
    /// each one's identity spelling).
    fn pattern_instance(
        &self,
        general: &Type,
        specific: &Type,
        binds: &mut Vec<(u32, String)>,
    ) -> bool {
        match general {
            // `(@FR-N-Shape)` — the wrapper is part of the PATTERN: `T?` admits only a nullable
            // spelling, so it meets `σ?` and nothing else, the two peeled together.
            Type::Optional(g) => {
                return match specific {
                    Type::Optional(sp) => self.pattern_instance(g, sp, binds),
                    _ => false,
                };
            }
            Type::Reference(d, _) if self.data.is_type_var_placeholder(*d) => {
                let Some(id) = self.data.key_identity(specific) else {
                    return false;
                };
                if let Some((_, seen)) = binds.iter().find(|(v, _)| v == d) {
                    return *seen == id;
                }
                binds.push((*d, id));
                return true;
            }
            _ => {}
        }
        if !general.has_child_types() || !specific.has_child_types() {
            return general.has_child_types() == specific.has_child_types()
                && self.data.key_identity(general).is_some()
                && self.data.key_identity(general) == self.data.key_identity(specific);
        }
        match general.zip_children(specific) {
            Some(pairs) => pairs
                .into_iter()
                .all(|(g, s)| self.pattern_instance(g, s, binds)),
            None => false,
        }
    }

    /// The interfaces bounding the type variables a parameter type mentions.
    fn position_bounds(&self, tp: &Type) -> std::collections::BTreeSet<String> {
        let mut out = std::collections::BTreeSet::new();
        tp.any_node(&mut |t| {
            if let Type::Reference(d, _) = t.base()
                && self.data.is_type_var_placeholder(*d)
            {
                if let Some(keys) = self.data.type_var_bound_keys.get(d) {
                    out.extend(
                        keys.split('+')
                            .filter(|k| !k.is_empty())
                            .map(str::to_string),
                    );
                }
                for iface_nr in self.data.expand_interface_bounds(&self.data.def(*d).bounds) {
                    out.insert(self.data.def(iface_nr).name().to_string());
                }
            }
            false
        });
        out
    }

    /// `@FR-Disp-Hint` — the definitions a call of `name` parses its arguments WITHOUT a hint
    /// for, as a refusal names them: those of a free overload set, or the members of a set
    /// that take the call's `receiver` when several do ([`crate::data::Data::receiver_shared_in_set`]).
    /// `None` when one definition steers the arguments.
    pub(crate) fn unhinted_set_names(&self, name: &str, receiver: Option<&Type>) -> Option<String> {
        let main = match receiver {
            Some(r) if self.data.receiver_shared_in_set(name, r) => {
                let source = self.data.receiver_overload_source(name, r);
                self.data.source_nr(source, name)
            }
            _ if self.data.has_overload_set(name) => self.data.def_nr(name),
            _ => return None,
        };
        let shown: Vec<String> = self
            .data
            .def(main)
            .attributes
            .iter()
            .filter_map(|a| match a.typedef.base() {
                Type::Routine(r) => Some(*r),
                _ => None,
            })
            .filter(|&r| {
                receiver.is_none_or(|rt| {
                    self.data
                        .visible_params(r)
                        .first()
                        .is_some_and(|p| self.data.param_fits(rt, p))
                })
            })
            .map(|r| self.data.overload_signature(name, r))
            .collect();
        (shown.len() > 1).then(|| format!("`{name}` is {}", shown.join(" and ")))
    }

    /// The two refusals selection can end in, worded once for both call spellings.
    pub(crate) fn report_selection(
        &mut self,
        name: &str,
        given: &[Type],
        sel: &Selection,
        at: Option<&crate::lexer::Position>,
    ) {
        self.report_selection_with(name, given, sel, at, &[]);
    }

    /// `@FR-Disp-Hint` — the typed spelling that cures a refusal where an integer LITERAL
    /// argument is what no definition takes: the literal has no width of its own, so each
    /// narrower integer a definition declares at that position is a way to say which
    /// (`5 as u8`).  Empty when no literal argument meets one.
    fn literal_width_cure(&self, name: &str, given: &[Type], args: &[Value]) -> String {
        let bare = self.data.def_nr(name);
        if bare == u32::MAX {
            return String::new();
        }
        let members: Vec<u32> = self
            .data
            .def(bare)
            .attributes
            .iter()
            .filter_map(|a| match a.typedef.base() {
                Type::Routine(r) => Some(*r),
                _ => None,
            })
            .collect();
        for (i, arg) in args.iter().enumerate() {
            let n = match arg.unspan() {
                Value::Int(n) => i64::from(*n),
                Value::Long(n) => *n,
                _ => continue,
            };
            let Some(given_name) = given.get(i).map(|t| t.source_name(&self.data)) else {
                continue;
            };
            let mut widths: Vec<String> = Vec::new();
            for &r in &members {
                if let Some(p) = self.data.visible_params(r).get(i)
                    && matches!(p.base(), Type::Integer(_))
                {
                    let w = p.source_name(&self.data);
                    if w != given_name && !widths.contains(&w) {
                        widths.push(w);
                    }
                }
            }
            if !widths.is_empty() {
                let spelled: Vec<String> = widths.iter().map(|w| format!("`{n} as {w}`")).collect();
                return format!(
                    "; a literal takes no width from the call — write {}",
                    spelled.join(" or ")
                );
            }
        }
        String::new()
    }

    /// [`Self::report_selection`] with the call's argument VALUES, which a refusal of a literal
    /// argument needs to spell its cure.
    pub(crate) fn report_selection_with(
        &mut self,
        name: &str,
        given: &[Type],
        sel: &Selection,
        at: Option<&crate::lexer::Position>,
        args: &[Value],
    ) {
        let named = !self.placed_names.is_empty();
        let shown: Vec<String> = given
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.is_named_gap(*i))
            .map(|(i, t)| {
                let tp = t.source_name(&self.data);
                match self.placed_names.get(i) {
                    Some(n) if !n.is_empty() => format!("{n}: {tp}"),
                    _ => tp,
                }
            })
            .collect();
        // `@FR-Disp-Ambiguous` is the one refusal of the two with a frozen code: a tie is
        // where a program that compiled under a coarser rule meets this one.
        let ambiguous = matches!(sel, Selection::Ambiguous(_));
        let text = match sel {
            Selection::Ambiguous(taken) => {
                let by: Vec<String> = taken
                    .iter()
                    .map(|&r| self.data.overload_signature_as(name, r, named))
                    .collect();
                format!(
                    "`{name}({})` is ambiguous — it is taken by {} and nothing ranks them; give the call the arguments that pick one, or drop one definition",
                    shown.join(", "),
                    by.join(" and ")
                )
            }
            Selection::NoneApplicable => {
                let bare = self.data.def_nr(name);
                let mut routines: Vec<u32> = if bare == u32::MAX {
                    Vec::new()
                } else {
                    self.data
                        .def(bare)
                        .attributes
                        .iter()
                        .filter_map(|a| match a.typedef.base() {
                            Type::Routine(r) => Some(*r),
                            _ => None,
                        })
                        .collect()
                };
                for d in self.data.visible_iface_defaults(u16::MAX, false, name) {
                    if !routines.contains(&d) {
                        routines.push(d);
                    }
                }
                let declared: Vec<String> = routines
                    .iter()
                    .map(|&r| self.data.overload_signature_as(name, r, named))
                    .collect();
                let mut cure = self.literal_width_cure(name, given, args);
                if cure.is_empty() {
                    cure = self.enum_member_cure(given, &routines);
                }
                format!(
                    "no definition of `{name}` takes ({}) — declared: {}{cure}",
                    shown.join(", "),
                    declared.join(", "),
                )
            }
            _ => return,
        };
        let level = crate::diagnostics::Level::Error;
        match (at, ambiguous) {
            (Some(pos), true) => {
                crate::diagnostic_at!(self.lexer, pos, level, code = "ambiguous-call", "{text}");
            }
            (None, true) => {
                crate::diagnostic!(self.lexer, level, code = "ambiguous-call", "{text}")
            }
            (Some(pos), false) => crate::diagnostic_at!(self.lexer, pos, level, "{text}"),
            (None, false) => crate::diagnostic!(self.lexer, level, "{text}"),
        }
        if ambiguous {
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "convert the argument to the type one definition declares (`i as float`)"
                    .to_string(),
                condition: Some(
                    "that definition is the one meant — the compiler cannot tell which".to_string(),
                ),
                edit: None,
                concept: "multiple dispatch",
                concept_ref: "@F122",
            });
        }
    }
}

impl Parser {
    /// The positions of `routed` held at a struct-enum for which the set names one of that
    /// enum's variants in that position — the positions whose runtime variant decides the
    /// call (`Disp-Dynamic`).  Empty when the static selection is the whole answer, which is
    /// every program that compiled before overload sets existed.  A NULLABLE position counts
    /// only when `nullable` says a null has somewhere to go (D-disp-2: the definition the
    /// call's static types select, which is what a null reached before).
    fn dynamic_positions(&self, main: u32, routed: &[Type], nullable: bool) -> Vec<(usize, u32)> {
        let mut out = Vec::new();
        for (i, t) in routed.iter().enumerate() {
            // Nullability is asked first, as the question it is; the shape is then read through
            // the wrapper.
            if matches!(t, Type::Optional(_)) && !nullable {
                continue;
            }
            let Some(e_nr) = self.decided_enum_of(t) else {
                continue;
            };
            let names_a_variant = self.data.def(main).attributes.iter().any(|a| {
                matches!(a.typedef.base(), Type::Routine(r)
                    if self.placed_as(*r) && self.param_names_variant(*r, i, e_nr))
            });
            if names_a_variant {
                out.push((i, e_nr));
            }
        }
        out
    }

    /// The struct-enum a value of type `t` is held at.  An enum VALUE has two spellings —
    /// `Enum(e, true, …)` for a local held at the enum, `Reference(e, …)` for an element of a
    /// `vector<E>` — and a position test keyed on one of them is blind to the other (the loop
    /// over a collection is the design's very shape).  `can_convert` admits both into an enum slot.
    pub(super) fn decided_enum_of(&self, t: &Type) -> Option<u32> {
        match t.base() {
            Type::Enum(e, true, _) => Some(*e),
            Type::Reference(e, _)
                if matches!(self.data.def(*e).returned().base(), Type::Enum(_, true, _)) =>
            {
                Some(*e)
            }
            _ => None,
        }
    }

    /// Does definition `r` name a variant of the enum `e_nr` at its parameter `at`?
    pub(super) fn param_names_variant(&self, r: u32, at: usize, e_nr: u32) -> bool {
        self.data
            .visible_params(r)
            .get(at)
            .is_some_and(|p| match p.base() {
                Type::Reference(v, _) => {
                    self.data.def_type(*v) == DefType::EnumValue
                        && self.data.def(*v).parent() == e_nr
                }
                _ => false,
            })
    }

    /// `Disp-Dynamic` (@PLN162 step 13): the synthesised dispatcher for a call of `name` whose
    /// routed types hold an enum at a position the set decides by variant.  It is the
    /// canonical `match` of `Disp-Match-Equiv`, built by the compiler: an ordinary function
    /// over the routed types whose body tests the discriminant at each dynamic position and,
    /// for every variant tuple, calls the definition `Disp-Select` picks for those types — so
    /// the runtime answer equals the static one for the runtime types, deterministically, and
    /// both backends compile it as they compile any function.  A tuple no definition takes,
    /// or two take without ranking, is refused at compile time naming the tuple
    /// (`Disp-Exhaustive` / `Disp-Ambiguous` over the closed enum), and `None` is then the
    /// answer: the diagnostic is the whole of it.  Built once per (name, spelling), on pass 2
    /// only — the set is complete only then, and pass 1's static placeholder is never emitted.
    /// The shape is @F20's synthesised enum dispatcher generalised from one position to any.
    /// `fallback` is the definition the call's static types select, when they select one: it
    /// is what a null at a nullable enum position reaches.
    pub(crate) fn dynamic_dispatcher(
        &mut self,
        source: u16,
        name: &str,
        routed: &[Type],
        fallback: Option<u32>,
    ) -> Option<u32> {
        if self.first_pass {
            return None;
        }
        let main = self.data.source_nr(source, name);
        if main == u32::MAX || self.data.def_type(main) != DefType::Dynamic {
            return None;
        }
        let positions = self.dynamic_positions(main, routed, fallback.is_some());
        // `Disp-World` (@PLN162 step 14): in the OPEN profile a static site calls a
        // per-spelling stub too — the one direct call `Disp-Select` picked, as its own
        // function — so that an overload added mid-run has one place per spelling to rebuild
        // and swap; the closed profile keeps step 11's direct call.
        if positions.is_empty() && !(open_world() && self.stub_admissible(main)) {
            return None;
        }
        let spelling = self.data.full_spelling(routed.iter())?;
        let kind = if positions.is_empty() { "sel" } else { "dyn" };
        let dyn_name = format!("{name}__{kind}_{spelling}{}", self.by_names());
        let existing = self.data.def_nr(&format!("n_{dyn_name}"));
        if existing != u32::MAX {
            return Some(existing);
        }
        self.build_specialisation(source, name, routed, &positions, &dyn_name, fallback)
    }

    /// Can a static call of the set `main` take the open profile's per-spelling stub?  Only a
    /// set the reload host can GROW is worth one: the stdlib is never watched, and a set with
    /// a generic member, or a call inside a generic body, is instantiated per use — a stub
    /// over a type parameter is the wrong shape (measured: the stdlib's `len(both: vector)`
    /// refused its own stub, *expected vector<T>, got vector<T>*).
    fn stub_admissible(&self, main: u32) -> bool {
        if crate::file_access::is_stdlib_source(self.data.def(main).position().file.as_str()) {
            return false;
        }
        if self.context == u32::MAX || self.data.def_type(self.context) == DefType::Generic {
            return false;
        }
        self.data
            .def(main)
            .attributes
            .iter()
            .all(|a| match a.typedef.base() {
                Type::Routine(r) => self.data.def_type(*r) == DefType::Function,
                _ => true,
            })
    }

    /// The body of a specialisation of `name` for the routed types: one leaf per variant
    /// tuple over `positions`, each the definition `Disp-Select` picks for that tuple, under
    /// the discriminant tests that reach it — or, with no dynamic position (the open profile's
    /// static stub), the one leaf as the whole body.  Registered as `dyn_name`.  `fallback` is
    /// the static selection, the leaf a null at a nullable dynamic position reaches.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn build_specialisation(
        &mut self,
        source: u16,
        name: &str,
        routed: &[Type],
        positions: &[(usize, u32)],
        dyn_name: &str,
        fallback: Option<u32>,
    ) -> Option<u32> {
        // Every variant tuple over the dynamic positions, each with the definition
        // `Disp-Select` picks for it — computed before anything is built, so a refused leaf
        // builds nothing.
        let choices: Vec<Vec<u32>> = positions
            .iter()
            .map(|(_, e)| {
                self.data
                    .definitions
                    .iter()
                    .enumerate()
                    .filter(|(_, d)| d.def_type == DefType::EnumValue && d.parent() == *e)
                    .map(|(i, _)| i as u32)
                    .collect()
            })
            .collect();
        let mut tuples: Vec<Vec<u32>> = vec![Vec::new()];
        for c in &choices {
            tuples = tuples
                .into_iter()
                .flat_map(|t| {
                    c.iter().map(move |v| {
                        let mut n = t.clone();
                        n.push(*v);
                        n
                    })
                })
                .collect();
        }
        let mut leaves: Vec<(Vec<u32>, u32, Vec<Type>)> = Vec::with_capacity(tuples.len());
        for tuple in &tuples {
            let mut leaf_types = routed.to_vec();
            for ((pos, _), v) in positions.iter().zip(tuple) {
                leaf_types[*pos] = Type::Reference(*v, Deps::none());
            }
            match self.select_overload(source, name, &leaf_types) {
                Selection::One(d) => leaves.push((tuple.clone(), d, leaf_types)),
                sel @ (Selection::Ambiguous(_) | Selection::NoneApplicable) => {
                    // A static stub has nothing to enumerate: its caller already holds the
                    // verdict for these types, and the ladder answers a name no set decides.
                    if positions.is_empty() {
                        return None;
                    }
                    self.report_dynamic_leaf(name, routed, &leaf_types, &sel);
                    self.reported_dynamic_refusal = true;
                    return None;
                }
                Selection::NotDecidable => return None,
            }
        }
        // `Disp-Dynamic` over a NULLABLE enum position (D-disp-2): a present value's variant
        // decides exactly as a dense one's does, and a null — which has no variant — reaches
        // the definition the call's static types select, which is what it reached before the
        // position was dynamic.  Only a call that has a static selection makes a nullable
        // position dynamic (`dynamic_positions`), so a null always has that leaf.
        // (The instances below are read with their own calls, which give no names.)
        self.placed_names.clear();
        let null_leaf = fallback.filter(|_| {
            positions
                .iter()
                .any(|(pos, _)| matches!(routed[*pos], Type::Optional(_)))
        });
        // A variant tuple — or a null at a nullable position — may select a TEMPLATE member
        // (@PLN165 B7, @FR-G-Select).  Its leaf is the template's instance at that tuple's types — the
        // variant's own type at a dynamic position — built the way a static call builds it,
        // so the leaf is what the call would reach had the variant been its static type
        // (`Disp-Match-Equiv`).  An instance that cannot be built refuses the call naming the
        // template, never answering every variant with the static selection.
        for leaf in &mut leaves {
            if self.data.def_type(leaf.1) == DefType::Generic {
                leaf.1 = self.instantiate_template(leaf.1, name, &leaf.2);
            }
        }
        let null_leaf = null_leaf.map(|d| {
            if self.data.def_type(d) == DefType::Generic {
                self.instantiate_template(d, name, routed)
            } else {
                d
            }
        });
        let failed = leaves
            .iter()
            .map(|(_, d, ts)| (*d, ts.clone()))
            .chain(null_leaf.map(|d| (d, routed.to_vec())))
            .find(|(d, _)| *d == u32::MAX || self.data.def_type(*d) == DefType::Generic);
        if let Some((_, leaf_types)) = failed {
            let shown = |data: &crate::data::Data, ts: &[Type]| -> String {
                ts.iter()
                    .map(|t| t.source_name(data))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let text = format!(
                "`{name}({})` decides by variant, and at ({}) no instance of the generic it selects can be built",
                shown(&self.data, routed),
                shown(&self.data, &leaf_types),
            );
            crate::diagnostic!(self.lexer, crate::diagnostics::Level::Error, "{text}");
            self.reported_dynamic_refusal = true;
            return None;
        }
        let ret = self.data.def(leaves[0].1).returned().clone();
        // One dispatcher has ONE return type, so the definitions it chooses between must agree
        // on it — DESIGN.md's open question 4, at the one place it cannot stay open.  A
        // `Fireball` leaf answering `integer` beside an enum-level leaf answering `text` read the
        // text through the integer's frame on the interpreter and did not compile on `--native`.
        // A static site calls one definition and is not this question.
        let ret_ref = self.data.def(leaves[0].1).returned_ref;
        let p_attr = if self.data.def(leaves[0].1).returned_ref_param == u16::MAX {
            0
        } else {
            self.data.def(leaves[0].1).returned_ref_param
        };
        let differs = leaves
            .iter()
            .map(|(_, d, _)| *d)
            .chain(null_leaf)
            .find(|d| {
                let def = self.data.def(*d);
                let dp = if def.returned_ref_param == u16::MAX {
                    0
                } else {
                    def.returned_ref_param
                };
                self.data.key_identity(def.returned()) != self.data.key_identity(&ret)
                    || def.returned_ref != ret_ref
                    || (ret_ref && dp != p_attr)
            });
        if let Some(other) = differs {
            self.report_mixed_returns(name, routed, leaves[0].1, other);
            self.reported_dynamic_refusal = true;
            return None;
        }
        let argument = |name: String, typedef: Type, default: Value| Argument {
            name,
            typedef,
            default,
            constant: false,
            ref_pos: (0, 0),
            const_pos: (0, 0),
            name_made: true,
        };
        // A dynamic position is declared at the ENUM type whichever spelling the call held it
        // in, so the tag read is on an enum-typed variable as @F20's is; the other positions
        // keep the call's types.  Where a null can arrive, a nullable position takes the
        // nullability the static selection declares there, so the call into the dispatcher is
        // checked exactly as the direct call was: the `(N-Store)` warning stays at each call
        // site instead of moving, once, into this body.
        let declared: Vec<Type> = routed
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let dynamic = positions
                    .iter()
                    .find(|(pos, _)| *pos == i)
                    .map(|(_, e)| Type::Enum(*e, true, Deps::none()));
                if dynamic.is_none()
                    && let Some(link) = self.link_a_leaf_declares(&leaves, null_leaf, i)
                {
                    return link;
                }
                // A `null` literal has no type of its own: the parameter takes a leaf's, and each
                // leaf is handed the literal itself (`specialisation_call`).
                if *t == Type::Null {
                    return self.null_leaf_type(&leaves, i);
                }
                match null_leaf {
                    Some(fb) if matches!(t, Type::Optional(_)) => {
                        let base = dynamic.unwrap_or_else(|| t.base().clone());
                        let wants_null = self
                            .data
                            .def(fb)
                            .attributes
                            .iter()
                            .filter(|a| !a.hidden)
                            .nth(i)
                            .is_some_and(|a| matches!(a.typedef, Type::Optional(_)));
                        if wants_null {
                            Type::optional(base)
                        } else {
                            base
                        }
                    }
                    _ => dynamic.unwrap_or_else(|| t.clone()),
                }
            })
            .collect();
        // What a leaf's call is given: the parameters, a `null` literal as itself.
        let handed: Vec<Type> = declared
            .iter()
            .zip(routed)
            .map(|(d, t)| {
                if *t == Type::Null {
                    Type::Null
                } else {
                    d.clone()
                }
            })
            .collect();
        let mut args: Vec<Argument> = declared
            .iter()
            .enumerate()
            .map(|(i, tp)| argument(format!("d{i}"), tp.clone(), Value::Null))
            .collect();
        // C124 — a dispatcher position is `const` exactly when EVERY definition it can choose
        // declares that parameter `const`: then a const argument reaches the dispatcher, and the
        // dispatcher hands it on to const parameters only.  One plain member makes the position
        // plain, and a const argument is refused at the call as it would be by that member.
        for (i, arg) in args.iter_mut().enumerate() {
            arg.constant = leaves.iter().map(|(_, d, _)| *d).chain(null_leaf).all(|d| {
                self.data
                    .def(d)
                    .attributes
                    .iter()
                    .filter(|a| !a.hidden)
                    .nth(i)
                    .is_some_and(|a| a.value_const)
            });
        }
        // The hidden buffers (a text return's accumulator) of the first leaf definition that
        // carries any, forwarded only to the leaves that declare them — @F20's rule.
        let mut hidden: Vec<(Type, Value)> = leaves
            .iter()
            .map(|(_, d, _)| *d)
            .chain(null_leaf)
            .map(|d| {
                self.data
                    .def(d)
                    .attributes
                    .iter()
                    .filter(|a| a.hidden)
                    .map(|a| (a.typedef.clone(), a.value.clone()))
                    .collect::<Vec<_>>()
            })
            .find(|h| !h.is_empty())
            .unwrap_or_default();
        // Which buffers a text is written in follows from a leaf's body.  Where the program can
        // change while it runs its calls keep the buffers they have, so there is one to hand on
        // whatever the leaf is.
        if hidden.is_empty() && open_world() && matches!(ret.base(), Type::Text(_)) {
            hidden.push((
                Type::RefVar(Box::new(Type::Text(Deps::none()))),
                Value::Null,
            ));
        }
        // Forwarded under the DISPATCHER's own names, not the leaf's: a leaf's buffer may carry
        // a name the dispatcher's own text-return promotion also mints — a generic instance's
        // `___tret_1` — and the two then were one variable, every leaf's result assigned into
        // the buffer it had just filled (a SIGSEGV on the interpreter;
        // @PLN165 B7).  The buffers go to the leaves by position, so the name is the
        // dispatcher's to choose.
        let hidden_names: Vec<String> = (0..hidden.len()).map(|k| format!("__fwd_{k}")).collect();
        for ((typedef, value), fwd) in hidden.iter().zip(&hidden_names) {
            args.push(argument(fwd.clone(), typedef.clone(), value.clone()));
        }
        // The dispatcher is built as its own function: the caller's parsing context is put
        // aside and restored, whatever the outcome.
        let saved_context = self.context;
        let file = self.lexer.pos().file;
        let saved_vars = std::mem::replace(&mut self.vars, Function::new(dyn_name, file.as_str()));
        let saved_expected = std::mem::replace(&mut self.expected, Type::Unknown(0));
        let fn_nr = self.data.add_fn(&mut self.lexer, dyn_name, &args);
        for attr in &mut self.data.definitions[fn_nr as usize].attributes {
            attr.name_made = true;
        }
        let ret_const = leaves
            .iter()
            .map(|(_, d, _)| *d)
            .chain(null_leaf)
            .any(|d| self.data.def(d).returned_const);
        let ret_ool = ret_ref
            && leaves
                .iter()
                .map(|(_, d, _)| *d)
                .chain(null_leaf)
                .all(|d| self.data.def(d).returned_ref_ool);
        let mut ret = ret;
        // `@FR-Disp-Return` — the leaf's return deps index the LEAF's attributes; the
        // dispatcher's are the call's visible positions and then the forwarded buffers.  A call
        // that omits defaulted parameters gives the dispatcher fewer visible positions, and the
        // leaf's text buffer (after its defaults) named no attribute of it (loft#2849).  Renumbered
        // here: visible `i` stays `i` where the dispatcher has it, the `k`-th hidden buffer is
        // `__fwd_k`.  A dep on a parameter the call left to its default names a value the leaf
        // call makes, no parameter of the dispatcher, and is dropped.
        let leaf_attrs = &self.data.def(leaves[0].1).attributes;
        let deps = ret.depend();
        let renumbered: Vec<u16> = deps
            .iter()
            .filter_map(|&d| {
                let a = leaf_attrs.get(usize::from(d))?;
                let before = &leaf_attrs[..usize::from(d)];
                let (rank, room, base) = if a.hidden {
                    (
                        before.iter().filter(|b| b.hidden).count(),
                        hidden.len(),
                        declared.len(),
                    )
                } else {
                    (
                        before.iter().filter(|b| !b.hidden).count(),
                        declared.len(),
                        0,
                    )
                };
                (rank < room).then(|| u16::try_from(base + rank).unwrap_or(u16::MAX))
            })
            .collect();
        if renumbered != deps {
            ret = ret.rewrap_deps(&Deps::attrs(renumbered));
        }
        if ret_ref && !matches!(ret.base(), Type::Tuple(_)) {
            ret = ret.rewrap_deps(&Deps::attrs(vec![p_attr]));
        }
        let built = if fn_nr == u32::MAX {
            None
        } else {
            self.data.mark_synthetic(fn_nr, "dynamic_dispatcher");
            self.context = fn_nr;
            self.data.set_returned(fn_nr, ret.clone());
            self.data.definitions[fn_nr as usize].returned_ref = ret_ref;
            self.data.definitions[fn_nr as usize].returned_const = ret_const;
            self.data.definitions[fn_nr as usize].returned_ref_ool = ret_ool;
            if ret_ref {
                self.data.definitions[fn_nr as usize].returned_ref_param = p_attr;
            }
            // Every parameter of a dispatcher is the compiler's: `d{i}` and `__fwd_{k}`.
            for a in &args {
                let v = self.create_var(crate::variables::VarName::made(&a.name), &a.typedef);
                if v != u16::MAX {
                    self.vars.become_argument(v);
                }
            }
            let visible: Vec<u16> = (0..routed.len())
                .map(|i| {
                    self.vars
                        .var(crate::variables::VarName::made(&format!("d{i}")))
                })
                .collect();
            let hidden_vars: Vec<(Value, Type)> = hidden
                .iter()
                .zip(&hidden_names)
                .map(|((typedef, _), fwd)| {
                    (
                        Value::Var(self.vars.var(crate::variables::VarName::made(fwd))),
                        typedef.clone(),
                    )
                })
                .collect();
            let mut ls = Vec::new();
            for (tuple, d, _) in &leaves {
                let mut cond: Option<Value> = None;
                for ((pos, _), v) in positions.iter().zip(tuple) {
                    let disc = match self.data.def(*v).attributes().first().map(|a| &a.value) {
                        Some(Value::Enum(nr, _)) => i32::from(*nr),
                        _ => 0,
                    };
                    let get_enum =
                        self.cl("OpGetEnum", &[Value::Var(visible[*pos]), Value::Int(0)]);
                    let get_int = self.cl("OpConvIntFromEnum", &[get_enum]);
                    let test = self.cl("OpEqInt", &[get_int, Value::Int(disc)]);
                    cond = Some(match cond {
                        None => test,
                        Some(c) => v_if(c, test, Value::Boolean(false)),
                    });
                }
                // The leaf's static types: the variant at each dynamic position, which is what
                // the tag test just established, so the argument check sees no conversion.
                let mut call_types = handed.clone();
                for ((pos, _), v) in positions.iter().zip(tuple) {
                    call_types[*pos] = Type::Reference(*v, Deps::none());
                }
                let code = self.specialisation_call(*d, call_types, &visible, &hidden_vars);
                match cond {
                    Some(c) => {
                        let ret_call =
                            v_block(vec![Value::Return(Box::new(code))], Type::Void, "ret");
                        ls.push(v_if(c, ret_call, Value::Null));
                    }
                    // The static stub: no tag to test, the one leaf is the body.
                    None => ls.push(Value::Return(Box::new(code))),
                }
            }
            if let Some(fb) = null_leaf {
                // Every tag test failed, which only a null can make happen: the static
                // selection's definition, called with the dispatcher's own parameter types.
                let code = self.specialisation_call(fb, handed.clone(), &visible, &hidden_vars);
                ls.push(Value::Return(Box::new(code)));
            } else if !positions.is_empty() {
                // Every tuple has a leaf (the refusals above guarantee it), so only an ABSENT
                // argument reaches here — a dense enum parameter that received a null, whose
                // discriminant 0 is no variant.  The match answers null (@FR-M-Variant,
                // the nullable-subject paragraph), and it must be the TYPED null: a bare
                // `Value::Null` pushes nothing, which the interpreter returned as stale stack
                // bytes and native as `0` (loft#1778).
                let null = if ret_ref {
                    let sentinel = self.cl("OpNullRefSentinel", &[]);
                    if self.data.is_slot_place_return(self.context) {
                        self.cl("OpSlotTag", &[sentinel])
                    } else {
                        sentinel
                    }
                } else {
                    self.null_value(&ret)
                };
                ls.push(Value::Return(Box::new(null)));
            }
            self.data.bodies[fn_nr as usize].code = v_block(ls, ret, "dynamic_fn");
            self.data.set_body(fn_nr, self.vars.clone());
            Some(fn_nr)
        };
        self.context = saved_context;
        self.vars = saved_vars;
        self.expected = saved_expected;
        built
    }

    /// The `&T` a definition a dispatcher can choose declares at visible position `i`: the
    /// dispatcher then takes the caller's place itself, as that definition does, and hands it on
    /// (`@FR-Disp-Match-Equiv`).  Declared at the argument's own type, the place was lost at the
    /// dispatcher and every `&` parameter was refused there (loft#3259).
    fn link_a_leaf_declares(
        &self,
        leaves: &[(Vec<u32>, u32, Vec<Type>)],
        null_leaf: Option<u32>,
        i: usize,
    ) -> Option<Type> {
        leaves
            .iter()
            .map(|(_, d, _)| *d)
            .chain(null_leaf)
            .find_map(|d| {
                self.data
                    .def(d)
                    .attributes
                    .iter()
                    .filter(|a| !a.hidden)
                    .nth(i)
                    .filter(|a| matches!(a.typedef.base(), Type::RefVar(_)))
                    .map(|a| a.typedef.clone())
            })
    }

    /// The type a dispatcher declares at visible position `i` where the call holds a `null`
    /// literal: a leaf's own there, a nullable one first.
    fn null_leaf_type(&self, leaves: &[(Vec<u32>, u32, Vec<Type>)], i: usize) -> Type {
        let mut found = Type::Null;
        for (_, d, _) in leaves {
            let Some(a) = self
                .data
                .def(*d)
                .attributes
                .iter()
                .filter(|a| !a.hidden)
                .nth(i)
            else {
                continue;
            };
            if matches!(a.typedef, Type::Optional(_)) {
                return a.typedef.without_deps();
            }
            if found == Type::Null {
                found = a.typedef.without_deps();
            }
        }
        found
    }

    /// One leaf of a specialisation: a call of `d` with the dispatcher's own visible
    /// parameters under `call_types`.  An omitted defaulted parameter takes its default here,
    /// exactly as at a direct call, BEFORE the dispatcher's buffers follow: the call is built
    /// positionally, and appended straight after the supplied arguments a forwarded buffer
    /// landed in the omitted parameter's slot (measured: *expected integer, got &text on
    /// argument 2*, on a set with `k: integer = 7`).  The buffers go only to a leaf that
    /// declares them.
    fn specialisation_call(
        &mut self,
        d: u32,
        mut call_types: Vec<Type>,
        visible: &[u16],
        hidden_vars: &[(Value, Type)],
    ) -> Value {
        let supplied = call_types.len();
        let mut call_args: Vec<Value> = visible
            .iter()
            .zip(&call_types)
            .map(|(v, t)| {
                if *t == Type::Null {
                    Value::Null
                } else {
                    Value::Var(*v)
                }
            })
            .collect();
        let omitted: Vec<(Value, Type)> = self
            .data
            .def(d)
            .attributes
            .iter()
            .filter(|a| !a.hidden)
            .skip(supplied)
            .map(|a| (a.value.clone(), a.typedef.clone()))
            .collect();
        for (v, t) in omitted {
            call_args.push(v);
            call_types.push(t);
        }
        if self.data.def(d).attributes.iter().any(|a| a.hidden) {
            for (v, t) in hidden_vars {
                call_args.push(v.clone());
                call_types.push(t.clone());
            }
        }
        let at = *self.lexer.pos();
        let arg_pos = vec![at; call_args.len()];
        let mut code = Value::Null;
        let call_tp = self.call_nr(
            &mut code,
            d,
            &call_args,
            &call_types,
            true,
            &arg_pos,
            Some(&at),
        );
        if self.data.def(self.context).returned_ref {
            let expected = self.data.def(self.context).returned().clone();
            let _ = self.prepare_place_return_expr(&mut code, &call_tp, &expected);
            if self.data.is_slot_place_return(self.context) {
                self.lower_slot_return_leaf(&mut code, &expected);
            } else if self.data.def(self.context).returned_ref_ool {
                let null_sentinel = self.cl("OpNullRefSentinel", &[]);
                Self::strip_ool_leaf(&mut code, &self.data, &null_sentinel);
            }
        }
        code
    }
}

/// Is this run the OPEN profile (`Disp-World`, @PLN162 step 14) — the one whose method sets
/// grow while the program runs?  It is `LOFT_LIVE_RELOAD=1`, the same switch that arms tier-0
/// live reload (`live_reload.rs`), read once: the running program and the reload host's shadow
/// session must lower a call the same way, and both read it here.  Off, the lowering is the
/// closed profile's direct call and nothing in this file is reached for a static site.
pub(crate) fn open_world() -> bool {
    static OPEN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OPEN.get_or_init(|| std::env::var("LOFT_LIVE_RELOAD").is_ok_and(|v| v != "0"))
}

impl Parser {
    /// `@FR-Disp-World` (@PLN162 step 14): the specialisation `old` — a `__sel_` stub or a
    /// `__dyn_` dispatcher — built AGAIN in world `world`, as a new def `<old>__w<world>` over
    /// the same routed types with every leaf selected from the set as it is now, for the
    /// reload host to swap in behind the old def's number.  `None` when the new world cannot
    /// take it: a tuple the set no longer decides is reported exactly as at a dynamic site,
    /// and the host then refuses the add that caused it.
    ///
    /// Compiled where its one caller is: the reload host (`live_reload.rs`) is not built for
    /// `wasm32`, and there this method was dead code the wasm lib build warned about.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn rebuild_specialisation(&mut self, old: u32, world: u32) -> Option<u32> {
        let def = self.data.def(old);
        let full = def.name.clone();
        let source = def.source;
        // The routed positions are the `d<i>` parameters; the buffers a text return forwards
        // (`__work_…`, `___tret_…`) are the specialisation's own and are minted again.
        let mut routed: Vec<Type> = def
            .attributes
            .iter()
            .filter(|a| !a.hidden && !a.label().starts_with("__"))
            .map(|a| a.typedef.clone())
            .collect();
        let bare = full.strip_prefix("n_")?;
        let (name, spelling) = bare
            .split_once("__dyn_")
            .or_else(|| bare.split_once("__sel_"))?;
        let name = name.to_string();
        let spelling = self.take_by_names(spelling);
        // A nullable position may be DECLARED dense (it mirrors the static selection, D-disp-2);
        // what the call routed is in the spelling the specialisation is named by.
        let parts: Vec<&str> = spelling.split('#').collect();
        if parts.len() == routed.len() {
            for (t, part) in routed.iter_mut().zip(parts) {
                if part.ends_with('?') && !matches!(t, Type::Optional(_)) {
                    *t = Type::optional(t.clone());
                }
            }
        }
        let main = self.data.source_nr(source, &name);
        if main == u32::MAX || self.data.def_type(main) != DefType::Dynamic {
            return None;
        }
        let sel = self.select_overload(source, &name, &routed);
        let fallback = match sel {
            Selection::One(d) => Some(d),
            _ => None,
        };
        let positions = self.dynamic_positions(main, &routed, fallback.is_some());
        // A call whose kinds are known has no caller here to say what it cannot decide.
        if positions.is_empty() && !matches!(sel, Selection::One(_) | Selection::NotDecidable) {
            self.report_dynamic_leaf(&name, &routed, &routed, &sel);
            return None;
        }
        let dyn_name = format!("{bare}__w{world}");
        let built =
            self.build_specialisation(source, &name, &routed, &positions, &dyn_name, fallback);
        self.placed_names.clear();
        built
    }
}

impl Parser {
    /// A dynamic site refused because two of the definitions it chooses between return
    /// different types: the dispatcher is one function and has one.
    fn report_mixed_returns(&mut self, name: &str, routed: &[Type], one: u32, other: u32) {
        let call = routed
            .iter()
            .map(|t| t.source_name(&self.data))
            .collect::<Vec<_>>()
            .join(", ");
        let shown = |data: &crate::data::Data, d: u32| {
            let def = data.def(d);
            let amp = if def.returned_ref && !matches!(def.returned().base(), Type::RefVar(_)) {
                "&"
            } else {
                ""
            };
            format!(
                "{} -> {amp}{}",
                data.overload_signature(name, d),
                def.returned().source_name(data)
            )
        };
        let (a, b) = (shown(&self.data, one), shown(&self.data, other));
        crate::diagnostic!(
            self.lexer,
            crate::diagnostics::Level::Error,
            "`{name}({call})` is decided by the runtime variant, but its definitions return different types — {a} and {b}; give them one return type, or call with a value held at the variant"
        );
    }

    /// A dynamic site refused at one variant tuple, worded from the call the author WROTE —
    /// the static types — down to the tuple the closed enumeration could not decide, which
    /// the author never spelled.
    fn report_dynamic_leaf(&mut self, name: &str, routed: &[Type], leaf: &[Type], sel: &Selection) {
        let shown = |data: &crate::data::Data, ts: &[Type]| -> String {
            ts.iter()
                .map(|t| t.source_name(data))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let call = shown(&self.data, routed);
        let tuple = shown(&self.data, leaf);
        // One dispatched argument is a variant, not a pair (loft#2089).
        let what = match leaf.len() {
            1 => "variant",
            2 => "pair",
            _ => "combination",
        };
        let text = match sel {
            Selection::Ambiguous(taken) => {
                let by: Vec<String> = taken
                    .iter()
                    .map(|&r| self.data.overload_signature(name, r))
                    .collect();
                format!(
                    "`{name}({call})` is ambiguous at ({tuple}) — that {what} is taken by {} and nothing ranks them; give the call the arguments that pick one, or drop one definition",
                    by.join(" and ")
                )
            }
            Selection::NoneApplicable => {
                let bare = self.data.def_nr(name);
                let declared: Vec<String> = self
                    .data
                    .def(bare)
                    .attributes
                    .iter()
                    .filter_map(|a| match a.typedef.base() {
                        Type::Routine(r) => Some(*r),
                        _ => None,
                    })
                    .map(|r| self.data.overload_signature(name, r))
                    .collect();
                format!(
                    "`{name}({call})` has no definition for the {what} ({tuple}) — declared: {}; add one, or a definition at the enum",
                    declared.join(", ")
                )
            }
            _ => return,
        };
        crate::diagnostic!(self.lexer, crate::diagnostics::Level::Error, "{text}");
    }
}

#[derive(Clone, Copy)]
enum QuoteScan {
    Double { escaped: bool, hole: usize },
    Backtick { hole: usize },
}

fn step_quote_literal(
    c: char,
    quotes: &mut [QuoteScan; 16],
    qlen: &mut usize,
    chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
    after_fn: &mut bool,
) -> bool {
    if *qlen == 0 {
        return false;
    }
    match &mut quotes[*qlen - 1] {
        QuoteScan::Double { escaped, hole } if *hole == 0 => {
            if c == '"' || c == '\n' {
                *qlen -= 1;
            } else if c == '\\' {
                if *escaped && chars.peek().map(|&(_, ch)| ch) == Some('"') {
                    chars.next();
                    *qlen -= 1;
                } else {
                    chars.next();
                }
            } else if c == '{' {
                if chars.peek().map(|&(_, ch)| ch) == Some('{') {
                    chars.next();
                } else {
                    *hole = 1;
                    *after_fn = false;
                }
            }
            true
        }
        QuoteScan::Backtick { hole } if *hole == 0 => {
            if c == '`' {
                *qlen -= 1;
            } else if c == '\\' {
                chars.next();
            } else if c == '{' {
                if chars.peek().map(|&(_, ch)| ch) == Some('{') {
                    chars.next();
                } else {
                    *hole = 1;
                    *after_fn = false;
                }
            }
            true
        }
        _ => false,
    }
}

/// Count `fn <ident>` declarations in `text`, skipping `//` comments, string/backtick/char
/// literals (with `{…}` format-expression holes), and anonymous `fn(…)` lambdas or types.
fn count_declared_fn_names(text: &str) -> std::collections::HashMap<String, usize> {
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut quotes = [QuoteScan::Backtick { hole: 0 }; 16];
    let mut qlen = 0usize;
    let mut after_fn = false;
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if step_quote_literal(c, &mut quotes, &mut qlen, &mut chars, &mut after_fn) {
            continue;
        }
        let peek_ch = chars.peek().map(|&(_, ch)| ch);
        if c == '/' && peek_ch == Some('/') {
            for (_, ch) in chars.by_ref() {
                if ch == '\n' {
                    break;
                }
            }
        } else if c == '"' {
            if qlen < quotes.len() {
                quotes[qlen] = QuoteScan::Double {
                    escaped: false,
                    hole: 0,
                };
                qlen += 1;
            }
            after_fn = false;
        } else if c == '\\' && peek_ch == Some('"') {
            chars.next();
            if qlen < quotes.len() {
                quotes[qlen] = QuoteScan::Double {
                    escaped: true,
                    hole: 0,
                };
                qlen += 1;
            }
            after_fn = false;
        } else if c == '`' {
            if qlen < quotes.len() {
                quotes[qlen] = QuoteScan::Backtick { hole: 0 };
                qlen += 1;
            }
            after_fn = false;
        } else if c == '\'' {
            if peek_ch == Some('\\') {
                chars.next();
            }
            chars.next();
            if chars.peek().map(|&(_, ch)| ch) == Some('\'') {
                chars.next();
            }
            after_fn = false;
        } else if c == '{' {
            if qlen > 0 {
                let (QuoteScan::Double { hole, .. } | QuoteScan::Backtick { hole }) =
                    &mut quotes[qlen - 1];
                *hole += 1;
            }
            after_fn = false;
        } else if c == '}' {
            if qlen > 0 {
                let (QuoteScan::Double { hole, .. } | QuoteScan::Backtick { hole }) =
                    &mut quotes[qlen - 1];
                *hole = hole.saturating_sub(1);
            }
            after_fn = false;
        } else if c.is_alphabetic() || c == '_' {
            let mut end = start + c.len_utf8();
            while let Some(&(idx, ch)) = chars.peek() {
                if ch.is_alphanumeric() || ch == '_' {
                    end = idx + ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let word = &text[start..end];
            if after_fn {
                if let Some(n) = counts.get_mut(word) {
                    *n += 1;
                } else {
                    counts.insert(word.to_string(), 1);
                }
            }
            after_fn = word == "fn";
        } else if !c.is_whitespace() {
            after_fn = false;
        }
    }
    counts
}
