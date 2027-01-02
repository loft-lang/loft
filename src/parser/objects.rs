// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

use super::left_values::{IN_RECORD, IN_TEXT};
use super::{
    AmpHead, DefType, HashSet, IntegerSpec, Level, LexItem, LexResult, Mode, OUTPUT_DEFAULT,
    OutputState, Parser, Position, RebuildWatch, SKIP_TOKEN, SKIP_WIDTH, ToString, Type, Value,
    diagnostic_format, to_default, v_block, v_if, v_set,
};

// Variable resolution, struct construction, and object parsing.

/// One member of a linked collection GROUP — a field whose collection is one route to a
/// record set shared with its siblings (@FR-Col-Group).
pub(crate) struct GroupMember {
    /// Index of the field in its container's attribute list, which is DECLARATION order.
    pub(crate) a_nr: usize,
    pub(crate) name: String,
    /// Keyed kinds are what make a group form at all; a plain `vector` member is a member
    /// but cannot be the reason there is a group.
    pub(crate) keyed: bool,
}

/// The ops a struct-literal field parse cannot emit in place, collected for the
/// caller (`Parser::parse_object`) to splice at a fixed point.  Both exist
/// because a field's ops are order-sensitive against the record-creation
/// prelude (`Set(x, Null)` + `OpDatabase`), and the field parse does not know
/// where that prelude ends.
/// A spec a type owns, split by `Parser::field_shape`: the field-shaping part every type's
/// spec has, and the rest, which the type's `operator to_text(self, spec)` receives.
pub(super) struct FieldShape {
    /// The pad character, when one is written before the alignment.
    pub(super) fill: Option<char>,
    /// `<` −1, `^` 0, `>` 1; `None` keeps the default alignment.
    pub(super) dir: Option<i32>,
    /// The minimum field width, 0 for none.
    pub(super) width: i32,
    /// What is left — the type's own spec, as written.
    pub(super) rest: String,
}

#[derive(Default)]
pub(crate) struct FieldSinks {
    /// #330 — a field initialiser that READS the in-place target, lifted into a
    /// temp that must run BEFORE the prelude re-inits the record.
    hoists: Vec<Value>,
    /// #437 — the 4-byte header zeroing for each VECTOR field, spliced as one
    /// block directly AFTER the prelude so no field's header is cleared after
    /// its contents land.
    vector_headers: Vec<Value>,
    /// loft#924 — byte offsets of the fields whose header `parse_object` already
    /// zeroed in the prelude because they belong to a LINKED COLLECTION GROUP.
    /// The field parse and `object_init` both consult it so the header is written
    /// once, in the one place that can order it ahead of every member's fill.
    group_primed: HashSet<u16>,
    /// loft#926 — collection fields this literal gives RECORDS to, as opposed to the
    /// `field: []` that every construction of a linked group writes.  Only a member
    /// actually handed records can surprise the author about which set they landed in,
    /// so this, not `found_fields`, is what the advice counts — and what a member's fill
    /// asks for the records already in its group.
    filled_collections: HashSet<String>,
    /// loft#1266 — the VECTOR members this literal filled in bulk, each owing its linked
    /// group's other members an `OpIndexGroup`.  Deferred to the end of `parse_object`
    /// rather than emitted at the field: a member later in the same literal may file records
    /// of its own, and the walk is to find those too.
    group_fills: Vec<Value>,
    /// loft#1574 — a collection member of a literal rebuilt into a whole local reads that local,
    /// or runs code that must precede the release the rebuild makes: the literal is parsed
    /// again, built apart and bound (`parse_object`'s retry).
    build_apart: bool,
    /// `@FR-R-InPlaceLiteral` — a COLLECTION field's value, built in the field itself, reads the
    /// projection place the literal is written into: the literal is parsed again, built apart
    /// and copied in (`Parser::inplace_place_declined`).
    decline_place: bool,
    /// @PLN91 — why the literal left its destination (`build_apart` / `decline_place`), and
    /// what each field that reads the place did, for the `literal_into_place` state route.
    apart_reason: &'static str,
    decline_reason: &'static str,
    place_notes: Vec<String>,
    /// The literal is written into a PROJECTION place (`place_hint`), which can decline to the
    /// build-apart road (`decline_place`); a whole-variable destination cannot.
    projection_place: bool,
    /// `@FR-R-Demote` — the literal's destination variable, the fields whose value is that
    /// variable whole, how many other field values mention it, and (pass 2) the field the
    /// prelude already filled by moving the old record into it.
    demote_dest: Option<u16>,
    demote_candidates: Vec<String>,
    demote_other: u32,
    demote_field: Option<String>,
}
/// The IR of a primed value with the place it is built THROUGH taken out of each write's
/// receiver slot, so what remains is what its items read.  Only the receiver POSITION is
/// masked — the first argument of each top-level write (`OpPushInt(<field>, item)`,
/// `_elm = OpNewRecord(<field>, …)`, `OpFinishRecord(<field>, …)`): an item reading the field
/// itself (`[len(b.inner.v)]`) is the same IR as the receiver and must still count.  A write
/// nested deeper (a comprehension's loop) is left as it is, which keeps its decline.
/// Each level is read through its `Span`: a spanned write is the same write, and missing it
/// would leave its receiver counted as a read, which declines the in-place build.
fn mask_receiver(v: &mut Value, receiver: &Value) {
    let Value::Insert(ops) = v.unspan_mut() else {
        return;
    };
    for op in ops.iter_mut() {
        let call = match op.unspan_mut() {
            Value::Set(_, inner) => inner.unspan_mut(),
            other => other,
        };
        if let Value::Call(_, args) = call
            && let Some(first) = args.first_mut()
            && first.unspan() == receiver.unspan()
        {
            *first = Value::Null;
        }
    }
}

/// `@FR-I-RangeFrom` — the refusal of a reversed open range over integers or characters, in
/// a loop (`for i in rev(a..)`) and as a cursor (`rev(a..) as iterator<…>`) alike.
const REV_OPEN_RANGE: &str =
    "rev(a..) has no start — give the range an end bound (`rev(a..b)` or `rev(a..=b)`)";

impl Parser {
    /// Does the operand just read go on into a part of itself (`.f`, `[i]`, `#attr`) or a
    /// cast, with or without a `?` or `!` in front of it?
    fn at_projection_step(&mut self) -> bool {
        let steps = |s: &mut Self| {
            [".", "[", "#", "as"]
                .iter()
                .any(|token| s.lexer.peek_token(token))
        };
        if steps(self) {
            return true;
        }
        if !(self.lexer.peek_token("?") || self.lexer.peek_token("!"))
            || crate::env_once!(std::env::var_os("LOFT_NO_DISCHARGED_STEP").is_some())
        {
            return false;
        }
        let at = self.lexer.link();
        while self.lexer.peek_token("?") || self.lexer.peek_token("!") {
            self.lexer.cont();
        }
        let answer = steps(self);
        self.lexer.revert(at);
        answer
    }

    /// An abandoned construction's work-refs, marked skip-free so nothing frees what it never
    /// built — on the SECOND pass only.  The marks go by NAME and the names persist from pass 1
    /// into pass 2, so a pass-1 mark lands on whatever pass 2 mints under that name: an update
    /// nested in an update's fields is reverted on pass 1 alone (pass 2 goes straight to the
    /// update), and its mark fell on the function's first literal temporary, which then leaked
    /// (loft#2371).  Where pass 2 reverts at the same site it marks for itself; the frees are
    /// computed from pass 2.
    pub(super) fn abandon_work_refs(&mut self, work: u16, work_p2: u16) {
        if self.first_pass {
            return;
        }
        self.vars.clean_work_refs(work);
        self.vars.clean_work_refs_p2(work_p2);
    }

    /// Does `name` name a TYPE — a collection former (`hash`, `vector`, …), a struct, an enum?
    /// `hash<Row[id]>()` is a type written where a value is, which has a refusal of its own; it
    /// is not a call given type arguments.
    pub(crate) fn names_a_type(&self, name: &str) -> bool {
        let d = self.data.def_nr(name);
        d != u32::MAX
            && matches!(
                self.data.def_type(d),
                DefType::Type | DefType::Struct | DefType::Enum | DefType::Vector
            )
    }

    /// `@FR-T-Syn` — what is said of the type `d`, whose name stands where a value is wanted,
    /// or `None` where `d` is no type.  Taken for `null`, it reached the program as a value
    /// nobody wrote (loft#3456).
    fn type_as_value(&self, d: u32, name: &str) -> Option<String> {
        let def = self.data.def(d);
        let cure = match def.def_type() {
            DefType::Struct => format!(" — `{name} {{ … }}` makes one"),
            DefType::Enum => match def.attributes().first() {
                Some(v) => format!(" — name one of its variants, as in `{name}.{}`", v.name),
                None => String::new(),
            },
            DefType::Type | DefType::Vector | DefType::TypeTemplate => String::new(),
            DefType::Interface => return Some(format!("`{name}` is an interface, not a value")),
            _ => return None,
        };
        Some(format!("`{name}` is a type, not a value{cure}"))
    }

    /// Has the program a free function `name` beside a set of several forms by that name, which the
    /// standard library has?
    fn own_beside_a_set(&self, name: &str) -> bool {
        self.data.has_overload_set(name) && self.called_def(u16::MAX, name) != u32::MAX
    }

    /// The refusal for a GENERIC function named where a value is wanted (`f = idf`), or
    /// `None` when `name` names no generic.  A template has a body only once a call has
    /// fixed its type variables, so there is no one function to bind; one call of it
    /// wrapped in a lambda is.  The cure is the `fn(…)` form, because naming a type inside
    /// the `|x|` shorthand is refused (@C62).
    pub(crate) fn generic_value_refusal(&self, name: &str) -> Option<String> {
        let g = self.called_def(u16::MAX, name);
        (g != u32::MAX && self.data.def_type(g) == DefType::Generic).then(|| {
            format!(
                "`{name}` is a generic function, and a generic is not a function VALUE — it has \
                 no single body until a call fixes its type variables. Wrap one call of it in a \
                 lambda that names the types: `fn(x: integer) -> integer {{ {name}(x) }}`"
            )
        })
    }

    /// loft#1008 — the receiver TYPES of every method registered under the bare name `name`.
    ///
    /// A method is stored as `t_<len><Type>_<name>`, so a bare name has no definition of its
    /// own and reads as "unknown" wherever a value is wanted. Answering the receivers lets the
    /// diagnostic say what the name IS rather than that it is missing, and there may be more
    /// than one — arg-type dispatch means `area` can be a method on three shapes at once.
    /// Sorted and de-duplicated, because a diagnostic whose wording depends on hash order is
    /// not a contract.
    pub(crate) fn method_receivers_named(&self, name: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for d in 0..self.data.definitions() {
            if let Some(key) = crate::data::Data::split_key(self.data.def(d).name())
                && key.kind == crate::data::KeyKind::Method
                && key.rest == name
            {
                // (A form of an overload set spells its other parameters behind a `#`.)
                out.push(
                    key.spelling
                        .split('#')
                        .next()
                        .unwrap_or_default()
                        .to_string(),
                );
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The user-facing argument types of a fn used as a
    /// first-class `fn` value.  Excludes the SYNTHETIC return buffer the fn-ref
    /// dispatch injects: `__work_ret` / `__retbuf` while still `__`-prefixed, AND
    /// the signature-time `__retbuf` after it's renamed to the returned
    /// local's name (the return type's deps still name that attr).  Without this
    /// a value-returning fn mis-types as `fn(integer, S) -> S` and can't be used
    /// as a `fn` value.
    /// The member of the overload set `set` a function VALUE names: the one whose visible
    /// parameter types and return type are the expected `fn(…) -> R` (the slot's type, the
    /// same push a short lambda reads, [`Self::lambda_hint`]).  With no member that fits, or
    /// more than one, or no expected function type at all, the name cannot stand for one
    /// function: `None`, and on the second pass it is refused, naming the definitions and
    /// the spelling that picks one.  The first pass never guesses — a guessed member would
    /// type the binding it lands in, and the second pass would read that type back as the
    /// expectation and pick the guess as if the author had.
    fn overload_as_value(&mut self, set: u32, name: &str) -> Option<u32> {
        let members = self.data.overload_routines(self.data.def(set).name());
        if members.is_empty() {
            return None;
        }
        let hint = self.lambda_hint();
        let fits: Vec<u32> = match hint.base() {
            Type::Function(args, ret, _, want_consts) => members
                .iter()
                .copied()
                .filter(|&m| {
                    // A part the expectation leaves open (`map`'s result, still being
                    // inferred, reads `unknown`) constrains nothing.
                    let fits = |have: &Type, want: &Type| {
                        want.base().is_unknown() || have.base().is_equal(want.base())
                    };
                    let have = self.fn_ref_arg_types(m);
                    self.data.def(m).returned_ref == want_consts.ret_ref()
                        && have.len() == args.len()
                        && have.iter().zip(args).all(|(h, a)| fits(h, a))
                        && fits(self.data.def(m).returned(), ret)
                })
                .collect(),
            _ => Vec::new(),
        };
        if fits.len() == 1 {
            return Some(fits[0]);
        }
        // `@FR-F-Default-Fit` — else the one that has the type by its defaults.
        if fits.is_empty() {
            let mut by_defaults = members
                .iter()
                .copied()
                .filter(|&m| self.fits_by_defaults(m).is_some());
            if let (Some(m), None) = (by_defaults.next(), by_defaults.next()) {
                return Some(m);
            }
        }
        if !self.first_pass {
            let sigs: Vec<String> = members
                .iter()
                .map(|&m| {
                    let args: Vec<String> = self
                        .fn_ref_arg_types(m)
                        .iter()
                        .map(|t| self.data.display_type_name(t))
                        .collect();
                    format!(
                        "{name}({}) -> {}",
                        args.join(", "),
                        self.data.display_type_name(self.data.def(m).returned())
                    )
                })
                .collect();
            let why = if matches!(hint.base(), Type::Function(..)) {
                format!(
                    "none of its definitions is the `{}` expected here",
                    self.data.display_type_name(&hint)
                )
            } else {
                "nothing here says which one is meant".to_string()
            };
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{name}` has {} definitions — {} — and {why}.  A function value names one: \
                 wrap the call you mean, `fn(x: …) -> … {{ {name}(x) }}`",
                members.len(),
                sigs.join(", ")
            );
        }
        None
    }

    /// @C112 — a local that carries a function's name hides the function from a bare mention.
    /// That is the rule (a binding position mints a local), but an author who passes the name
    /// where a function is expected meant the function.  When `arg` is such a local and a
    /// function of its name exists, the words that say so and name what reaches the function:
    /// a lambda around it and, for a standard-library function, its `std::` name.  Where the
    /// position takes no `|x| { … }` lambda (`lambda_ok` false: `par_fold`, `parallel_for`), the
    /// cure is to rename the local.  `None` for any other argument, so a caller appends this only where it
    /// explains the refusal.
    pub(crate) fn shadowed_function_hint(&self, arg: &Value, lambda_ok: bool) -> Option<String> {
        let Value::Var(v) = arg.unspan() else {
            return None;
        };
        let nm = self.vars.name(*v);
        let d_nr = self.called_def(u16::MAX, nm);
        if d_nr == u32::MAX || !matches!(self.data.def_type(d_nr), DefType::Function) {
            return None;
        }
        let line = self.vars.var_source(*v).0;
        if !lambda_ok {
            return Some(format!(
                "`{nm}` here is the local bound on line {line}, which hides the function `{nm}` — \
                 rename the local"
            ));
        }
        let params = (0..self.fn_ref_arg_types(d_nr).len())
            .map(|i| {
                ["x", "y", "z", "w"]
                    .get(i)
                    .map_or_else(|| format!("a{i}"), |s| (*s).to_string())
            })
            .collect::<Vec<_>>()
            .join(", ");
        let std = if self.data.def(d_nr).is_stdlib() {
            format!(", or name it `std::{nm}`")
        } else {
            String::new()
        };
        Some(format!(
            "`{nm}` here is the local bound on line {line}, which hides the function `{nm}` — \
             pass the function as `|{params}| {{ {nm}({params}) }}`{std}"
        ))
    }

    /// The refusal for a builtin's argument that must be a function: when the author passed a
    /// local that hides a function of its name (@C112), say so and how to reach the function;
    /// otherwise `plain`, the builtin's own wording.  `which` names the argument
    /// (`map: second argument`).
    pub(crate) fn refuse_function_argument(
        &mut self,
        which: &str,
        arg: Option<&Value>,
        lambda_ok: bool,
        plain: &str,
    ) {
        if let Some(hint) = arg.and_then(|a| self.shadowed_function_hint(a, lambda_ok)) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "{which} is not a function: {hint}"
            );
        } else {
            diagnostic!(self.lexer, Level::Error, "{plain}");
        }
    }

    pub(super) fn fn_ref_arg_types(&self, fn_d_nr: u32) -> Vec<Type> {
        self.fn_ref_visible_args(fn_d_nr)
            .into_iter()
            .map(|a| self.data.attr_type(fn_d_nr, a))
            .collect()
    }

    /// The `const` flags of [`Self::fn_ref_arg_types`]' parameters, in its order and under its
    /// filter: a function value says which parameters are read-only because its signature does
    /// (C124, formal/binding.md D-bind-45).
    pub(super) fn fn_ref_consts(&self, fn_d_nr: u32) -> crate::data::ConstParams {
        let def = self.data.def(fn_d_nr);
        crate::data::ConstParams::from_flags(
            self.fn_ref_visible_args(fn_d_nr)
                .into_iter()
                .map(|a| def.attributes()[a].value_const),
        )
        .with_ret_ref(def.returned_ref, def.returned_const)
    }

    pub(super) fn fn_ref_visible_args(&self, fn_d_nr: u32) -> Vec<usize> {
        let n_args = self.data.attributes(fn_d_nr);
        // The fn-ref TYPE is the VISIBLE parameters only.  Synthetic
        // return-buffers (struct/vector `__retbuf`, the text work-buffer) are
        // marked `hidden`, so excluding by `hidden` drops exactly them — and,
        // unlike the old "in the return deps" test, KEEPS a genuinely-returned
        // parameter (`fn f(s: text) -> text { s }` has `s` in its return deps
        // but `s` is a real, non-hidden arg).
        (0..n_args)
            .filter(|&a| {
                !self.data.def(fn_d_nr).attributes()[a].hidden
                    && !self.data.attr_label(fn_d_nr, a).starts_with("__")
            })
            .collect()
    }

    /// @PLN22 Phase 1 — true if `tp` denotes an enum, either directly
    /// (`Type::Enum`) or via a `Type::Reference` to an enum def.  Used to seed
    /// the expected-enum context for bare value-position variant resolution
    /// once variants are no longer globally keyed.
    ///
    /// loft#1065 — read through `base()`: a NULLABLE enum target is an enum context too.
    /// Without the peel, `s: Shape? = Shape::Circle { r: 7 }` never resolved the variant
    /// against `Shape`, so the local was retyped to `Circle` and the declaration refused
    /// itself ("cannot change type from Shape? to Circle") — while the same literal in a
    /// bare `Shape` slot beside it was accepted. Whether the slot may be ABSENT says
    /// nothing about which variants it can hold.
    /// The enum a type names (through a link), for asking whether two types are the SAME
    /// enum context; `None` for a type that is no enum.
    pub(crate) fn enum_def_of(&self, tp: &Type) -> Option<u32> {
        match tp.peel_link() {
            Type::Enum(d_nr, _, _) => Some(*d_nr),
            Type::Reference(d_nr, _) if self.data.def_type(*d_nr) == DefType::Enum => Some(*d_nr),
            _ => None,
        }
    }

    pub(crate) fn enum_context(&self, tp: &Type) -> bool {
        match tp.peel_link() {
            Type::Enum(_, _, _) => true,
            Type::Reference(d_nr, _) => self.data.def_type(*d_nr) == DefType::Enum,
            _ => false,
        }
    }

    /// #511 / @PLN93 — the five collection kinds a closure captures by shared DbRef.
    /// A captured collection is stored in the closure record as a `Reference` DbRef, so
    /// the body must recover its real (collection) type from `capture_context` to keep
    /// `h[key]` / iteration typed correctly.
    /// `@FR-L-Null` — does this value view a collection ELEMENT SLOT that may be absent?
    ///
    /// A `for e in v` loop variable is a sub-reference INTO `v`'s element slot rather than
    /// a handle of its own, so absence lives in the four-byte word at that slot and not in
    /// a store-pointer sentinel.  The question has to follow the dep CHAIN rather than read
    /// the first link, because a use-site type deps on the variable itself and only the
    /// declaration deps on the collection.
    ///
    /// The reached collection's ELEMENT must be nullable, and that half is what makes this
    /// a slot question instead of a borrow question.  An inline absent slot exists only
    /// where an element is allowed to be absent: a value viewing a DENSE `vector<t>` is
    /// necessarily a whole handle, and its absence is the store sentinel.  Asked without
    /// it, a plain local bound from a view-returning call — `b = head(v)`, whose deps name
    /// the caller's vector because that is what the return borrows — took the slot test,
    /// read a discriminant through a null handle, and answered PRESENT for the value the
    /// callee had just said was absent (loft#1421).
    ///
    /// Bounded, because a self-dep (`e` depending on `e`) is exactly the shape that makes
    /// the walk necessary and would otherwise make it loop.
    /// Does local `v` (of type `tp`) hold a nullable struct-enum SLOT, so that absence is the
    /// tag word at its offset 0 and not a null handle?  A loop variable over a `vector<E?>`
    /// ([`Self::views_a_nullable_element_slot`]), a `&` link (`r = &h.e`, `r = &v[i]`) and a
    /// `&E?` parameter each hold the slot's record (`@FR-B-Ref-Uniform`: a link reads as its
    /// source does).  The word test is right for a whole handle too — a present struct-enum
    /// record's tag is never 0 — so a link that names a plain local needs no separate answer.
    pub(crate) fn var_holds_enum_slot(&self, v: u16, tp: &Type) -> bool {
        self.views_a_nullable_element_slot(tp)
            || (v < self.vars.count()
                && (self.vars.is_amp_link(v)
                    || (self.vars.is_argument(v)
                        && matches!(self.vars.tp(v).base(), Type::RefVar(_))))
                && !crate::env_once!(std::env::var_os("LOFT_NO_LINK_ENUM_SLOT").is_some()))
    }

    pub(crate) fn views_a_nullable_element_slot(&self, tp: &Type) -> bool {
        let mut deps: Vec<u16> = tp.depend();
        let mut seen: Vec<u16> = Vec::new();
        for _ in 0..3 {
            let mut next: Vec<u16> = Vec::new();
            for d in deps {
                if d >= self.vars.count() || seen.contains(&d) {
                    continue;
                }
                seen.push(d);
                let dt = self.vars.tp(d);
                if Self::is_collection_type(dt.base()) {
                    // The walk stops at the FIRST collection: that is the one this value
                    // would be a slot of, and a dense one settles the question.
                    return matches!(dt.base(), Type::Vector(elm, _) if matches!(**elm, Type::Optional(_)));
                }
                next.extend(dt.depend());
            }
            if next.is_empty() {
                return false;
            }
            deps = next;
        }
        false
    }

    /// `@FR-L-Null` — the `(base, field)` an INLINE struct-enum slot read addresses, when
    /// `v` is such a read.
    ///
    /// A struct-enum FIELD stores a four-byte record pointer, and `0` is how absence is
    /// spelled there. `OpGetField` on it answers a sub-REFERENCE rather than that word, so
    /// a caller that needs to ask "is this slot empty" has to re-address the word itself.
    pub(crate) fn inline_slot_word(&self, v: &Value) -> Option<(Value, Value)> {
        let Value::Call(d, args) = v.unspan() else {
            return None;
        };
        if self.data.def(*d).name() != "OpGetField" || args.len() < 2 {
            return None;
        }
        Some((args[0].clone(), args[1].clone()))
    }

    /// Is this IR node the value a source-level `null` becomes?
    ///
    /// Two spellings reach a store site: the bare `Value::Null` the parser starts with, and
    /// the typed sentinel `convert` rewrites it into once it knows the target type — for a
    /// heap target that is `OpNullRefSentinel()`.  A site that must recognise "the author
    /// wrote `null` here" has to accept both, because which one arrives depends on whether
    /// the target's type was resolved before the value was.
    pub(crate) fn is_null_source(&self, val: &Value) -> bool {
        match val.unspan() {
            Value::Null => true,
            Value::Call(d, args) => {
                args.is_empty() && self.data.def(*d).name() == "OpNullRefSentinel"
            }
            _ => false,
        }
    }

    pub(crate) fn is_collection_type(tp: &Type) -> bool {
        // One home: `vectors::is_collection` (formal/IMPLEMENTATIONS.md #4).
        crate::parser::vectors::is_collection(tp)
    }

    /// `@FR-B-Scope` — a local bound by a statement inside a block ends at that block's `}`,
    /// as in Rust: a read of it from outside the block is refused.  The block path of the
    /// statement that last bound it is recorded at every binding position; a bind from outside
    /// that path starts a new binding there (`w = 3` after the block is legal and makes `w`
    /// the outer block's).  A loop variable is bound by its `for` header into the loop's body
    /// (`parse_block` records that path), so it too is gone after the loop.  Parameters are
    /// bound for the whole function and are not tracked; nor are the compiler's own locals.  The question is
    /// asked of the VARIABLE's name, not the spelling: a text parameter written in a block
    /// is promoted to a `__tp_<name>` copy the spelling then resolves to, and that copy is
    /// still the parameter.
    ///
    /// The ONE home for the question, asked from every site that RESOLVES a name to a local.
    /// The bare-name read below is one; the two indirect-call sites are the others, because
    /// `f(1)` on a fn-ref local resolves `f` itself instead of going through that read
    /// (loft#1679: a fn-ref loop variable called after the loop was the one spelling the
    /// refusal missed, and it answered the exhausted sentinel as `null` instead).
    pub(crate) fn check_block_scope(&mut self, var: u16, name: &str, name_pos: &Position) {
        let own = self.vars.label(var);
        if self.vars.is_argument(var) || own.starts_with("__") {
            return;
        }
        let key = (self.first_pass, self.context, var);
        let visible = self
            .bound_in_block
            .get(&key)
            .is_none_or(|(b, _)| self.block_open(*b));
        if self.at_binding_name() {
            if !visible || !self.bound_in_block.contains_key(&key) {
                self.record_binding(var);
            }
            return;
        }
        if !visible && !self.first_pass {
            self.report_out_of_scope(name, name_pos);
        }
    }

    /// Forget where the locals of the functions from `first` on were bound, as those go.
    pub(crate) fn forget_blocks_from(&mut self, first: u32) {
        self.bound_in_block.retain(|&(_, d, _), _| d < first);
    }

    /// `local-out-of-scope` — `name` is read where the binding it names has ended.
    fn report_out_of_scope(&mut self, name: &str, name_pos: &Position) {
        diagnostic_at!(
            self.lexer,
            name_pos,
            Level::Error,
            code = "local-out-of-scope",
            "`{name}` was bound inside a block that has ended, so it does not exist here — \
             bind it before the block, or give the block a value: \
             `{name} = if … {{ … }} else {{ … }}`"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("bind `{name}` before the block and assign it inside"),
            condition: Some(
                "if every path should leave a value behind; the binding before the block \
                 is the value on a path that assigns nothing"
                    .to_string(),
            ),
            edit: None,
            concept: "`if` as an expression",
            concept_ref: "@F27",
        });
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("make the block's value `{name}`: `{name} = if … {{ … }} else {{ … }}`"),
            condition: Some(
                "if each arm computes the value, so the `if` itself can answer it".to_string(),
            ),
            edit: None,
            concept: "`if` as an expression",
            concept_ref: "@F27",
        });
    }

    /// `@FR-B-Scope` — does the statement being parsed start the binding of `var`?
    pub(crate) fn starts_binding(&self, var: u16) -> bool {
        self.binding_starts
            .iter()
            .any(|(c, v, _)| (*c, *v) == (self.context, var))
    }

    /// `@FR-B-Scope` — a binding starts when the statement that binds it COMPLETES, so a
    /// read of the variable on that statement's right-hand side reads nothing: on its first
    /// binding no value was ever written, and after its block ended the old one is gone.
    /// `p = P { a: 1, z: p.a }` is refused; `p = P { a: 2, z: p.a }` over an existing `p`
    /// reads the old value and stays legal.
    fn check_read_in_own_binding(&mut self, var: u16, name: &str, name_pos: &Position) {
        if self.first_pass || self.at_binding_name() {
            return;
        }
        let Some(&(_, _, after_end)) = self
            .binding_starts
            .iter()
            .find(|(c, v, _)| (*c, *v) == (self.context, var))
        else {
            return;
        };
        if after_end {
            self.report_out_of_scope(name, name_pos);
            return;
        }
        diagnostic_at!(
            self.lexer,
            name_pos,
            Level::Error,
            code = "read-in-own-binding",
            "`{name}` is read in the statement that binds it, before it holds a value — \
             compute the value from other variables, or bind `{name}` first and change it after"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("compute the value without reading `{name}`"),
            condition: Some(
                "if the part that reads it can be written from the values it was built from"
                    .to_string(),
            ),
            edit: None,
            concept: "declarations",
            concept_ref: "@F16",
        });
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("bind `{name}` first, then assign the part that reads it"),
            condition: Some("if the value refers to another part of itself".to_string()),
            edit: None,
            concept: "declarations",
            concept_ref: "@F16",
        });
    }

    /// `@FR-B-Scope` — has the binding `var` last received ended?  True when the statement
    /// that bound it sits in a block this point is no longer inside.  Parameters and the
    /// compiler's own locals are bound for the whole function.
    pub(crate) fn binding_ended(&self, var: u16) -> bool {
        self.binding_ended_in(&self.vars, self.context, var)
    }

    /// [`Self::binding_ended`] asked of another function's table — the enclosing function's,
    /// where a lambda is about to be parsed and `self.vars` is already the lambda's own.
    pub(crate) fn binding_ended_in(
        &self,
        vars: &crate::variables::Function,
        context: u32,
        var: u16,
    ) -> bool {
        if vars.is_argument(var) || vars.label(var).starts_with("__") {
            return false;
        }
        self.bound_in_block
            .get(&(self.first_pass, context, var))
            .is_some_and(|(b, _)| !self.block_open(*b))
    }

    /// Is the block with ordinal `b` (`None` = the function's own scope) still open here?
    fn block_open(&self, b: Option<u32>) -> bool {
        b.is_none_or(|b| self.block_path.contains(&b))
    }

    /// `@FR-B-Scope` — `var` is bound HERE: the open blocks and the loop, on this pass.
    pub(crate) fn record_binding(&mut self, var: u16) {
        let at = (
            self.block_path.last().copied(),
            self.vars.current_loop_ord(),
        );
        self.bound_in_block
            .insert((self.first_pass, self.context, var), at);
    }

    /// The loop ordinal `var`'s binding was last recorded in, on this pass.
    pub(crate) fn binding_loop(&self, var: u16) -> Option<u16> {
        self.bound_in_block
            .get(&(self.first_pass, self.context, var))
            .and_then(|(_, l)| *l)
    }

    /// The spelling `old` is bound under, and the position-named variable a bind after its
    /// block ended takes here ([`Self::rebind_after_block`]).
    fn rebind_names(&self, old: u16) -> (String, String) {
        let bound = self.vars.name(old).to_string();
        let name = bound.split('#').next().unwrap_or(&bound).to_string();
        // Digits only, like a loop's `name#N`, so every reader that strips `#<digits>` to
        // recover the spelling (diagnostics, the never-read lint) treats it the same; the
        // position is far above any loop counter a name reaches.
        let pos = self.lexer.pos();
        let own = format!(
            "{name}#{}",
            u64::from(pos.line) * 100_000 + u64::from(pos.pos.min(99_999))
        );
        (name, own)
    }

    /// `@FR-B-Scope` — a bind after `old`'s block ended, at the KNOWN type `tp`, that starts a
    /// new binding although no type refusal forces it.  Pass 1 splits where it cannot type the
    /// ended binding yet: bound onto the ended variable, the new binding's type became the
    /// ended binding's, and pass 2's first bind of the ended binding then met it as a type
    /// change (`if c { b = later_r(); return b.a } b = earlier_v();`).  Pass 2 splits wherever
    /// pass 1 did, so the split is the statement's on both passes.
    ///
    /// Where a closure captured the ended binding, a new variable at any type (loft#3017): the
    /// closure holds that variable's value, its cell or its store, and none of the new binding's.
    /// So too where the ended binding held a closure, whose record has one name (`@FR-L-CapOnce`).
    pub(crate) fn rebind_split_unforced(&self, old: u16, tp: &Type) -> bool {
        if self.took_part_in_a_closure(old) {
            return true;
        }
        if tp.is_unknown() || self.vars.is_argument(old) {
            return false;
        }
        if self.first_pass {
            return self.vars.tp(old).is_unknown();
        }
        self.vars.var(crate::variables::VarName::new(
            &self.rebind_names(old).1,
            self.vars.name_kind(old),
        )) != u16::MAX
    }

    /// The type a binding of its own starts with where its value is a `tp`: that type, and none for
    /// a `&` to anything but a record, a link whose own type its bind makes.
    pub(crate) fn type_before_link(link: bool, tp: &Type) -> Type {
        match tp.base() {
            _ if !link => tp.clone(),
            Type::Reference(..) | Type::Enum(_, true, _) => tp.clone(),
            _ => Type::Unknown(0),
        }
    }

    /// `@FR-B-Scope` — is a bind after the binding `v` has ended, a `&` one where `link` says so, a
    /// variable of its own by how the two are spelled?  Being a link is of the binding
    /// (`@FR-B-Ref-Alias`), and so is being `const`: where either is one, the later bind takes
    /// nothing over (loft#3693, loft#3694).  Two links to a text stay one variable, which keeps
    /// the kind of place it names across the arms of an `if` (`@FR-B-Ref-Repoint`); `tp` is the
    /// type of the later bind.  `LOFT_NO_LINK_SPLIT=1` keeps the one variable always.
    pub(crate) fn spelled_apart(&self, v: u16, link: bool, tp: &Type) -> bool {
        let is_text = |t: &Type| matches!(t.peel_link(), Type::Text(_));
        let texts = is_text(tp) && is_text(self.vars.tp(v));
        !crate::keys::env_set("LOFT_NO_LINK_SPLIT")
            && self
                .bound_as
                .get(&(self.context, v))
                .is_some_and(|(linked, constant)| *constant || *linked != link || link && !texts)
    }

    /// Did a closure capture binding `v`, or did `v` hold one?  Asked on pass 1; pass 2 finds the
    /// split at its statement.
    fn took_part_in_a_closure(&self, v: u16) -> bool {
        self.first_pass
            && crate::keys::rebound_names()
            && (self.captured_vars.contains(&(self.context, v))
                || matches!(self.vars.tp(v).base(), Type::Function(..)))
    }

    /// The variables of this body the lambda just parsed captured, for
    /// [`Self::rebind_split_unforced`].
    pub(crate) fn note_captured_vars(&mut self, captured: &[(String, Type)]) {
        if !self.first_pass {
            return;
        }
        for (name, _) in captured {
            let v = self.vars.var(crate::variables::VarName::written(name));
            if v != u16::MAX {
                self.captured_vars.insert((self.context, v));
            }
        }
    }

    /// Pass 1, before a lambda is entered: each name the lambda may capture whose binding took over
    /// the variable of an ended one gets a variable apart (loft#3017).  The bind could not know that
    /// a closure would follow; pass 2 finds the split at its statement.
    pub(crate) fn split_rebound_names(&mut self) {
        if !self.first_pass || self.rebound_at.is_empty() || !crate::keys::rebound_names() {
            return;
        }
        let mut rebound: Vec<(u16, (u32, u32))> = self
            .rebound_at
            .iter()
            .filter(|((c, _), _)| *c == self.context)
            .map(|((_, v), at)| (*v, *at))
            .collect();
        rebound.sort_unstable();
        for (old, (line, pos)) in rebound {
            let name = self.vars.written_name(old).to_string();
            let kind = self.vars.name_kind(old);
            if self.vars.var(crate::variables::VarName::new(&name, kind)) != old
                || self.binding_ended(old)
            {
                continue;
            }
            let own = format!(
                "{name}#{}",
                u64::from(line) * 100_000 + u64::from(pos.min(99_999))
            );
            let tp = self.vars.tp(old).clone();
            let v = self.vars.add_variable(
                crate::variables::VarName::new(&own, kind),
                &tp,
                &mut self.lexer,
            );
            if v == u16::MAX {
                continue;
            }
            self.rebound_at.remove(&(self.context, old));
            self.vars
                .set_name(crate::variables::VarName::new(&name, kind), v);
            self.split_at
                .insert((self.context, line, pos, name.clone()), v);
            self.first_bind_at.insert((self.context, v), (line, pos));
            let bound = self.bound_in_block.get(&(true, self.context, old)).copied();
            if let Some(at) = bound {
                self.bound_in_block.insert((true, self.context, v), at);
            }
            // The spelling is the ended binding's again where the block that bound it closes.
            let depth = bound
                .and_then(|(b, _)| b)
                .and_then(|b| self.block_path.iter().position(|&p| p == b));
            let frames = self.block_rebinds.len();
            let frame = depth.map_or(0, |d| {
                (d + 1 + frames).saturating_sub(self.block_path.len())
            });
            if let Some(frame) = self
                .block_rebinds
                .get_mut(frame.min(frames.saturating_sub(1)))
            {
                frame.push((name, old));
            }
        }
    }

    /// Pass 2, before a statement's target is read: the variable pass 1 split its bind off to takes
    /// the spelling now.  Read first, the target was the ended binding's place — its cell where a
    /// closure writes it — and the new binding's value went there (loft#3017).
    pub(crate) fn repoint_split_bind(&mut self) {
        let crate::lexer::LexItem::Identifier(name) = &self.lexer.peek().has else {
            return;
        };
        let name = name.clone();
        let (line, pos) = self.assign_at;
        let Some(&v) = self.split_at.get(&(self.context, line, pos, name.clone())) else {
            return;
        };
        let old = self.vars.var(crate::variables::VarName::written(&name));
        if self.first_pass || old == v || old == u16::MAX {
            return;
        }
        self.vars.set_name(
            crate::variables::VarName::new(&name, self.vars.name_kind(old)),
            v,
        );
        if let Some(frame) = self.block_rebinds.last_mut() {
            frame.push((name, old));
        }
    }

    /// Did pass 1 split the bind of the statement at `start` off to variable `v`?
    pub(crate) fn split_off_at(&self, start: &Position, v: u16) -> bool {
        !self.first_pass
            && self.split_at.iter().any(|((context, line, pos, _), nr)| {
                *nr == v && (*context, *line, *pos) == (self.context, start.line, start.pos)
            })
    }

    /// Pass 1, where `lambda` ends: the name of its own each captured variable has.
    pub(crate) fn note_captured_own(&mut self, lambda: u32) {
        if !self.first_pass {
            return;
        }
        for (name, _) in &self.captured_names {
            if let Some(own) = self.capture_own.get(name) {
                self.captured_own
                    .insert((lambda, name.clone()), own.clone());
            }
        }
    }

    /// The name of its own the variable has that `lambda` captures as `spelled`, `None` where that
    /// is the spelling.  An instance of a template's lambda captures what the template's does.
    pub(crate) fn captured_own_name(&self, lambda: u32, spelled: &str) -> Option<&String> {
        let mut at = lambda;
        while (at as usize) < self.data.definitions.len() {
            if let Some(own) = self.captured_own.get(&(at, spelled.to_string())) {
                return Some(own);
            }
            at = self.data.def(at).instance_of;
        }
        None
    }

    /// The spelling under which `lambda` would capture the variable whose own name is `variable`,
    /// `None` where that spelling is another variable's in it.
    pub(crate) fn captured_as<'n>(&self, lambda: u32, variable: &'n str) -> Option<&'n str> {
        let spelled = variable.split('#').next().unwrap_or(variable);
        let captured = self.captured_own_name(lambda, spelled);
        (captured.map_or(spelled, String::as_str) == variable).then_some(spelled)
    }

    /// The variable of the body being parsed that `lambda` captures as `spelled`.
    pub(crate) fn captured_variable(&self, lambda: u32, spelled: &str) -> u16 {
        let own = self.captured_own_name(lambda, spelled);
        self.vars
            .var_by_own_name(own.map_or(spelled, String::as_str))
    }

    /// The slot of record `rec` in which `lambda` captures the variable whose own name is
    /// `variable`, `usize::MAX` where it captures none.
    pub(crate) fn variable_attr(&self, lambda: u32, rec: u32, variable: &str) -> usize {
        self.captured_as(lambda, variable)
            .map_or(usize::MAX, |spelled| {
                self.capture_attr(lambda, rec, spelled)
            })
    }

    /// `@FR-B-Scope`, loft#2913 — the per-loop twin of [`Self::rebind_split_unforced`]: a
    /// body local bound again in ANOTHER loop, at a known type, after the binding it ended
    /// was left untyped by pass 1.  Pass 1 splits it; pass 2 needs no answer of its own,
    /// because `start_loop` re-points the spelling at the binding pass 1 gave each loop
    /// (loft#1145), so the name already resolves to the split.  The caller asks it only of a
    /// known value type.
    pub(crate) fn loop_split_unforced(&self, old: u16) -> bool {
        self.took_part_in_a_closure(old)
            || self.first_pass && !self.vars.is_argument(old) && self.vars.tp(old).is_unknown()
    }

    /// `body_local_binding` for the ended binding `old` (loft#1145): this loop's own binding of the
    /// name, at type `tp`, bound here.
    pub(crate) fn loop_rebind(&mut self, old: u16, tp: &Type) -> u16 {
        // The SOURCE spelling, not the bound one.  A variable already split once is
        // named `e#b1`, and registering the next split under that would key the third
        // loop by a name no `names` lookup ever asks for — measured: two loops worked
        // and the third re-typed the second's binding.  `#` cannot occur in a loft
        // identifier, so the prefix before `#b` is exactly what the program wrote.
        self.rebound_at.remove(&(self.context, old));
        let bound = self.vars.name(old).to_string();
        let name = bound.split("#b").next().unwrap_or(&bound).to_string();
        let v = self.vars.body_local_binding(
            crate::variables::VarName::new(&name, self.vars.name_kind(old)),
            old,
            tp,
            &mut self.lexer,
        );
        // Bound HERE, in this loop's body (`@FR-B-Scope`): without the record the new
        // binding never ended, and a later loop could not take the spelling for its
        // variable ("shadows a local still in scope").
        self.record_binding(v);
        // The store's target from here on, so it is the one this `=` defines.  The write
        // below marks the name's FIRST resolution, which is the ended binding: a split
        // first met on pass 2 — two loops whose values differ only in absence, which pass
        // 1 cannot see yet — left the new binding undefined, and every read of it was
        // "Unknown variable 'l#b1'".
        if !self.first_pass {
            self.vars.defined(v);
        }
        v
    }

    /// `@FR-B-Scope`, loft#1700 — a bind after the block that bound `old`'s name has ended
    /// starts a NEW binding, and where it has another type it gets a variable of its own, as
    /// a `for` loop's and a pattern's do; the spelling names it until the enclosing block
    /// ends.  Bound onto the ended variable, the one-type-per-variable check refused
    /// `if c { w = 1 } w = "x"` as a type change.
    ///
    /// Where that refusal would fire (the caller asks `retype_would_be_refused`), as
    /// loft#1145's per-loop rebind does, and where the new bind VIEWS another base than the
    /// ended one (`Function::rebind_views_another_base`, loft#2627): a dep list is part of a
    /// binding's type, and one variable kept only the last bind's, so the earlier binding read
    /// as a view of the later one's base and was released on that base's schedule.  Named by the
    /// statement's POSITION (reported as `w`), not by a counter: pass 1 may not know
    /// the new type yet and skip the split pass 2 makes, and a position names the same
    /// statement on both passes whichever of them splits (`w#300010`, line 3 column 10).
    pub(crate) fn rebind_after_block(&mut self, old: u16, tp: &Type) -> u16 {
        let (name, own) = self.rebind_names(old);
        // `Rewritten` is the literal's built-in-place signal, not a type a variable holds.
        let v = self.vars.add_variable(
            crate::variables::VarName::new(&own, self.vars.name_kind(old)),
            &tp.unrewritten(),
            &mut self.lexer,
        );
        if v != u16::MAX {
            // Assigned by the statement that split it; the caller's own mark went to `old`.  On
            // pass 2 only, as a body local's: pass 2 inherits the mark, and a cell is made where
            // its variable holds nothing yet.
            if !self.first_pass {
                self.vars.defined(v);
            }
            self.vars.set_name(
                crate::variables::VarName::new(&name, self.vars.name_kind(old)),
                v,
            );
            if self.first_pass {
                let (line, pos) = self.assign_at;
                self.split_at
                    .insert((self.context, line, pos, name.clone()), v);
            }
            if let Some(frame) = self.block_rebinds.last_mut() {
                frame.push((name, old));
            }
            self.record_binding(v);
        }
        v
    }

    pub(crate) fn parse_var(
        &mut self,
        code: &mut Value,
        name: &str,
        parent_tp: &mut Type,
        name_pos: &Position,
    ) -> Type {
        let t = self.parse_var_inner(code, name, parent_tp, name_pos);
        if let Value::Var(v) = code
            && self
                .capture_aliases
                .iter()
                .any(|(n, a, _)| n == name && a == v)
        {
            self.alias_spelled.push((*v, name.to_string()));
        }
        // An element of a template's `vector<T?>` a callback was handed reads as its `T?`.
        if let Value::Var(v) = code
            && let Some((read, tp)) = self.element_value(Value::Var(*v), &t)
        {
            *code = read;
            return tp;
        }
        // C18 step 3 — a linked local of a type on a size cycle lives in a head node.
        if !self.first_pass
            && let Value::Var(v) = code
            && self.vars.head_cell(*v) != u32::MAX
        {
            let v = *v;
            return self.head_cell_read(code, v);
        }
        // A local whose latest pass-1 bind had no type yet reads as untyped there, as a fresh
        // local bound from that call would (`Function::pass1_untyped_bind`).
        if self.first_pass
            && let Value::Var(v) = code
            && self.vars.is_pass1_untyped_bind(*v)
        {
            return Type::Unknown(0);
        }
        t
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn parse_var_inner(
        &mut self,
        code: &mut Value,
        name: &str,
        parent_tp: &mut Type,
        name_pos: &Position,
    ) -> Type {
        // '$' refers to the current record in struct field default expressions
        // …and in a generic struct's own declaration (@PLN165), where a field read defers to
        // each instance (`Parser::TV_FIELD`, bound by `bind_instance_code`).
        // Inside the function a `$`-reading default was lowered into, `$` is that function's
        // first parameter (`dollar_record`), which IS `Var(0)` there too.
        // A lambda in that function captures the parameter, as it does any other.
        let in_lambda = name == "$" && self.in_lambda_body();
        if in_lambda && self.init_field_tracking {
            self.init_reads_record = true;
            // (Read in place, a lambda has no record to take a field's type from.)
            self.default_reads_later = true;
        }
        if in_lambda && let Some(record) = self.dollar_record {
            let tp = self.parse_var_inner(code, Self::RECORD_PARAM, parent_tp, name_pos);
            if self.init_field_tracking {
                self.init_dollar_uses += 1;
                self.init_captured_record = Some(code.clone());
            }
            // (Taken as its enum, a generic enum's variant is still the variant `$` names.)
            return match tp.base() {
                Type::Enum(_, true, deps) => Type::Reference(record, deps.clone()),
                _ => tp,
            };
        }
        if name == "$"
            && let Some(record) = self.dollar_record
        {
            if self.init_field_tracking {
                self.init_reads_record = true;
                self.init_dollar_uses += 1;
            }
            *code = Value::Var(0);
            return Type::Reference(record, crate::data::Deps::none());
        }
        if name == "$"
            && matches!(
                self.data.def_type(self.context),
                DefType::Struct | DefType::TypeTemplate
            )
        {
            // Noted HERE rather than at the field it selects: a `$.x` naming a field
            // declared later in the struct does not resolve in pass 1, and a default that
            // reads the record must be recognised as one in BOTH passes.
            if self.init_field_tracking {
                self.init_reads_record = true;
                self.init_dollar_uses += 1;
            }
            *code = Value::Var(0);
            return Type::Reference(self.context, crate::data::Deps::none());
        }
        let mut source = u16::MAX;
        // Where the NAME of a call stands: `name_pos` for a bare `f(…)`, the token after `::`
        // for a qualified `lib::f(…)` — the occurrence a hover or a rename resolves, and where
        // a diagnostic about the call points (@PLN183: hovering `dbl` in `demo::dbl(2)` found
        // nothing, the recorded span covering `dem` instead).
        let mut call_pos = *name_pos;
        let qualified = self.lexer.has_token("::");
        // `lib::Enum::Variant`: the enum a library qualifier names, when a second `::` follows.
        let mut lib_enum = u32::MAX;
        let mut nm = if qualified {
            source = self.data.get_source(name);
            // A package qualifying a call with its OWN name means "in this file".
            // `use_names` never holds the main file, so the lookup above misses and
            // the code below would report "Unknown library" for the library being
            // read right now.  Resolving to the current source is what the author wrote
            // (`@FR-F-Surface`: such a qualifier means "in this file"): those definitions
            // are already parsed.
            if source == u16::MAX && self.own_lib.as_deref() == Some(name) {
                source = self.data.source;
            }
            self.note_qualifier(name, source, name_pos);
            if let Some((id, id_pos)) = self.lexer.has_identifier_pos() {
                call_pos = id_pos;
                // `@FR-F-Surface` — `lib::name` reaches only what `use lib::*` would.
                if source != u16::MAX
                    && source != self.data.source
                    && let Some(msg) =
                        self.data
                            .qualified_refusal(source, name, &id, &self.lexer.pos().file)
                {
                    diagnostic!(self.lexer, Level::Error, "{msg}");
                }
                id
            } else {
                diagnostic!(self.lexer, Level::Error, "Expecting identifier after ::");
                name.to_string()
            }
        } else {
            name.to_string()
        };
        // `lib::Enum::Variant` reaches what `Enum::Variant` does after `use lib::*`
        // (`@FR-F-Surface`: a library's surface by either spelling, loft#2863).  The enum's own
        // reach was asked above; its variants are part of it.
        if source != u16::MAX && self.lexer.peek_token("::") {
            let e = self.data.source_nr(source, &nm);
            let is_enum = e != u32::MAX
                && (self.data.def_type(e) == DefType::Enum
                    || self.data.def_type(e) == DefType::TypeTemplate);
            if is_enum {
                self.lexer.has_token("::");
                if let Some((variant, variant_pos)) = self.lexer.has_identifier_pos() {
                    call_pos = variant_pos;
                    lib_enum = e;
                    nm = variant;
                } else {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Expecting a variant of {nm} after ::"
                    );
                }
            }
        }
        // @PLN22 Phase 1 — for a qualified `Enum::Variant` (the qualifier is a
        // local enum, not a library), the variant is resolved WITHIN that enum
        // via the variant_of chokepoint inside parse_constant_value, so it keeps
        // working once variants are no longer globally keyed (step 4).
        let qualifier_enum = if lib_enum != u32::MAX {
            lib_enum
        } else if qualified && source == u16::MAX {
            let q = self.data.def_nr(name);
            // A GENERIC enum's template qualifies its variants too (`Tree.Leaf`): the instance
            // the variant belongs to comes from the target, in `parse_constant_value`
            // (loft-lang/plans#202 P8).  Asked only of a plain enum, the spelling fell through
            // to a value of no type ("Unknown type null").
            let is_enum = q != u32::MAX
                && (self.data.def_type(q) == DefType::Enum
                    || (self.data.def_type(q) == DefType::TypeTemplate
                        && self.data.variant_of(q, &nm) != u32::MAX));
            if is_enum { q } else { u32::MAX }
        } else {
            u32::MAX
        };
        // Tier-0 auto-`use`: a qualified `name::…` whose lowercase `name` is
        // neither a loaded library (`source` == MAX) nor a known definition is
        // an unknown library.  After the use-region's pre-scan, any *available*
        // library would already be loaded, so this is the genuine "no such
        // library" case — report it directly instead of the downstream "Unknown
        // function" (reported once types are known, in the second pass).
        if qualified
            && source == u16::MAX
            && !self.first_pass
            && self.data.def_nr(name) == u32::MAX
            && name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        {
            // loft#1043 — before calling it unknown, ask whether it is one of THIS
            // package's own modules.  `use self::<m>;` registers the module under
            // `<pkg>::<m>` and deliberately does NOT take the flat `<m>::` qualifier
            // slot: that slot is shared by the whole dependency graph, and not
            // sharing it is the whole point of the `self::` spelling (loft#976).  So
            // the module is bound and reachable BARE, and only the qualifier is
            // missing — which "Unknown library" states as the opposite, sending the
            // reader to look for a file that is right there.
            let own_module = self
                .own_package_name()
                .filter(|pkg| self.data.use_exists(&format!("{pkg}::{name}")));
            if let Some(pkg) = own_module {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`{name}` is this package's own module, bound by `use self::{name};` — it has no `{name}::` qualifier.\n  The short qualifier is ONE slot shared by every package in the graph, and staying out of it is what `use self::` is for — so it is withheld on purpose, not missing.\n  fix: drop the qualifier (`use self::{name};` already imports its names bare), or bind one with `use self::{name} as <alias>;` and write `<alias>::`.\n  note: an alias DOES take the shared slot, so choose a name no other package would — `{pkg}_{name}` rather than `{name}`."
                );
            } else {
                self.unknown_library(name);
            }
            // Consume a trailing call so the parser does not also choke on the
            // arguments and emit a second, less-helpful error.
            if self.lexer.has_token("(") && !self.lexer.has_token(")") {
                loop {
                    let mut arg = Value::Null;
                    self.expression(&mut arg);
                    if !self.lexer.has_token(",") {
                        self.lexer.has_token(")");
                        break;
                    }
                }
            }
            // Reported: `Never`, as an unknown function's call is, so the expression around it
            // adds no error of its own.
            return self.reported_call(code);
        }
        // vector<T>.parse(text) — parse a JSON array into a vector of T.
        if nm == "vector" && self.lexer.has_token("<") {
            if let Some(elem_name) = self.lexer.has_identifier() {
                let elem_d_nr = self.data.def_nr(&elem_name);
                self.lexer.token(">");
                if self.lexer.has_token(".") && self.lexer.has_keyword("parse") {
                    if elem_d_nr != u32::MAX {
                        return self.parse_vector_parse(elem_d_nr, code);
                    }
                    if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Unknown type '{elem_name}' in vector<{elem_name}>.parse()"
                        );
                    }
                    return Type::Unknown(0);
                }
            }
            // Not a vector<T>.parse() — cannot recover tokens, report error.
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Expected '.parse(' after vector<T>"
                );
            }
            return Type::Unknown(0);
        }
        // @PLN25 E2a.3 — transparent construction: when the expected type is a
        // synthetic nullable-struct enum `__nullable<S>` (propagated into
        // `parent_tp` by parse_single) and the literal is the underlying struct
        // `S { … }`, build the `Some` variant instead — the discriminant
        // defaults to present via object_init, so `item: Row{…}` maps onto the
        // enum with the user still writing the struct name.
        // The expected type may arrive either as the inline-nullable `Enum(syn, true)`
        // (vector elements, declared fields) or as `Reference(syn)` (a keyed
        // collection's element ref / a typed-local keyed slot, whose `elm` var is
        // typed `Reference(Some)` and propagates the parent as a Reference).  Accept
        // both so a typed-LOCAL `hash<S[k]> += [S{…}]` builds `Some` in place, exactly
        // like the field path — without it the literal builds a dense `S` that a raw
        // OpCopyRecord then mis-lays into the `Some` record (wrong offsets, no
        // discriminant → null/garbage reads).  Mirrors `unique_elm_var`, which already
        // resolves the element through `Some` for both forms.
        let syn_nullable = match &*parent_tp {
            Type::Enum(syn, true, _) | Type::Reference(syn, _) => Some(*syn),
            _ => None,
        };
        // loft#2731 — a GENERIC literal names the template (`Idx { … }`) while the wrapper
        // names the instance (`__nullable<Idx<Tag>>`): matched by the payload's template, it
        // builds the `Some` the same way, and without it the dense instance was built straight
        // into the wrapper's place — its first field landing on the discriminant.
        let wraps_literal = |syn: u32| {
            self.data.def(syn).name == format!("__nullable<{nm}>")
                || self
                    .data
                    .nullable_struct_payload(&Type::Enum(syn, true, crate::data::Deps::none()))
                    .is_some_and(|d| {
                        let of = self.data.def(d).instance_of;
                        of != u32::MAX && self.data.def(of).name() == nm
                    })
        };
        if let Some(syn) = syn_nullable
            && wraps_literal(syn)
            && self.lexer.peek_token("{")
        {
            let some_d = self.data.variant_of(syn, "Some");
            if some_d != u32::MAX {
                let tp = self.parse_object(some_d, code);
                if tp != Type::Unknown(0) {
                    return tp;
                }
            }
        }
        // @PLN22 Phase 1, unqualified twin — a bare `Variant { … }` / `Variant` resolves
        // through the FLAT def key, which is first-wins: with two enums declaring an
        // `Item`, every mention meant the first one's, so `p: PV2 = Item { v: 42 }` failed
        // with "Cannot assign integer to field Item.v of type text" — naming a field the
        // program never mentioned, from an enum it never named.  The annotation says which
        // enum is meant, so route the name through the SAME `variant_of` chokepoint an
        // explicit `PV2::Item` uses.
        //
        // Additive by construction: it fires only for a `{`-CONSTRUCTION whose expected
        // type is an enum that HAS this variant.  If that enum is the first definer the
        // answer is unchanged; if it is not, the program does not compile today.  With no
        // expected enum (a bare `p = Item { … }`) nothing changes and first-wins decides.
        //
        // The `{` is load-bearing, not cosmetic.  Without it a bare UNIT variant
        // (`a: Q1 = Nil` with three enums declaring `Nil`) resolved to the wrong enum and
        // broke a program that compiles today — caught by keeping shared-unit-variant and
        // no-annotation rows in the matrix beside the constructor ones.  A unit variant
        // already resolves correctly through its own path; only the construction form
        // needed the annotation.
        let qualifier_enum = if qualifier_enum == u32::MAX && self.lexer.peek_token("{") {
            let want = match &*parent_tp {
                Type::Enum(e, _, _) => *e,
                Type::Reference(d, _) if self.data.def_type(*d) == DefType::Enum => *d,
                _ => u32::MAX,
            };
            if want != u32::MAX && self.data.variant_of(want, &nm) != u32::MAX {
                want
            } else {
                u32::MAX
            }
        } else {
            qualifier_enum
        };
        let mut t = self.parse_constant_value(code, source, &nm, name_pos, qualifier_enum);
        if t != Type::Null {
            return t;
        }
        // `D-Infer` — a type argument is written in TYPE position only; a call infers its
        // type variables from its arguments.  `first<integer>(a)` otherwise reads as the
        // chained comparison `first < integer > (a)`.  A local variable keeps that reading,
        // and a TYPE name (`hash<Row[id]>()`) keeps the refusal written for it.
        if self.lexer.peek_token("<")
            && !self
                .vars
                .name_exists(crate::variables::VarName::written(&nm))
            && !self.names_a_type(&nm)
            && self.type_arguments_then_call()
        {
            if !self.first_pass {
                let at = *self.lexer.peek_pos();
                diagnostic_at!(
                    self.lexer,
                    &at,
                    Level::Error,
                    "a call does not take type arguments — `{nm}(…)` infers them from its \
                     arguments; where an argument does not fix one, give the value a declared \
                     type (`a: vector<integer> = []`)"
                );
            }
            self.skip_type_arguments();
        }
        if self.lexer.has_token("(") {
            // @F45 — sizeof() / type_name() / typedef(): the compiler's own reading of a TYPE.
            // A program that declares a function of one of these names keeps the name: the
            // call parses as an ordinary call, and `dispatch_call` lowers the special form only
            // when none of the program's definitions takes the argument.  A type NAME as the
            // argument stays the special form whatever is declared — no function takes a type.
            let special = if matches!(name, "sizeof" | "type_name" | "typedef")
                && (self.program_declares_fn(name)
                    || (self.first_pass && self.file_has_pending_fn(name)))
                && !self.next_is_type_name_argument()
            {
                ""
            } else {
                name
            };
            if special == "sizeof" {
                t = self.parse_size(code);
            } else if special == "type_name" {
                t = self.parse_type_name(code);
            } else if special == "typedef" {
                let mut p = Value::Null;
                let et = self.expression(&mut p);
                self.lexer.token(")");
                // (A refused argument, the name of a type, has no type to answer.)
                let td = self.data.type_def_nr(&et);
                let tp = if td == u32::MAX {
                    0
                } else {
                    self.data.def(td).known_type()
                };
                t = Type::Integer(IntegerSpec {
                    min: 0,
                    max: 65536,
                    not_null: false,
                    forced_size: None,
                });
                *code = Value::Int(i32::from(tp));
            } else {
                t = self.parse_call(code, source, &nm, &call_pos);
                t = self.width32_call_result(code, t);
            }
        } else if self.closure_param != u16::MAX
            && !self.first_pass
            && self.data.def(self.context).closure_record() != u32::MAX
            && self.capture_attr(
                self.context,
                self.data.def(self.context).closure_record(),
                name,
            ) != usize::MAX
        {
            // A5.3/A5.4: redirect captured variable reads to closure record field.
            let closure_d_nr = self.data.def(self.context).closure_record();
            let fnr = self.capture_attr(self.context, closure_d_nr, name);
            *code = self.closure_capture_read(closure_d_nr, fnr);
            *code = self.captured_link_place(name, std::mem::replace(code, Value::Null));
            // @PLN93 (#511): a collection capture's stored attr is a `Reference` DbRef,
            // but the body must see the ORIGINAL collection type (from capture_context)
            // so `h[key]` / iteration type-check — the DbRef value read via OpGetDbRef is
            // exactly what a collection variable is.
            let captured_collection_tp = self
                .capture_context
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, ct)| ct.clone())
                // `.base()` — the same reading its twin below takes: a `vector<τ>?` capture is
                // a collection capture, so the body sees the collection type the source wrote
                // rather than the shared attribute's `Reference(elem)` (loft#1209).
                // A struct-enum is shared as a `Reference` too, and read back as the enum
                // (P17-D3), so a variant literal assigned to it converts as to any `E` place.
                .filter(|ct| {
                    Self::is_collection_type(ct.base())
                        || matches!(ct.base(), Type::Enum(_, true, _))
                });
            t = captured_collection_tp.unwrap_or_else(|| self.data.attr_type(closure_d_nr, fnr));
            // `@FR-N-Store` — a shared record's attribute is its handle, which says nothing of
            // absence; the capture is as nullable as the variable it names.  A whole write keeps
            // the handle's type: it lands in the shared record, which holds no null, so a value
            // that may be null still draws its warning there.
            if !matches!(t, Type::Optional(_))
                && !self.at_binding_name()
                && let Some(d) = t.heap_def_nr()
                && self.capture_context.iter().any(|(n, ct)| {
                    n == name
                        && matches!(ct, Type::Optional(_))
                        && ct.base().heap_def_nr() == Some(d)
                })
            {
                t = Type::Optional(Box::new(t));
            }
            // closure record is a struct — add __closure as dep so the
            // store allocation stays alive while derived text/references are in use.
            t = t.depending(self.closure_param);
            if matches!(t, Type::Optional(_)) && self.capture_proven(name, closure_d_nr, fnr, code)
            {
                if !self.proven_capture(code) {
                    self.capture_proofs.proven.push(code.clone());
                }
                t = proven_present(&t);
            }
        } else if name == "_" && self.at_binding_name() {
            // loft#795 — `_` is the DISCARD, not a variable: nothing ever reads it, so
            // each `_ = …` gets its own slot rather than re-binding one shared `_`.
            //
            // Sharing one slot made `_` the single name exempt from the
            // one-type-per-name rule (`change_var_type` retyped it silently), and the
            // backends then disagreed about what that meant.  The interpreter re-typed
            // the slot per assignment and ran; native takes the Rust local's type from
            // the FIRST assignment, so `_ = delete(…); _ = flag(); _ = delete(…)` emitted
            // a `bool` lowering into a `u8` slot and the program did not compile.
            // Three assignments were needed — two types alternating is what breaks it —
            // which is why a discard-heavy function could work for a long time and then
            // stop when one more `_` was added.
            //
            // A slot each fixes both halves without costing anyone the spelling: `_`
            // keeps working for any mix of types (making it obey the rule instead would
            // reject programs that run today, for the one name whose entire purpose is
            // to be written more than once).  It is the same treatment `for _` loops
            // already needed for their hidden counter, and for the same reason.
            let v_nr = self.create_unique("discard", &Type::Unknown(0));
            self.discard_slot = Some(v_nr);
            self.var_usages(v_nr, true);
            *code = Value::Var(v_nr);
            t = Type::Unknown(0);
        } else if self
            .vars
            .name_exists(crate::variables::VarName::written(name))
        {
            let index_var = self.vars.var(crate::variables::VarName::written(name));
            // Only when the variable IS the name written: a user's `s` can resolve to the
            // compiler's own `_mv_s_1` (a match binding), which stays the compiler's.
            if self.vars.name(index_var) == name {
                self.vars.mark_user_named(index_var);
            }
            // Noted before `check_block_scope` moves the binding here: the assignment decides,
            // once it knows the new value's type, whether this bind needs a variable of its own
            // (loft#1700).
            self.bind_after_end = (self.at_binding_name() && self.binding_ended(index_var))
                .then(|| (index_var, self.binding_loop(index_var)));
            self.check_block_scope(index_var, name, name_pos);
            self.check_read_in_own_binding(index_var, name, name_pos);
            // on pass 2, if a variable has Unknown type, it may be a pass-1
            // placeholder for a forward-declared function. Try fn-ref resolution.
            //
            // Not at a BINDING position: there the name is the local being
            // written, and a local may share a function's spelling (see the
            // bare-name path below).  A binding whose type pass 1 could not yet
            // infer — `turn = a_forward_fn();` — still arrives here as an
            // untyped placeholder, and resolving it to the function would hand
            // parse_assign a function-ref where its target belongs.
            if !self.first_pass && self.vars.tp(index_var).is_unknown() && !self.at_binding_name() {
                let prefixed = format!("n_{nm}");
                // `@FR-F-Std`: a function the program names, not a private stdlib item.
                let fn_d_nr = self.written_def(&prefixed);
                if fn_d_nr != u32::MAX && matches!(self.data.def_type(fn_d_nr), DefType::Function) {
                    // Suppress "never read" warning on the pass-1 placeholder.
                    self.var_usages(index_var, true);
                    return self.named_function(code, fn_d_nr);
                }
            }
            // @PLN115 S2 — record this occurrence as a read of the local
            // `index_var` in the enclosing function.  Pass 2 only (the var exists
            // from pass 1, types are resolved, and pass-1 records are cleared at
            // the boundary); gated + zero-cost when recording is off.
            if !self.first_pass {
                self.record(
                    name_pos,
                    name.chars().count() as u16,
                    crate::resolution::Resolution::Local {
                        fn_def: self.context,
                        var_nr: index_var,
                    },
                );
            }
            if self.lexer.has_token("#") {
                self.var_usages(index_var, true);
                if self.lexer.has_keyword("errors") {
                    // @C148: s#errors — the errors of the parse that built the value `s` holds,
                    // one element per error; a fresh vector the caller owns.  Only a record
                    // or a vector comes out of a parse, so nothing else has errors to ask.
                    let asked = self.vars.tp(index_var).clone();
                    if !self.first_pass
                        && !matches!(
                            asked.peel_link(),
                            Type::Reference(_, _) | Type::Enum(_, true, _) | Type::Vector(_, _)
                        )
                    {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "`{name}#errors` asks a parsed record or vector for the errors of its parse, and `{name}` is {}",
                            self.data.written_type_name(&asked)
                        );
                    }
                    let fn_nr = self.data.def_nr("n_parse_errors_of");
                    if fn_nr != u32::MAX {
                        *code = Value::Call(fn_nr, vec![Value::Var(index_var)]);
                        t = self.data.def(fn_nr).returned.clone();
                    }
                    return t;
                }
                self.iter_op(code, name, &mut t, index_var);
            } else if self.vars.is_store_text_link(index_var) {
                // @PLN167 decision 2 — a link to a text field or element is spelled as that
                // field wherever it is mentioned, so a read is the field read and an assignment
                // the field's setter, both backends.  Its text borrows from the link.
                self.var_usages(index_var, true);
                *code = self.store_text_link_place(index_var);
                t = Type::Text(crate::data::Deps::frame1(index_var));
                // What the place holds may be absent (`@FR-N-Shape`), unless a guard proved it.
                if self.vars.may_be_absent(index_var)
                    && !self.narrowed_non_null.contains(&index_var)
                {
                    t = Type::optional(t);
                }
            } else if let Value::Var(into) = code {
                let v_nr = self.vars.var(crate::variables::VarName::written(name));
                if matches!(self.vars.tp(v_nr), Type::Text(_)) {
                    t = self.vars.tp(v_nr).clone();
                } else {
                    t = self.vars.tp(v_nr).depending(v_nr);
                }
                // @PLN25 DN3 flow-narrowing: a read of a var PROVEN non-null by an enclosing
                // guard types as the peeled base, not `τ?` (see `narrowed_non_null`).
                if self.narrowed_non_null.contains(&v_nr) {
                    t = proven_present(&t);
                }
                self.var_usages(v_nr, true);
                // `@FR-B-Copy`: a plain whole-value bind COPIES, so the destination is
                // made INDEPENDENT of the source and ends up owning its own store.  Read
                // through `base()`, because `S?` is `Optional(Reference(S))` — the same
                // storage behind a nullability marker — and matching the wrapper-free
                // spelling alone left the destination DEPENDING on the source, which is an
                // alias: `bns = ns; ns.v = 99` then read 99 through `bns`, and the same for
                // a nullable `vector`.  Nullability is not one of `@FR-B-Copy`'s
                // three exceptions — `@FR-B-View` is a struct PROJECTION, `@FR-B-View-Base` a
                // borrowed base, `@FR-B-View-Depth` an index or nested read — and this is a
                // whole value off an owned local.
                //
                // And through `heap_def_nr()`, the one home for "is this a heap RECORD":
                // a struct-enum is the same shape, and spelled as a bare `Reference` this
                // arm kept a nullable struct-enum destination DEPENDING on its source while
                // both emitters copied — a copy nobody freed.  `Data::copies_as` admits the
                // `(C-Var)` widening `c: E = s` with `s` a variant of `E` beside the
                // same-def pair.
                // @FR-B-Copy governs `v = obj`, and this arm decides it while reading the
                // SOURCE NAME — before the postfix that would make the bind something else
                // has been seen.  `v = obj.field(n)` is a PROJECTION (@FR-H-View: the local
                // aliases the place, and freeing it is the owner's business), `v = obj[i]`
                // and `v = obj#attr` likewise; none of them is a whole-value bind, so none
                // is this arm's to make independent.  Nor is `v = obj as V`: the CAST decides
                // what the bind receives — a variant cast answers the default on a miss
                // (@C131) — and typing the source as the destination here, before `as` is
                // read, turned `c = s as Circle` on a `Rect` into an identity cast that read
                // the `Rect`'s bytes as a `Circle`.  The copy of a hit is the scope pass's
                // (`var_copy_owns`, through `Data::copies_as`).
                //
                // Taking it anyway cost the receiver its dep: the arm returns the source's
                // type WITHOUT deps, so a method call's receiver reached `call_dependencies`
                // borrowing nothing and its declared `[self]` return resolved to an empty
                // list — the result read as OWNED and the callee freed the CALLER's store
                // (loft#1407).  It bit on pass 2 only, because on pass 1 the destination's
                // type is still `Unknown` and `heap_def_nr()` answers `None`, so the arm
                // never fired: the same bind, typed two ways, one pass apart.
                // `v = x?.sub[0]` and `v = x!.sub[0]` are projections as well: the discharge
                // only stands before the step.
                if !self.at_projection_step()
                    && let Some(d_nr) = self.vars.tp(*into).base().heap_def_nr()
                    && let Some(vd_nr) = self.vars.tp(v_nr).base().heap_def_nr()
                    && self.data.copies_as(d_nr, vd_nr)
                {
                    // `@FR-C-Var` runs one way, variant into enum.  A destination typed as a
                    // VARIANT is no place for its enum's value: copied in as the variant, any
                    // other variant lost its fields (`x = Short {…}; x = e` read garbage after a
                    // `Long` arrived).  The value keeps its own type there, so an inferred local
                    // widens to the enum (`@FR-N-Join`) and a declared one is refused.  It is a
                    // whole-value bind all the same, and owns what it gets.
                    let widens = self.data.def_type(d_nr) == DefType::EnumValue
                        && self.data.def(d_nr).parent == vd_nr;
                    // Don't create OpCopyRecord here: generate_set handles the copy when
                    // value=Var(src). Using Var(v_nr) directly lets method calls like
                    // `d = c.double()` pass c as `self` without the broken CopyRecord-as-self
                    // pattern that was causing garbage store_nr crashes (Issue 1).
                    let into_var = *into;
                    self.vars.make_independent(into_var, v_nr);
                    *code = Value::Var(v_nr);
                    // The COPY is what this arm decides; whether the value may be ABSENT is
                    // the source's own fact and survives it.  `t` already carries that,
                    // including the flow-narrowing peel above, so a source proven non-null
                    // in this branch answers the bare type and a `τ?` stays `τ?` — dropping
                    // the marker here would make `bns` non-null and lose the null arm.
                    // The destination's own base spelling (`Reference` or struct-`Enum`),
                    // with no deps: the copy owns.
                    let typed_as = if widens { v_nr } else { into_var };
                    let bare = self.vars.tp(typed_as).base().without_deps();
                    return if matches!(t, Type::Optional(_)) {
                        Type::Optional(Box::new(bare))
                    } else {
                        bare
                    };
                }
                *code = Value::Var(v_nr);
            } else {
                let v_nr = self.vars.var(crate::variables::VarName::written(name));
                t = self.vars.tp(v_nr).depending(v_nr);
                // `@FR-N-Store`, `@FR-N-Shape` — a `text?` local held in the caller's return
                // buffer is a plain `&text` by its slot; a read of it is still a `text?`.
                if self.vars.is_nullable_text_buffer(v_nr)
                    && !self.at_binding_name()
                    && let Type::RefVar(inner) = &t
                {
                    t = Type::RefVar(Box::new(Type::optional((**inner).clone())));
                }
                // @PLN25 DN3 flow-narrowing: proven non-null in this branch → peeled base.
                if self.narrowed_non_null.contains(&v_nr) {
                    t = proven_present(&t);
                }
                self.var_usages(v_nr, true);
                *code = Value::Var(v_nr);
            }
        } else if let Some((_cname, ctype)) = self
            .capture_context
            .iter()
            .find(|(n, _)| n == name)
            .cloned()
        {
            // @PLN93 (#511): a collection capture is stored in the closure record as a
            // shared DbRef (synthesize_closure_record maps it to a `Reference` attr — the
            // proven struct-capture representation), so the closure BORROWS the outer
            // collection.  The body still needs the ORIGINAL collection type so `h[key]`
            // / iteration type-check; recover it below from `capture_context`.
            // A capture the closure record stores as a SHARED `DbRef` must still read back
            // as the type the source wrote: the shared reference is the sharing mechanism,
            // not the type.  Collections have always been in this set; a nullable heap
            // value joins it, because `S?` is a `DbRef` whose `rec == 0` means absent and
            // it shares exactly as its dense twin does (`@FR-L-CapHeap`).
            // `.base()`, because this is the READING half of the same fact `closure_attr_type`
            // decides the STORAGE half of, and the two must agree about what a nullable
            // collection is.  Asked unpeeled, a `vector<τ>?` / `hash<τ[k]>?` capture answered
            // "not a collection", so the body took the attribute's own `Reference(elem)` type
            // and `v += [x]` inside the lambda reported *"No matching operator 'Add' on
            // 'integer'"* — the ELEMENT's type, for an append to the collection (loft#1209).
            // @FR-L-CapRef — a `&T` capture is the capture of its POINTEE, which is the
            // reading half of
            // the fact `closure_attr_type` decides the storage half of — so the peel has to
            // happen on both sides or they disagree about what the attribute holds.  Asked
            // unpeeled, a `&vector<τ>` answered "not a collection", the body took the
            // attribute's own `Reference(elem)` type, and `p += [9]` inside the lambda
            // reported *"No matching operator 'Add' on 'integer' and 'integer'"* — the
            // ELEMENT's type, for an append to the collection.  That is loft#1209's shape
            // exactly, reached through `&` instead of through `?`.
            let ctype = match ctype {
                Type::RefVar(inner) => *inner,
                other => other,
            };
            let is_collection_capture = Self::is_collection_type(ctype.base())
                || self.data.nullable_struct_payload(&ctype).is_some()
                || matches!(ctype.base(), Type::Enum(_, true, _));
            // record the capture for closure record synthesis.
            if !self.captured_names.iter().any(|(n, _)| n == name) {
                self.captured_names.push((name.to_string(), ctype.clone()));
            }
            // if we have a closure parameter (second pass), emit field read
            // from the closure record.  Otherwise create a placeholder variable.
            // if we have a closure parameter (second pass), emit field read.
            let closure_d_nr = if self.closure_param == u16::MAX || self.first_pass {
                u32::MAX
            } else {
                self.data.def(self.context).closure_record()
            };
            let fnr = if closure_d_nr == u32::MAX {
                usize::MAX
            } else {
                self.capture_attr(self.context, closure_d_nr, name)
            };
            if fnr == usize::MAX {
                // First pass, no closure param, or field not found — placeholder variable.
                let v_nr = self.create_var(crate::variables::VarName::written(name), &ctype);
                self.vars.mark_user_named(v_nr);
                self.vars.mark_capture_placeholder(v_nr);
                if v_nr != u16::MAX && self.capture_const.contains(name) {
                    self.vars.set_value_const(v_nr);
                }
                self.var_usages(v_nr, true);
                // Pass 1 does not know yet what the body writes, so the proof is the
                // placeholder's, as a local's, and its first write ends it (`@FR-N-Guard`).
                if v_nr != u16::MAX
                    && !self.at_binding_name()
                    && self.capture_proofs.holds_at_build(name)
                {
                    self.narrowed_non_null.push(v_nr);
                    t = proven_present(&ctype);
                } else {
                    t = ctype;
                }
                *code = Value::Var(v_nr);
            } else {
                *code = self.get_field(closure_d_nr, fnr, Value::Var(self.closure_param));
                *code = self.captured_link_place(name, std::mem::replace(code, Value::Null));
                // A collection capture's stored attr is a `Reference` DbRef, but the body
                // must see the original collection type (from capture_context) — the value
                // (a 12-byte DbRef read via OpGetDbRef) is exactly what a collection var is.
                t = if is_collection_capture {
                    ctype
                } else {
                    self.data.attr_type(closure_d_nr, fnr)
                };
                // closure record is a struct — add __closure as dep.
                t = t.depending(self.closure_param);
            }
        } else if qualified && source != u16::MAX && self.data.source_nr(source, &nm) != u32::MAX {
            // `@FR-F-Surface` — a library-qualified name in VALUE position resolves in the
            // source the qualifier names, exactly as it already does in TYPE position
            // (`f: std::Format = NotExists`) and for a qualified call (`std::abs(-5)`)
            // or constant (`stage::LOOP`).  The branch below asks `def_nr(name)`, and
            // for `std::Format.NotExists` `name` is the QUALIFIER `std` — a library,
            // never a definition — so the value spelling fell through to the
            // unknown-variable arm and reported *"Unknown variable 'std'"*, naming the
            // library while the enum sat one token to its right.  It bites hardest
            // under an alias-only `use lib as a;`, where a qualifier is the whole
            // point and the bare spelling is not imported at all.
            //
            // `parse_constant_value` above already answered for every qualified form
            // that resolves to a VALUE (a constant, a variant, a struct literal); what
            // reaches here is the qualified name of a DEFINITION, and it takes its
            // definition's type — which is what puts `.NotExists` on an enum-typed
            // expression and routes it through the same variant access the bare
            // `Format.NotExists` uses.
            let dnr = self.data.source_nr(source, &nm);
            self.data.def_used(dnr);
            t = self.data.def(dnr).returned().clone();
        } else if qualified && source != u16::MAX {
            // A library-qualified FUNCTION in value position is a function value, exactly
            // as its bare spelling is under a glob import: `apply(ml::twice, 4)` beside
            // `apply(twice, 4)`.  A function is stored `n_<name>`, so the definition lookup
            // above never sees it, and the spelling fell through to the unknown-variable arm,
            // which named the LIBRARY — *"Unknown variable 'ml'"* — and left a plain `use
            // ml;`, the import a library's own rules ask for (C98), with no way to pass a
            // library function at all.  A generic is refused as its bare spelling is, and a
            // name the library does not have says so rather than calling the library unknown.
            let fq = self.data.source_nr(source, &format!("n_{nm}"));
            let lib = name.to_string();
            match (fq != u32::MAX).then(|| self.data.def_type(fq)) {
                Some(DefType::Function) => {
                    t = self.named_function(code, fq);
                }
                Some(DefType::Generic) => {
                    if !self.first_pass {
                        diagnostic_at!(
                            self.lexer,
                            name_pos,
                            Level::Error,
                            "`{lib}::{nm}` is a generic function, and a generic is not a function \
                             VALUE — it has no single body until a call fixes its type variables. \
                             Wrap one call of it in a lambda that names the types: \
                             `fn(x: integer) -> integer {{ {lib}::{nm}(x) }}`"
                        );
                    }
                    t = if self.first_pass {
                        Type::Unknown(0)
                    } else {
                        Type::Never
                    };
                }
                _ => {
                    let receivers = self.method_receivers_named(&nm);
                    if self.first_pass {
                    } else if receivers.is_empty() {
                        diagnostic_at!(
                            self.lexer,
                            name_pos,
                            Level::Error,
                            "library `{lib}` has no `{nm}`"
                        );
                    } else {
                        // The name exists as a METHOD, which is the bare spelling's answer too.
                        let on = receivers.join("`, `");
                        diagnostic_at!(
                            self.lexer,
                            name_pos,
                            Level::Error,
                            "`{lib}::{nm}` is a method on `{on}`, and a method is not a function \
                             VALUE — there is nothing to pass here. Wrap it: `|x| {{ x.{nm}(…) }}`"
                        );
                    }
                    t = if self.first_pass {
                        Type::Unknown(0)
                    } else {
                        Type::Never
                    };
                }
            }
        } else if self.data.def_nr(name) != u32::MAX
            && !self.at_binding_name()
            // `@FR-F-Std` — the program's own function, beside a set of the library's.
            && !self.own_beside_a_set(name)
            && !matches!(
                self.data.def_type(self.data.def_nr(name)),
                // @PLN22 Phase 1 — exclude EnumValue: a bare variant used as a
                // VALUE resolves via the context branches below (or errors with no
                // context), never via this flat key.  Struct-variant CONSTRUCTION
                // and qualified forms are handled earlier in parse_constant_value.
                DefType::Function | DefType::EnumValue
            )
        {
            // Functions are stored mangled as `n_<name>` and are reached
            // ONLY via the `n_`+ident lookup below — never by matching the RAW
            // identifier here.  Without this guard a user variable spelled
            // `n_day` raw-matches function `day` (stored `n_day`) and the
            // declaration mis-parses ("Expect token ;").  Enums / types stored
            // under their plain name still resolve here.
            let dnr = self.data.def_nr(name);
            // loft#788 — this bare name may be one that two imports both bind.
            self.refuse_ambiguous_import(name, dnr);
            if self.data.def_type(dnr) == DefType::Enum {
                t = self.data.def(dnr).returned().clone();
            } else if matches!(self.data.def_type(dnr), DefType::Unknown) {
                // A forward-reference STUB is not "no such name" — it is a type
                // whose declaration has not been reached yet, and in a package it
                // may be in the very file that is suspended at the `use` which
                // pulled this one in. `Null` sent it to the field access as a
                // resolved type of `null`, which reported `Unknown type null —
                // did you mean 'JNull'?`: two names the author never wrote, in
                // PASS 1, aborting before the pass that can resolve it (loft#803).
                //
                // `Unknown(0)` is the deferral the field access already handles
                // quietly, and it keeps the error rather than dropping it: a stub
                // that never gets adopted is still `Unknown` in pass 2, where the
                // same site reports "Field of unknown variable".
                t = Type::Unknown(0);
                // ...but a stub used as a BARE VALUE has no such downstream site, and
                // that was the one consumer with nobody to report it (loft#934).  Every
                // other one does: `Zzz {…}` says "unknown type", `Zzz.x` says "Field of
                // unknown variable", `y: Zzz` and `sizeof(Zzz)` say "Undefined type".
                // A bare `y = Zzz` said NOTHING, and the value it produced was whatever
                // the slot happened to hold — `fn f() -> integer { Zzz }` returned
                // uninitialised memory on `--interpret` and `0` on `--native`, while
                // `if Zzz {…}` silently took the else arm and `--native` handed the user
                // a raw rustc `expected bool, found ()`.
                //
                // Only for a stub pass 1 registered on SPECULATION — a name that merely
                // LOOKED like a type (`objects.rs`'s CamelCase test).  A stub from a
                // written `y: Zzz` annotation is already reported by
                // `resolve_deferred_unknown`, so reporting here too is one typo, two
                // errors.  And only when no `.` follows: that is the field/qualifier
                // form, which has its own report.
                //
                // The `Unknown(0)` above is what the assignment's poison keys on,
                // so the root error lands and the cascade it used to hide behind
                // ("missing argument for parameter 'v1' of `OpLtInt`" — an internal
                // opcode name reaching the user) stays suppressed.
                if !self.first_pass
                    && self.speculative_type_refs.contains(&dnr)
                    && !self.lexer.peek_token(".")
                {
                    let suggestion = self.suggest_type_name(name).or_else(|| {
                        let candidates: Vec<&str> = (0..self.vars.count())
                            .filter(|&v| self.vars.is_defined(v) && !self.vars.tp(v).is_unknown())
                            .map(|v| self.vars.name(v))
                            .collect();
                        crate::diagnostics::suggest_similar(name, &candidates)
                            .map(std::string::ToString::to_string)
                    });
                    // loft#1008 — the name may be a METHOD, in which case it is not unknown at
                    // all: a `self`/`both` function is registered as `t_<len><Type>_<name>` and
                    // has no `n_<name>` to bind, so naming it where a VALUE is wanted (a fn-ref
                    // argument, `map(v, f)`) reported that the file's own function does not
                    // exist. Say what it is and what to write; the receiver types are listed
                    // because a bare name can be a method on several.
                    let receivers = self.method_receivers_named(name);
                    if let Some(msg) = self.lambda_self_use(name) {
                        // `@FR-L-CapSelf`: the name a lambda is being assigned to.
                        diagnostic_at!(self.lexer, name_pos, Level::Error, "{msg}");
                    } else if let Some(msg) = self.generic_value_refusal(name) {
                        diagnostic_at!(self.lexer, name_pos, Level::Error, "{msg}");
                    } else if !receivers.is_empty() {
                        let on = receivers.join("`, `");
                        diagnostic_at!(
                            self.lexer,
                            name_pos,
                            Level::Error,
                            "`{name}` is a method on `{on}`, and a method is not a function \
                             VALUE — there is nothing to bind here. Wrap it: `|x| {{ x.{name}(…) \
                             }}`, or declare the function with a plain first-parameter name \
                             (not `self` / `both`), which makes it a free function and a usable \
                             fn-ref"
                        );
                    } else if let Some(msg) =
                        self.data
                            .import_cure("Unknown variable", name, self.data.source)
                    {
                        // A constant a bare `use` did not bring in (@C98) — the same cure the
                        // function and type reports name, rather than a spelling guess.
                        diagnostic_at!(self.lexer, name_pos, Level::Error, "{msg}");
                    } else if let Some(s) = suggestion {
                        diagnostic_at!(
                            self.lexer,
                            name_pos,
                            Level::Error,
                            code = "unknown-variable",
                            "Unknown variable '{name}' — did you mean '{s}'?"
                        );
                    } else {
                        diagnostic_at!(
                            self.lexer,
                            name_pos,
                            Level::Error,
                            "Unknown variable '{name}'"
                        );
                    }
                    // Now that the root error is reported, poison the type so nothing
                    // downstream re-reports it — the same `Never` the assignment uses on an
                    // errored assignment RHS.  `Unknown(0)` is what the arity check
                    // reads as "no argument supplied", which is where
                    // "missing argument for parameter 'v1' of `OpLtInt`" came from.
                    t = Type::Never;
                }
            } else {
                // loft#1008 — the OTHER half. A `both` receiver (deprecated, @C123) registers a
                // dispatch entry under the PLAIN name (which is what makes the free-call
                // spelling `f(x)` work), so unlike a `self` method the bare name is FOUND
                // here — as a `Dynamic` def — and fell through to a silent null. `x = f` bound null with
                // no diagnostic at all, and the error surfaced later as whatever used it
                // ("Cannot format type null"); in a fn-ref argument it reached the call check
                // as a bare `Value::Null` with no name attached, reported as *"expected
                // fn(P) -> integer, got null"* — a value the author wrote nowhere.
                //
                // The name IS available here, which is what the argument site lacked. Same
                // message as the `self` spelling gets, so the two receivers finally answer
                // alike. Pass 2 only, and only when the name really is a method — every other
                // def kind that lands here keeps the null it always produced.
                let mut reported_method = false;
                if !self.first_pass {
                    let receivers = self.method_receivers_named(name);
                    if !receivers.is_empty() {
                        reported_method = true;
                        let on = receivers.join("`, `");
                        // A fn-typed PARAMETER seeds `expected` for its argument (`parse_call`),
                        // so there the name is being passed; anywhere else it is being bound.
                        // A `self` method reaches this branch too since it registers its bare
                        // name (@C123), and the argument site's wording is the one it had.
                        let (verb, plain) = if matches!(self.expected.base(), Type::Function(..)) {
                            ("pass", "`self`")
                        } else {
                            ("bind", "`self` / `both`")
                        };
                        diagnostic_at!(
                            self.lexer,
                            name_pos,
                            Level::Error,
                            "`{name}` is a method on `{on}`, and a method is not a function \
                             VALUE — there is nothing to {verb} here. Wrap it: `|x| {{ \
                             x.{name}(…) }}`, or declare the function with a plain \
                             first-parameter name (not {plain}), which makes it a free function \
                             and a usable fn-ref"
                        );
                    }
                }
                // Poison once the root error is out, exactly as the `self` path does: a
                // `Null` here is a real value downstream, so the call check reported the
                // generic *"got null"* on top and the arity check then counted the argument
                // as missing — three errors for one mistake. `Never` is what both of those
                // read as "already reported".
                t = if reported_method {
                    Type::Never
                } else if matches!(self.data.def_type(dnr), DefType::Dynamic)
                    && !self.data.overload_routines(name).is_empty()
                {
                    // An OVERLOADED free function is found here as its set — a `Dynamic`
                    // def under the plain name — and fell through to the same silent null:
                    // the call it was passed to then reported a missing argument
                    // (loft#1829).  As a value the name stands for the member whose
                    // signature the slot expects.
                    match self.overload_as_value(dnr, name) {
                        Some(member) => self.named_function(code, member),
                        // Pass 1 leaves it undecided; pass 2 has reported it, and `Never`
                        // keeps the call check from adding a second error for one mistake.
                        None if self.first_pass => Type::Unknown(0),
                        None => Type::Never,
                    }
                } else {
                    Type::Null
                };
            }
        } else if matches!(
            self.data.def_type(self.context),
            DefType::Struct | DefType::TypeTemplate
        ) && self.data.attr(self.context, name) != usize::MAX
        {
            let fnr = self.data.attr(self.context, name);
            *code = self.get_field(self.context, fnr, Value::Var(0));
            t = self.data.attr_type(self.context, fnr);
        // @PLN22 Phase 1 — the bare variant VALUE resolves against the expected
        // enum from context: `Type::Enum` (match subject, `==` LHS) or
        // `Type::Reference(enum)` (typed decl / reassignment / field init / call
        // arg / return).  emit_variant_value picks the right discriminant (and
        // the mixed-enum allocation form) for that enum.
        // Read through `peel_link()`: whether the target may be ABSENT, or is a `&` link to
        // its source, says nothing about which variants it can hold, so `v: vector<Color?> =
        // [Green]` and `c = &e; c = Green` have to resolve
        // `Green` exactly as the dense spelling beside it does.  Asked bare, a nullable
        // element type fell past both arms and the bare variant was reported as having no
        // type at all — the same peel `enum_context` already does to decide there IS an
        // enum context here (loft#1065 one site over, loft#1416).
        } else if let Type::Enum(enr, _, _) = parent_tp.peel_link()
            && self.data.variant_attr(*enr, name).is_some()
        {
            let enr = *enr;
            t = self.emit_variant_value(enr, name, code);
        } else if let Type::Reference(enr, _) = parent_tp.peel_link()
            && self.data.def_type(*enr) == DefType::Enum
            && self.data.variant_attr(*enr, name).is_some()
        {
            let enr = *enr;
            t = self.emit_variant_value(enr, name, code);
        } else {
            // try resolving as a bare function reference.
            // On the first pass, only do this when the identifier is NOT followed
            // by '=' (assignment position), so that `double = 5` still creates a
            // local variable that shadows the function name.
            let fn_d_nr = {
                let prefixed = format!("n_{nm}");
                // `@FR-F-Std`: a function the program names, not a private stdlib item.
                let nr = self.written_def(&prefixed);
                if nr == u32::MAX {
                    // The RAW fallback resolves names stored un-prefixed,
                    // but must NOT match a FUNCTION — otherwise a user identifier
                    // spelled `n_<x>` aliases function `<x>` (stored `n_<x>`).
                    // Functions are only reachable via the `n_`+ident form above.
                    let raw = self.data.def_nr(&nm);
                    if raw != u32::MAX && !matches!(self.data.def_type(raw), DefType::Function) {
                        raw
                    } else {
                        u32::MAX
                    }
                } else {
                    nr
                }
            };
            // A name at a BINDING position is the author naming a local, not a
            // reference to a function that happens to share the spelling — so it
            // binds, and the function stays reachable as a call.
            //
            // loft keeps values and functions in SEPARATE namespaces, which the
            // other binding forms already rely on: a parameter, a `for` variable
            // and a struct field may all be called `chr` while `chr(65)` in the
            // same scope still reaches the stdlib function.  Three forms route
            // through here and must agree with them — `<name> = …`, the typed
            // local `<name>: T = …` (the lexer is parked on `:`), and a
            // tuple-destructuring element (spelled `,` / `)`).
            //
            // Refusing them instead made every public function a library adds a
            // breaking change for any consumer already using that word as a local
            // — a cost the consumer cannot see coming and cannot prepare for
            // (loft#852; loft#756 is the same collision against the stdlib).
            // The refusal was never a namespace rule, only this path: `for turn`
            // and `fn go(turn: integer)` accepted the name throughout.
            //
            // The typed local is what makes the form parse: without it the form produced a
            // function-ref `Value::Int`, back in parse_assign the `if let
            // Value::Var(_) = code` arm did not match, the `:` was never consumed,
            // and the user saw a confusing `Expect token ;`.  Binding yields the
            // `Value::Var` that arm needs, so the form parses.  All three forms come
            // from `at_binding_name`, the flat-`def_nr` site above included, so the
            // sites cannot disagree.
            if fn_d_nr != u32::MAX
                && matches!(self.data.def_type(fn_d_nr), DefType::Function)
                && !self.at_binding_name()
            {
                t = self.named_function(code, fn_d_nr);
            } else {
                // @PLN22 Phase 1 — a bare name that is a VARIANT of some enum,
                // used with no type context, is the "needs qualification" error.
                // Emit a targeted diagnostic, then RECOVER by resolving it against
                // its enum (the first when the name is shared) so the rest of the
                // function parses cleanly — without this recovery a placeholder var
                // would shadow every later variant reference on the second pass and
                // bury the real error under a cascade of "Unknown variable".
                let variant_enums = self.data.enums_with_variant(name);
                // The target HAS an enum type and the name is a variant of a DIFFERENT enum
                // (`d: Direction = Up`, `Up` a `Compass`).  The no-context sentence below told
                // the author to give the target an enum type it already had, and its recovery
                // typed the value as the other enum, so the assignment added *"cannot change
                // type from Direction to Compass"* on top.  Name the mismatch instead, and
                // poison the value so nothing downstream reports it again.
                let expected_enum = match parent_tp.peel_link() {
                    Type::Enum(enr, _, _) => Some(*enr),
                    Type::Reference(enr, _) if self.data.def_type(*enr) == DefType::Enum => {
                        Some(*enr)
                    }
                    _ => None,
                };
                // `@FR-Op-Order` — a name a comparison follows is that comparison's left operand,
                // and one starting `<=>`'s right operand is its right: the expected type is the
                // answer's (`r: Ordering = Low <=> High`), not its own.
                let cmp_operand = self.next_is_comparison()
                    || self.cmp_rhs_at == Some((name_pos.line, name_pos.pos));
                if let Some(want) = expected_enum
                    && !variant_enums.is_empty()
                    && !variant_enums.contains(&want)
                    && !cmp_operand
                {
                    let want_name = self.data.def(want).name().to_string();
                    let owners: Vec<String> = variant_enums
                        .iter()
                        .map(|&e| format!("'{}'", self.data.def(e).name()))
                        .collect();
                    let variants: Vec<String> = self
                        .data
                        .def(want)
                        .attributes
                        .iter()
                        .map(|a| a.name.clone())
                        .collect();
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "'{name}' is not a variant of '{want_name}' — it belongs to {}. Write one \
                         of '{want_name}''s variants ({}), or give the target the type {}",
                        owners.join(" and "),
                        variants.join(", "),
                        owners.join(" or ")
                    );
                    *code = Value::Null;
                    t = Type::Never;
                } else if self.discovering > 0
                    && self.one_generic_declaration(&variant_enums)
                    && !crate::env_once!(std::env::var_os("LOFT_NO_VARIANT_TYPE_BIND").is_some())
                {
                    // `@FR-G-Type` — the first read of an inferred generic literal learns its
                    // instance from the field values, each read with no expected type.  A bare
                    // variant of the literal's own generic enum (`Node { left: Leaf, value: 1,
                    // right: Leaf }`) names no type variable, so it binds nothing, as a `null`
                    // field does; the second read, against the instance, resolves it.  Refused
                    // here it ended the literal before its `value` was read (@PLN236 P2-G1).
                    *code = Value::Null;
                    return Type::Unknown(0);
                } else if let Some(e_nr) = self.sole_visible_variant_enum(&variant_enums) {
                    // @C157 — exactly one enum this file sees owns the name, so the name
                    // means its variant: a name is refused only when two definitions exist
                    // and nothing in the context picks one.  A second enum with this variant
                    // name later makes the same line ambiguous, refused below — never silently
                    // another enum's value.
                    t = self.emit_variant_value(e_nr, name, code);
                } else if let Some(&e_nr) = variant_enums.first() {
                    // Emit unconditionally (not pass-2-gated): the recovery below
                    // types the target from the variant's enum, so on the SECOND
                    // pass the target has context and this branch is not re-reached
                    // — emitting only on pass 2 would never fire.  Diagnostics
                    // dedupe by position, so a both-pass emit still shows once.
                    let enum_name = self.data.def(e_nr).name().to_string();
                    // A generic enum's instance is named `Slot<integer>`; the name a program
                    // imports or qualifies is the declaration's, `Slot`.  This recovery also
                    // runs in pass 1, so the message is built only for a file that imports.
                    let declared = enum_name.split('<').next().unwrap_or(&enum_name);
                    // The import cures answer a name that does NOT resolve here; an enum this
                    // file already sees is refused for want of a type, not of an import.
                    let import_cure = if variant_enums.len() == 1
                        && self.data.imports_into(self.data.source)
                        && self.data.source_nr(self.data.source, declared) == u32::MAX
                    {
                        let what = format!("bare variant '{name}' has no type here; its enum");
                        self.data.import_cure(&what, declared, self.data.source)
                    } else {
                        None
                    };
                    // loft#2497's cycle: the context IS there but its type is not known in the
                    // first pass — `x.b.code[0] == Nil` with `x` a record declared in a module
                    // that `use`s this one back, still its forward stub.  The second pass types
                    // the context and resolves the name against it, and reports here only when
                    // it still has none.  No context at all (`p = Nil`) is reported at once,
                    // for the reason above.
                    let deferred = self.first_pass
                        && variant_enums.len() == 1
                        && matches!(parent_tp.peel_link(), Type::Unknown(_));
                    if deferred {
                        // recovered below, reported by the second pass if it must be
                    } else if let Some(msg) = import_cure {
                        diagnostic!(self.lexer, Level::Error, "{msg}");
                    } else if variant_enums.len() == 1 {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "bare variant '{name}' has no type here — qualify it as \
                             '{declared}.{name}', or give the target an enum type"
                        );
                    } else if self.first_pass {
                        // @C157 — a name two enums own may still be picked by its context's
                        // other arms (`if c { Red } else { Blue }`, `Blue` only Hue's).  The first
                        // pass leaves it untyped, so the `if` or `match` takes its type from
                        // those arms and the target holds that type; the second pass resolves
                        // the name against it and reaches here only when nothing picked one.
                        *code = Value::Null;
                        return Type::Unknown(0);
                    } else {
                        let names: Vec<String> = variant_enums
                            .iter()
                            .map(|&e| self.data.def(e).name().to_string())
                            .collect();
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "ambiguous variant '{name}' (a variant of {}) — qualify it, \
                             e.g. '{declared}.{name}'",
                            names.join(", ")
                        );
                    }
                    t = self.emit_variant_value(e_nr, name, code);
                } else if !self.first_pass {
                    if name == "_" {
                        // loft#795 — `_` DISCARDS its value (each `_ = …` gets its own
                        // slot), so there is nothing here to read back.  Say that rather
                        // than "Unknown variable '_'", which reads as a typo in the one
                        // case where the name is deliberate.
                        diagnostic_at!(
                            self.lexer,
                            name_pos,
                            Level::Error,
                            "`_` discards the value assigned to it — there is nothing to \
                             read back; give the value a name if you need it"
                        );
                    } else {
                        // At the name, as the sibling arms above report: the cursor has run on
                        // to the token after it.  A name no pass-1 read declared reaches only
                        // this arm — a generic literal's first read declares none (@PLN165 D4).
                        //
                        // loft#1008 — a METHOD is registered as `t_<len><Type>_<name>`, so its
                        // bare name has no definition to bind and reads as unknown wherever a
                        // VALUE is wanted (a fn-ref argument, `map(v, f)`). Naming what it is
                        // beats reporting that the file's own function does not exist.
                        let receivers = self.method_receivers_named(name);
                        if let Some(msg) = self.lambda_self_use(name) {
                            // `@FR-L-CapSelf`: the name a lambda is being assigned to.
                            diagnostic_at!(self.lexer, name_pos, Level::Error, "{msg}");
                        } else if let Some(msg) = self.generic_value_refusal(name) {
                            diagnostic_at!(self.lexer, name_pos, Level::Error, "{msg}");
                        } else if receivers.is_empty() {
                            if let Some(msg) =
                                self.data
                                    .import_cure("Unknown variable", name, self.data.source)
                            {
                                diagnostic_at!(self.lexer, name_pos, Level::Error, "{msg}");
                            } else {
                                diagnostic_at!(
                                    self.lexer,
                                    name_pos,
                                    Level::Error,
                                    "Unknown variable '{name}'"
                                );
                            }
                        } else {
                            let on = receivers.join("`, `");
                            diagnostic_at!(
                                self.lexer,
                                name_pos,
                                Level::Error,
                                "`{name}` is a method on `{on}`, and a method is not a function \
                                 VALUE — there is nothing to bind here. Wrap it: \
                                 `|x| {{ x.{name}(…) }}`, or declare the function with a plain \
                                 first-parameter name (not `self` / `both`), which makes it a \
                                 free function and a usable fn-ref"
                            );
                        }
                    }
                    t = Type::Unknown(0);
                } else {
                    // Pass 1, and the name resolves to nothing yet.  A CamelCase one can
                    // only be a TYPE here: loft gives variables and functions `lower_case`
                    // and constants `UPPER_CASE`, and a name that is a known enum variant
                    // was resolved by the branch above.  So leave the same
                    // forward-reference stub a written type annotation leaves, and a
                    // declaration parsed later — in this file or in the module that
                    // `use`d it — adopts it in place.
                    //
                    // Without it `Colour.Green` and `sizeof(Roofs)` had nothing to resolve
                    // through: the placeholder variable below is all pass 1 left behind,
                    // and a variable is not a type, so pass 2 reported the name unknown
                    // even where the declaration was two lines down (loft#801).
                    //
                    // No placeholder VARIABLE for such a name, which is the other half of
                    // the same fault.  A function's variable table survives into pass 2
                    // (`data.reset()` keeps definitions), so a pass-1 placeholder named
                    // `Roofs` was still there when pass 2 looked the name up, and it
                    // shadowed the type the declaration had meanwhile produced — the stub
                    // resolved and the name still read as an unknown variable.  Deferring
                    // as `Unknown(0)` with no slot is what the sibling `Name { … }` branch
                    // below already does, for the same reason.
                    //
                    // A `.` may follow.  `Colour.Green` is a type qualifying a VALUE, and
                    // this branch used to refuse it because the stub alone made the
                    // program compile and evaluate to `unknown` for every variant — a
                    // wrong answer where there had been an error.  That `unknown` was not
                    // this site's doing: an ADOPTED enum def was never registered, so it
                    // had no db type and `enum_val` answers `unknown` for exactly that
                    // (loft#803, fixed in `typedef.rs`).  With the discriminants
                    // established the stub yields the variant the author wrote, so the
                    // qualifier resolves here like any other forward reference.
                    //
                    // The name test is NOT `is_camel`, which answers "not lower_case and
                    // no underscore" and so accepts `FOO`, `N` and `X` — the UPPER_CASE
                    // constant style.  Treating those as types took the placeholder
                    // variable away from every misspelled constant, which is what the
                    // `upper-case-local` advice and "Unknown variable 'N'" are written
                    // against.  A type name carries a lowercase letter.
                    //
                    // A QUALIFIER settles it without the spelling test.  `D.N` is a name
                    // qualifying a value, which a misspelled constant never is — the
                    // `upper-case-local` case this guard protects is a BARE `N`.  So an
                    // uppercase name followed by `.` takes the type-stub path too, which is
                    // what lets a one-letter `enum D` declared BELOW its use resolve: the
                    // spelling test rejects `D` (no lowercase letter), the `else` branch
                    // leaves a placeholder VARIABLE, and — per the note above — that
                    // placeholder survives into pass 2 and shadows the type the declaration
                    // meanwhile produced, so the name still read as an unknown variable
                    // (loft#1047).  Same fault as loft#801, reached by a different spelling.
                    let looks_like_a_type = (name.starts_with(char::is_uppercase)
                        && name.contains(char::is_lowercase)
                        && !name.contains('_'))
                        || (name.starts_with(char::is_uppercase) && self.lexer.peek_token("."));
                    if looks_like_a_type {
                        if self.data.def_nr(name) == u32::MAX {
                            self.speculative_type_refs.insert(self.data.add_def(
                                name,
                                name_pos,
                                DefType::Unknown,
                            ));
                        }
                        t = Type::Unknown(0);
                    } else {
                        // Nothing in the table answers to this name.  In pass 2 that is a
                        // typo and the diagnostics downstream say so; in pass 1 it is
                        // usually a forward reference, and the caller parsing a stretch of
                        // source needs to know one happened — see
                        // `Parser::unresolved_names`.
                        self.unresolved_names = self.unresolved_names.saturating_add(1);
                        let v = self.create_var(
                            crate::variables::VarName::written(name),
                            &Type::Unknown(0),
                        );
                        self.vars.mark_user_named(v);
                        // The binding's block, recorded where pass 1 creates it: pass 2 finds
                        // the name and records it in `check_block_scope`, and the two passes
                        // must agree on where every binding lives (loft#1700).
                        if v != u16::MAX && self.at_binding_name() {
                            self.record_binding(v);
                        }
                        *code = Value::Var(v);
                        t = Type::Unknown(0);
                    }
                }
            }
        }
        // Plan-22 phase 02d-iii.b — read auto-deref for boxed
        // scalars.  When `t` is `Reference(__cell_<T>, _)`
        // (set by phase 02d-iii.a's flip helper for mutated-
        // scalar-capture locals), wrap the resolved IR in
        // `Call(OpGet<T>, [code, Int(0)])` so reads load the
        // cell's `value` field instead of yielding the bare
        // DbRef.  Dormant in production until 02d-iii.e
        // activates the flip — no production variable has the
        // trigger type today, so the hook is a no-op for every
        // read.
        self.auto_deref_boxed_scalar(code, t)
    }

    /// Plan-22 phase 02d-iii.b — wrap a resolved variable read
    /// in an `OpGet<T>(code, 0)` call when its type is
    /// `Reference(__cell_<T>, _)` (a boxed scalar created by
    /// phase 02d-iii.a's flip).
    ///
    /// Returns the underlying scalar type (the cell's `value`
    /// field type).  No-op for any other input type.
    ///
    /// Mirrors `wrap_vector_get_val` in `parser/mod.rs:2409` —
    /// the same opcode-per-type table, the same boolean
    /// `OpGetByte` + `OpEqInt` shape.
    ///
    /// Limitations (acceptable for 02d-iii.b foundation):
    /// - Doesn't fire from `parse_var`'s early-return paths
    ///   (Reference-aliasing arm at lines 141-154, the special
    ///   `$` ref at line 18, etc.).  Those paths handle other
    ///   concerns and aren't on the critical path for
    ///   boxed-scalar reads.
    /// - Cells whose `value` field type isn't in the supported
    ///   primitive set (Integer / Float / Single / Boolean /
    ///   Character / Text / plain Enum) fall through with the
    ///   bare DbRef — phase 02d-ii's silent gap for exotic
    ///   shapes carries through here.
    pub(crate) fn auto_deref_boxed_scalar(&mut self, code: &mut Value, t: Type) -> Type {
        let Some(d_nr) = crate::parser::vectors::boxed_cell_def(&t, &self.data) else {
            return t;
        };
        let Some(value_attr) = self.data.def(d_nr).attributes().first() else {
            return t;
        };
        if value_attr.name != "value" {
            return t;
        }
        let value_tp = value_attr.typedef.clone();
        let pos = Value::Int(0);
        // `.base()`: a nullable cell's `value` is stored in-band (@C90), so the READ op is its
        // dense twin's.  `value_tp` itself is returned unpeeled, so the expression keeps the
        // `?` and the ordinary discharge rules apply to it (loft#1408).  No guard peels it:
        // `@FR-N-Guard` proves nothing of a variable a closure writes, which every call that
        // reaches the closure may write.
        let (op_name, is_bool) = match value_tp.base() {
            Type::Integer(_) => ("OpGetInt", false),
            Type::Float => ("OpGetFloat", false),
            Type::Single => ("OpGetSingle", false),
            Type::Text(_) => ("OpGetText", false),
            Type::Character => ("OpGetCharacter", false),
            Type::Enum(_, false, _) => ("OpGetEnum", false),
            // @PLN17: byte-stored boolean read, preserving 0/1/255 (like enum).
            Type::Boolean => ("OpGetBoolean", false),
            // P17-R1 stage 1 — a cell of a stack kind is read as the field it is, so a write
            // through the read (`x = …`, `x.0 = …`) is the field's own assignment.
            Type::Tuple(_) if crate::parser::vectors::stack_kind_cells() => {
                *code = self.get_field(d_nr, 0, code.clone());
                return value_tp;
            }
            // `@FR-L-CapWrite` — a record cell likewise, and the record it answers lies INSIDE
            // the cell, so the read borrows what it was read through as a field read does.
            _ if crate::parser::vectors::record_cell_value(&value_tp, &self.data) => {
                let through = match code.unspan() {
                    Value::Var(v) => Some(*v),
                    Value::Call(_, args) => match args.first().map(Value::unspan) {
                        Some(Value::Var(v)) => Some(*v),
                        _ => None,
                    },
                    _ => None,
                };
                *code = self.get_field(d_nr, 0, code.clone());
                return match through {
                    Some(v) => value_tp.depending(v),
                    None => value_tp,
                };
            }
            _ => return t,
        };
        let op_d_nr = self.data.def_nr(op_name);
        if op_d_nr == u32::MAX {
            return t;
        }
        if is_bool {
            let byte_call = Value::Call(op_d_nr, vec![code.clone(), pos, Value::Int(0)]);
            let eq_d_nr = self.data.def_nr("OpEqInt");
            if eq_d_nr == u32::MAX {
                *code = byte_call;
            } else {
                *code = Value::Call(eq_d_nr, vec![byte_call, Value::Int(1)]);
            }
        } else {
            *code = Value::Call(op_d_nr, vec![code.clone(), pos]);
        }
        value_tp
    }

    pub(crate) fn is_file_var(&self, var_nr: u16) -> bool {
        self.is_file_var_type(self.vars.tp(var_nr))
    }

    /// The assignment operator the parser stands before, when it is one.
    pub(crate) fn peek_assignment(&mut self) -> Option<&'static str> {
        ["=", "+=", "-=", "*=", "/=", "%="]
            .into_iter()
            .find(|op| self.lexer.peek_token(op))
    }

    /// Takes an assignment to a File's word that no program can set, value and all, so the one
    /// mistake gives one error.  Answers whether there was one.
    fn take_assignment(&mut self, t: &mut Type) -> bool {
        let Some(op) = self.peek_assignment() else {
            return false;
        };
        self.lexer.has_token(op);
        let mut dropped = Value::Null;
        let _ = self.expression(&mut dropped);
        *t = Type::Void;
        true
    }

    /// `@FR-I-LoopWord` — a File answers where its last read started; its position is `#after`.
    pub(crate) fn refuse_file_offset_write(&mut self, var_nr: u16) {
        if self.first_pass {
            return;
        }
        let name = self.vars.written_name(var_nr).to_string();
        diagnostic!(
            self.lexer,
            Level::Error,
            "`{name}#offset` is where the last read started and cannot be set; to move the \
             position, use `{name}#after = …`"
        );
    }

    /// `@FR-L-ReadSize` — `f#read(n) as T` of a number type whose size is not the constant `n`
    /// can answer only null, or drop bytes the program asked for.  `width` is what the form
    /// without a size reads.
    fn refuse_read_size(
        &mut self,
        var_nr: u16,
        written: &str,
        tp: &Type,
        width: Option<i64>,
        size: &Value,
    ) {
        if self.first_pass || !matches!(tp.base(), Type::Integer(_) | Type::Float | Type::Single) {
            return;
        }
        let (Some(width), Some(n)) = (width, self.const_int(size)) else {
            return;
        };
        if n == width {
            return;
        }
        let name = self.vars.written_name(var_nr).to_string();
        let other = match (matches!(tp.base(), Type::Integer(_)), n) {
            (true, 1) => "u8",
            (true, 2) => "u16",
            (true, 4) => "i32",
            (true, 8) => "integer",
            (false, 4) => "single",
            (false, 8) => "float",
            _ => "",
        };
        let plural = |k: i64| if k == 1 { "" } else { "s" };
        let or = if other.is_empty() {
            String::new()
        } else {
            format!(", or `{name}#read as {other}` for {n} byte{}", plural(n))
        };
        let skip = if n > width {
            format!("; `{name}#after += {}` skips bytes", n - width)
        } else {
            String::new()
        };
        diagnostic!(
            self.lexer,
            Level::Error,
            code = "read-size-not-type-size",
            "`{written}` takes {width} byte{}, not {n}; use `{name}#read as {written}`{or}{skip}",
            plural(width)
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("leave the size out — `{name}#read as {written}`"),
            condition: Some(format!(
                "the file holds a `{written}` there — otherwise name the type of {n} bytes"
            )),
            edit: None,
            concept: "file I/O",
            concept_ref: "@F40",
        });
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn file_op(&mut self, code: &mut Value, t: &mut Type, var_nr: u16) {
        self.vars.in_use(var_nr, true);
        if self.lexer.has_keyword("format") {
            let file_ref = Value::Var(var_nr);
            *code = self.cl("OpGetEnum", &[file_ref, Value::Int(32)]);
            let fmt_def = self.data.def_nr("Format");
            *t = Type::Enum(fmt_def, false, crate::data::Deps::none());
        } else if self.lexer.has_keyword("exists") {
            let file_ref = Value::Var(var_nr);
            let fmt = self.cl("OpGetEnum", &[file_ref, Value::Int(32)]);
            let fmt_def = self.data.def_nr("Format");
            let enum_tp = Type::Enum(fmt_def, false, crate::data::Deps::none());
            let ne_val = if let Some(&a_nr) = self.data.def(fmt_def).attr_names.get("NotExists") {
                self.data.attr_value(fmt_def, a_nr)
            } else {
                diagnostic!(self.lexer, Level::Error, "Format.NotExists not found");
                Value::Null
            };
            self.call_op(code, "!=", &[fmt, ne_val], &[enum_tp.clone(), enum_tp]);
            *t = Type::Boolean;
        } else if self.lexer.has_keyword("size") {
            *code = self.cl("OpSizeFile", &[Value::Var(var_nr)]);
            *t = crate::data::I64.clone();
        } else if self.lexer.has_keyword("offset") {
            // `f#offset` (C23-R11): where the last read started, the `current` field at offset 8.
            *code = self.cl("OpGetInt", &[Value::Var(var_nr), Value::Int(8)]);
            *t = crate::data::I64.clone();
            if self.take_assignment(t) {
                self.refuse_file_offset_write(var_nr);
                *code = Value::Null;
            }
        } else if self.lexer.has_keyword("after") {
            // `f#after` (C23-R9): where the next read or write lands, the `next` field at offset
            // 16; `f#after = pos` seeks (`call_to_set_op`).
            *code = self.cl("OpGetInt", &[Value::Var(var_nr), Value::Int(16)]);
            *t = crate::data::I64.clone();
        } else if self.lexer.peek_token("next")
            || matches!(self.lexer.peek().has, LexItem::Identifier(ref s) if s == "next" || s == "index")
        {
            // `#next` and `#index` were a File's two positions; a loop has both words, so a File
            // reads them as `#after` and `#offset`, one meaning per word.
            let word = self.lexer.has_identifier().unwrap_or_default();
            // A write can only mean the position, which is `#after`.
            let after = word == "next" || self.peek_assignment().is_some();
            let (now, what) = if after {
                ("after", "the position the next read or write lands at")
            } else {
                ("offset", "where the last read started")
            };
            let name = self.vars.written_name(var_nr).to_string();
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`{name}#{word}` is a loop's word; {what} in a File is `{name}#{now}`"
                );
            }
            *code = Value::Int(0);
            *t = crate::data::I64.clone();
            self.take_assignment(t);
        } else if self.lexer.has_keyword("read") {
            // Size argument is optional: `f#read(n) as T` reads n bytes,
            // `f#read as T` derives n from T's fixed byte width.  Bare
            // `f#read as text` is rejected — text has no fixed width and
            // requires the explicit `(n)`.
            let has_explicit_size = self.lexer.has_token("(");
            let mut n_code = Value::Null;
            if has_explicit_size {
                self.expression(&mut n_code);
                self.lexer.token(")");
            }
            // Determine read type from optional "as T", remembering the
            // type's natural byte width so the size-less form can infer.
            // If no `as T` is given but the surrounding assignment has a
            // known destination type (`s.field = f#read`), use THAT — the
            // destination field's declared type drives the byte width,
            // symmetric with how `f += s.field` already takes its width
            // from the field's type.
            let has_cast = self.lexer.has_token("as");
            let target_hint = if !has_cast && !has_explicit_size {
                let hint = self.read_target_type();
                if matches!(hint, Type::Integer(_) | Type::Float | Type::Single) {
                    Some(hint)
                } else {
                    None
                }
            } else {
                None
            };
            let mut written_type = String::new();
            let (read_type, db_tp, inferred_size) = if has_cast {
                if let Some(type_name) = self.lexer.has_identifier() {
                    written_type.clone_from(&type_name);
                    // Capture the alias def_nr so size(N) can pick Parts::Int.
                    let alias_nr = self.data.def_nr(&type_name);
                    let tp = self
                        .parse_asked_type(&type_name)
                        .unwrap_or(Type::Text(crate::data::Deps::none()));
                    let child = matches!(tp.base(), Type::Reference(d_nr, _)
                        if self.refuse_child_io("read_file", *d_nr));
                    if !child
                        && let Type::Reference(d_nr, _) = &tp
                        && let Some(field) = Self::first_unserialisable_field(*d_nr, &self.data)
                    {
                        let tname = self.data.def(*d_nr).name().to_string();
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "read_file: '{}' has variable-width field '{}' (text/vector/collection) that binary I/O cannot round-trip; serialise a plain fixed-width struct",
                            tname,
                            field
                        );
                    }
                    self.ensure_io_type(&tp.clone());
                    // Post-2c: honor `as i32` by routing to Parts::Int (4B) when
                    // the alias has size(4).
                    let forced = self.data.forced_size(alias_nr);
                    let id = if let Type::Integer(spec) = &tp
                        && forced == Some(4)
                    {
                        if self.first_pass {
                            u16::MAX
                        } else {
                            // @FR-L-Narrow-Enc — four bytes do not say how they decode, and a
                            // binary read is a decode: through `Parts::Int` a `u32` above
                            // `i32::MAX` came back sign-extended, so a value written to a file
                            // did not survive its own round-trip.
                            self.narrow_io_part(4, spec)
                        }
                    } else if let Type::Integer(IntegerSpec { min, .. }) = &tp
                        && forced == Some(1)
                    {
                        if self.first_pass {
                            u16::MAX
                        } else {
                            self.database.byte(*min, false)
                        }
                    } else if let Type::Integer(IntegerSpec { min, .. }) = &tp
                        && forced == Some(2)
                    {
                        if self.first_pass {
                            u16::MAX
                        } else {
                            self.database.short(*min, false)
                        }
                    } else {
                        self.get_type(&tp)
                    };
                    // Byte width inferred from the cast — reuses the
                    // three-tier resolution that `sizeof(T)` already
                    // uses (parse_size in control.rs): forced_size of
                    // the alias > packed size of a range-constrained
                    // integer > database-allocated size of the base
                    // type.  Variable-width types (text, struct refs
                    // with collection fields) fall back to None and
                    // still require explicit `(n)`.
                    let nat_size = if self.first_pass {
                        Some(0_i64)
                    } else if matches!(tp, Type::Text(_)) {
                        // The four bytes `text` is declared at are its record number, not its
                        // size (loft#3450).
                        None
                    } else if let Some(n) = forced {
                        Some(i64::from(n))
                    } else {
                        let packed = tp.size(false);
                        if packed > 0 {
                            Some(i64::from(packed))
                        } else {
                            // The WIRE width, not the padded store size (@C138).
                            let db_sz = self
                                .database
                                .binary_size(self.data.def(self.data.type_elm(&tp)).known_type())
                                as u16;
                            if db_sz == 0 {
                                None
                            } else {
                                Some(i64::from(db_sz))
                            }
                        }
                    };
                    (tp, id, nat_size)
                } else {
                    let text_tp = Type::Text(crate::data::Deps::none());
                    let id = self.get_type(&text_tp);
                    (text_tp, id, None)
                }
            } else if let Some(hint) = target_hint {
                // No `as T` — use the assignment-LHS type as the cast.
                // `IntegerSpec` carries TWO pieces of width info:
                // (a) `forced_size` (set by `pub type i32 = …size(4)`
                // typedefs — fixed-width regardless of range), and
                // (b) the implicit packed size derived from `min`/`max`
                // (`size(false)` returns 1/2/8 based on range).  The
                // forced size wins: an `i32` field has range covering
                // all 32-bit values which packs to 8, but its forced
                // size is 4.  Falls back to packed when no forced, and
                // to the database-allocated size otherwise.
                let forced_width: Option<u8> = if let Type::Integer(spec) = &hint {
                    spec.forced_size.map(std::num::NonZero::get)
                } else {
                    None
                };
                let nat = if let Some(n) = forced_width {
                    Some(i64::from(n))
                } else {
                    let packed = hint.size(false);
                    if packed > 0 {
                        Some(i64::from(packed))
                    } else {
                        // The WIRE width — the fields walked one after another, as `#write` and
                        // `read_data` lay them out — not the record's size in the store, which
                        // carries `@FR-L-Align`'s padding (@C138).
                        let db_sz = self
                            .database
                            .binary_size(self.data.def(self.data.type_elm(&hint)).known_type())
                            as u16;
                        if db_sz == 0 {
                            None
                        } else {
                            Some(i64::from(db_sz))
                        }
                    }
                };
                let id = if self.first_pass {
                    u16::MAX
                } else if let Type::Integer(spec) = &hint
                    && forced_width == Some(4)
                {
                    // @FR-L-Narrow-Enc — as above: the sign is part of the encoding.
                    self.narrow_io_part(4, spec)
                } else if let Type::Integer(IntegerSpec { min, .. }) = &hint
                    && (forced_width == Some(1) || hint.size(false) == 1)
                {
                    self.database.byte(*min, false)
                } else if let Type::Integer(IntegerSpec { min, .. }) = &hint
                    && (forced_width == Some(2) || hint.size(false) == 2)
                {
                    self.database.short(*min, false)
                } else {
                    self.get_type(&hint)
                };
                (hint, id, nat)
            } else {
                let text_tp = Type::Text(crate::data::Deps::none());
                let id = self.get_type(&text_tp);
                (text_tp, id, None)
            };
            // W3/W4 (@PLN47): `get_type` folds `character` to `integer` (an
            // 8-byte read that mismatched the 4-byte native path and crashed
            // the interp read) and has no `boolean` arm at all (`u16::MAX` →
            // an out-of-bounds type index).  Both are fixed-width base types;
            // route them to their own db type so interp and native agree.
            let db_tp = self.io_scalar_db_tp(&read_type).unwrap_or(db_tp);
            let db_tp = self.checked_io_db_tp(db_tp, &read_type, "f#read");
            // Resolve the final size expression: explicit `(n)` wins;
            // otherwise inferred from the cast type.  Bare `f#read`
            // with no `as T` or with a variable-width cast (`as text`)
            // is a parse error.
            if has_explicit_size {
                self.refuse_read_size(var_nr, &written_type, &read_type, inferred_size, &n_code);
            }
            if !has_explicit_size {
                if let Some(n) = inferred_size {
                    n_code = Value::Int(n as i32);
                } else if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "f#read without (size) requires a fixed-width 'as <type>' cast (i32, u8, u16, integer, single, float, ...)"
                    );
                    n_code = Value::Int(0);
                }
            }
            // W8 (@PLN47): `f#read(N) as vector<T>` reads N *bytes* (the shipped
            // convention — callers pass the byte length: `f#read(24)` for three
            // 8-byte elements, GLB-style).  A literal N that is not a whole
            // multiple of the element width silently yields a truncated vector
            // (`f#read(3)` of 8-byte integers → 0 elements) — the silent-data-
            // loss class this plan targets — so warn at the misuse site.
            if !self.first_pass
                && matches!(read_type, Type::Vector(_, _))
                && let Value::Int(n) = n_code
            {
                // The element's WIRE width, not its padded stride in the store (@C138).
                let elem = self.database.binary_size(self.database.content(db_tp)) as i32;
                if elem > 1 && n % elem != 0 {
                    diagnostic!(
                        self.lexer,
                        Level::Warning,
                        code = "read-size-not-element-multiple",
                        "f#read({n}) as vector<T> counts BYTES, and {n} is not a multiple of \
                         the {elem}-byte element width; this drops the trailing {} byte(s) \
                         and reads {} element(s)",
                        n % elem,
                        n / elem
                    );
                    self.lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Mechanical,
                        title: format!("pass the byte length — `element_count * {elem}`"),
                        condition: None,
                        edit: None,
                        concept: "file I/O",
                        concept_ref: "@F40",
                    });
                }
            }
            // loft#899 — a `vector<T>` read builds its result in a temp DECLARED
            // here, from the `as` cast type, with no assignment behind it.  Every
            // other vector local gets its `main_vector<T>` wrapper registered by
            // the assignment path (`Parser::change_var_type`); this temp reaches
            // none of them, so without this the wrapper does not exist and
            // `gen_set_first_vector_null` emits `OpDatabase(db_tp = u16::MAX)`.
            // The store is then created with no type at all, so its header is the
            // wrong width: `f#read(8) as vector<single>` answered length 1 and
            // yielded the SECOND element alone.  It only ever surfaced when
            // nothing ELSE in the file declared a `vector<T>` local, which is what
            // made an unrelated declaration elsewhere change what a read returns.
            if let Type::Vector(elm, _) = &read_type {
                let elm = (**elm).clone();
                self.data.vector_def(&mut self.lexer, &elm);
            }
            let mut ls = Vec::new();
            let temp_var = if let Type::Text(_) = read_type {
                self.vars.work_text(&mut self.lexer)
            } else if !self.first_pass && matches!(read_type, Type::Reference(_, _)) {
                // W9 (@PLN47): a struct read yields an OWNED heap record.  Its
                // slot must hold a real record (OpDatabase) so OpReadFile's
                // per-field write lands in storage, not the null-sentinel slot
                // (store u16::MAX → panic).  The block's value (`t`) is
                // `PutRef`-aliased into the assignment LHS (which is empty-dep,
                // i.e. it ADOPTS the store).
                let t = self.vars.unique("read", &read_type, &mut self.lexer);
                ls.push(v_set(t, Value::Null));
                ls.push(self.cl("OpDatabase", &[Value::Var(t), Value::Int(i32::from(db_tp))]));
                t
            } else {
                let t = self.vars.unique("read", &read_type, &mut self.lexer);
                ls.push(v_set(t, self.null(&read_type)));
                t
            };
            let var_ref = self.cl("OpCreateStack", &[Value::Var(temp_var)]);
            ls.push(self.cl(
                "OpReadFile",
                &[
                    Value::Var(var_nr),
                    var_ref,
                    n_code,
                    Value::Int(i32::from(db_tp)),
                ],
            ));
            ls.push(Value::Var(temp_var));
            *code = v_block(ls, read_type.clone(), "reading file");
            *t = read_type;
        } else {
            if !self.first_pass {
                diagnostic!(self.lexer, Level::Error, "Unknown # operation on File");
            }
            *t = Type::Unknown(0);
        }
    }

    /// loft#753 — is `tp` a `File` handle, INCLUDING one reached through a `&`
    /// parameter?  A `&File` is `RefVar(Reference(File))`, and codegen already
    /// dereferences such a slot (`OpVarRef` + `OpGetStackRef`), so every File
    /// operation works through it once this says yes.  While it said no, the
    /// three sites that ask — `+=`, the `#` attribute surface, and field
    /// assignment — each fell through to the GENERIC code and reported what
    /// that code saw: `f#read` became "Unknown loop attribute '#f'", `f += v`
    /// became "No matching operator 'Add' on '&File' and '&File'".  `File` was
    /// the only type whose `&` form was special, so the wall read as "I wrote
    /// it wrong" and was walked around rather than reported.
    ///
    /// The peel lives here, in the ONE predicate both callers share, rather
    /// than at any single question site, so no two guards decide the question
    /// apart, one peeling and the other not.
    pub(crate) fn is_file_var_type(&self, tp: &Type) -> bool {
        let file_def = self.data.def_nr("File");
        matches!(tp.peel_link(), Type::Reference(d, _) if *d == file_def)
    }

    /// The schema type a binary-I/O slot of `width` bytes serialises through, for a value
    /// whose declared range is `spec`.
    ///
    /// @FR-L-Narrow-Enc — a width does not say how its bytes decode, and `read_data` /
    /// `write_data` dispatch on the `Parts` this returns.  The 1- and 2-byte widths already
    /// zero-extend a non-negative range (their readers test `from < 0`), so only the 4-byte
    /// width needed the choice made explicitly; it comes from the same `NarrowIntKind` the
    /// field and element paths use, so a `u32` written to a file reads back as itself.
    fn narrow_io_part(&mut self, width: u8, spec: &IntegerSpec) -> u16 {
        crate::data::NarrowIntKind::of(width, false, false, spec.unsigned_wide())
            .part(&mut self.database, spec.min, false)
            .unwrap_or_else(|| self.database.name("integer"))
    }

    /// Ensure byte/short integer types used in file I/O are registered in the database.
    pub(crate) fn ensure_io_type(&mut self, t: &Type) {
        match t {
            Type::Integer(IntegerSpec { min, .. }) => match t.size(false) {
                1 => {
                    self.database.byte(*min, false);
                }
                2 => {
                    self.database.short(*min, false);
                }
                _ => {}
            },
            Type::Vector(tp, _) => {
                let tp = tp.clone();
                self.ensure_io_type(&tp);
            }
            _ => {}
        }
    }

    /// Return the name of the first field in `d_nr` that binary file I/O cannot
    /// serialise, or `None` when every field is fixed-width.
    ///
    /// `f += s` / `f#read as S` walk a struct field-by-field with a FIXED byte
    /// width per field (no length prefix), so any variable-width field breaks the
    /// round-trip: a `text`/`vector` field writes payload bytes the fixed-width
    /// read can't locate (W10 — it read past the record and panicked), and the
    /// collection kinds (sorted/index/hash/spatial) hold store-internal pointers
    /// that don't serialise at all.  Nested plain structs ARE fixed-width and
    /// round-trip (W11), so recurse into them — reporting the offending field as
    /// `outer.inner`.  Callers emit a compile-time error when this returns `Some`.
    /// `@FR-L-OutOfLine` — the first field of `d_nr` (or of a struct it embeds) that is a
    /// CHILD record: binary I/O writes a record's fixed bytes, and a child is a record of its
    /// own, as deep as the data, so a type holding one has no byte layout to write.
    fn first_child_field(d_nr: u32, data: &super::Data) -> Option<String> {
        let mut seen = Vec::new();
        let mut work = vec![(d_nr, String::new())];
        while let Some((d, path)) = work.pop() {
            if seen.contains(&d) {
                continue;
            }
            seen.push(d);
            for (a_nr, a) in data.def(d).attributes().iter().enumerate() {
                let name = if path.is_empty() {
                    a.name.clone()
                } else {
                    format!("{path}.{}", a.name)
                };
                if data.field_is_out_of_line(d, a_nr) {
                    return Some(name);
                }
                if let Type::Reference(inner, _) = a.typedef.base() {
                    work.push((*inner, name));
                }
            }
        }
        None
    }

    /// Refuse binary I/O of a type holding a child record (`first_child_field`), naming the
    /// field and the text form that does round-trip it.  Whether it refused.
    fn refuse_child_io(&mut self, op: &str, d_nr: u32) -> bool {
        let Some(field) = Self::first_child_field(d_nr, &self.data) else {
            return false;
        };
        let name = self.data.def(d_nr).name().to_string();
        diagnostic!(
            self.lexer,
            Level::Error,
            "{op}: '{name}' holds a field of its own type, '{field}', and binary I/O writes only \
             fixed-width records — a tree has no fixed width; write it as text instead \
             (`f += \"{{v:j}}\"`, read back with `text as {name}`)"
        );
        true
    }

    fn first_unserialisable_field(d_nr: u32, data: &super::Data) -> Option<String> {
        Self::first_unserialisable_field_rec(d_nr, data, &mut Vec::new())
    }

    fn first_unserialisable_field_rec(
        d_nr: u32,
        data: &super::Data,
        seen: &mut Vec<u32>,
    ) -> Option<String> {
        // Guard against a (pointer-mediated) type cycle so recursion terminates.
        if seen.contains(&d_nr) {
            return None;
        }
        seen.push(d_nr);
        for a in data.def(d_nr).attributes() {
            match &a.typedef {
                Type::Sorted(..)
                | Type::Index(..)
                | Type::Hash(..)
                | Type::Radix(..)
                | Type::Trie(..)
                | Type::Text(_)
                | Type::Vector(..) => return Some(a.name.clone()),
                Type::Reference(inner, _) => {
                    if let Some(f) = Self::first_unserialisable_field_rec(*inner, data, seen) {
                        return Some(format!("{}.{}", a.name, f));
                    }
                }
                _ => {}
            }
        }
        seen.pop();
        None
    }

    /// Binary db type for a scalar file operand whose `get_type` mapping is
    /// wrong for I/O: `character` (folded to 8-byte `integer`) and `boolean`
    /// (no `get_type` arm → `u16::MAX`).  Returns their fixed-width base type
    /// (`character` = 4 bytes, `boolean` = 1 byte); `None` for every other type,
    /// which keeps its existing `get_type` routing.  Yields `None` in the first
    /// pass, where db types are not yet registered.
    fn io_scalar_db_tp(&self, t: &Type) -> Option<u16> {
        if self.first_pass {
            return None;
        }
        match t.base() {
            Type::Character => Some(self.database.name("character")),
            Type::Boolean => Some(self.database.name("boolean")),
            _ => None,
        }
    }

    /// The db type a file read/write is about to bake into its op, checked.
    ///
    /// `u16::MAX` is `get_type`'s "I have no arm for this type" answer, and the
    /// I/O ops index `Stores::types` with what they are given: on the
    /// interpreter that is `index out of bounds: the len is N but the index is
    /// 65535`, and on `--native` an unsatisfied `FileVal` bound reported against
    /// generated Rust the author never wrote (loft#708).  Both said the wrong
    /// thing about a program whose only fault is naming a type binary I/O
    /// cannot serialise — `f += (1, 2)`.
    ///
    /// Refusing here, where the constant is minted, covers every such type at
    /// once: `boolean`, `character` and `vector<T>` each arrived as their own
    /// crash and were fixed one at a time, and the next `Type` variant would
    /// have arrived the same way.  The substituted type keeps the IR walkable
    /// for the rest of the parse; the error has already failed the compile.
    fn checked_io_db_tp(&mut self, db_tp: u16, tp: &Type, op: &str) -> u16 {
        if self.first_pass || db_tp != u16::MAX {
            return db_tp;
        }
        let name = tp.source_name(&self.data);
        diagnostic!(
            self.lexer,
            Level::Error,
            "{op}: '{name}' has no byte layout, so it cannot be written to or read \
             from a file; use a number, `character`, `boolean`, `text`, a vector \
             of those, or a struct whose fields are all fixed-width",
        );
        self.database.name("integer")
    }

    pub(crate) fn write_to_file(
        &mut self,
        file_var: Value,
        val: Value,
        val_type: &Type,
        cast_alias: u32,
    ) -> Value {
        if let Type::Reference(d_nr, _) = val_type.base()
            && self.refuse_child_io("write_file", *d_nr)
        {
            return Value::Null;
        }
        if let Type::Reference(d_nr, _) = val_type
            && let Some(field) = Self::first_unserialisable_field(*d_nr, &self.data)
        {
            let type_name = self.data.def(*d_nr).name().to_string();
            diagnostic!(
                self.lexer,
                Level::Error,
                "write_file: '{}' has variable-width field '{}' (text/vector/collection) that binary I/O cannot round-trip; serialise a plain fixed-width struct",
                type_name,
                field
            );
            return Value::Null;
        }
        let val_type_clone = val_type.clone();
        self.ensure_io_type(&val_type_clone);
        // Post-2c: if the value was written as `… as <alias>` and the alias
        // has size(N), narrow the serialisation to the alias's db type.
        let db_tp = if let Type::Integer(spec) = val_type
            && let Some(n) = self.data.forced_size(cast_alias)
        {
            let min = &spec.min;
            if self.first_pass {
                u16::MAX
            } else {
                match n {
                    1 => self.database.byte(*min, false),
                    2 => self.database.short(*min, false),
                    // @FR-L-Narrow-Enc — the WRITE has to agree with the read above about
                    // which four-byte encoding this is.
                    4 => self.narrow_io_part(4, spec),
                    _ => self.get_type(val_type),
                }
            }
        } else {
            // Post-2c lint: a bare `f += <integer>` writes 8 bytes.  For
            // binary file formats (BigEndian / LittleEndian) that silently
            // breaks record alignment with older specs that assumed i32;
            // for text files 8 bytes of decimal is fine.  We can't tell
            // the file format at parse time, so warn generically — the
            // user silences the lint by writing `f += x as i32` (or the
            // correct byte-width alias).  Skip on the stdlib (`!self.default`)
            // and on explicit `as integer` (full 8-byte) where `cast_alias`
            // is the integer base — those are intentional wide writes.
            if !self.first_pass
                && !self.default
                && matches!(val_type, Type::Integer(_))
                && cast_alias == u32::MAX
            {
                diagnostic!(
                    self.lexer,
                    Level::Warning,
                    code = "file-write-width",
                    "`f += <integer>` without a width cast writes 8 bytes, and a binary \
                     file (BigEndian / LittleEndian) usually wants an exact width"
                );
                self.lexer.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Conditional,
                    title: "cast to the width you mean (`as i32`, `as u8`, …)".to_string(),
                    condition: Some(
                        "8 bytes is not the record width the reader expects — `as integer` \
                         says the 8-byte write is deliberate"
                            .to_string(),
                    ),
                    edit: None,
                    concept: "file I/O",
                    concept_ref: "@F40",
                });
            }
            self.get_type(val_type)
        };
        // W3/W4 (@PLN47): route `character`/`boolean` to their fixed-width base
        // type (see `f#read`'s matching override) so the write width matches the
        // read and both backends agree.
        let db_tp = self.io_scalar_db_tp(val_type).unwrap_or(db_tp);
        let db_tp = self.checked_io_db_tp(db_tp, val_type, "write_file");
        let temp_var = self.vars.unique("wf", val_type, &mut self.lexer);
        self.vars.depend_on_all(temp_var, &val_type.depend());
        let assign = v_set(temp_var, val);
        let var_ref = self.cl("OpCreateStack", &[Value::Var(temp_var)]);
        let write = self.cl(
            "OpWriteFile",
            &[file_var, var_ref, Value::Int(i32::from(db_tp))],
        );
        Value::Insert(vec![assign, write])
    }

    /// @C157 — the one enum among `variant_enums` (the enums owning a variant of some name) that
    /// this file can name, which a bare variant with no type context then belongs to; `None`
    /// when the file sees none of them or more than one.  An instance of a generic enum
    /// (`Slot<integer>`) never qualifies: which `T` is meant comes only from the context.
    /// Do all of `variant_enums` belong to ONE generic declaration — its template and its
    /// instances?  Then a bare variant name means that declaration's variant, at whichever
    /// instance its context names; with no context there is none to choose, and an empty list
    /// or a plain enum answers no.
    fn one_generic_declaration(&self, variant_enums: &[u32]) -> bool {
        let root = |e: u32| {
            let i = self.data.def(e).instance_of;
            if i == u32::MAX { e } else { i }
        };
        let Some(&first) = variant_enums.first() else {
            return false;
        };
        let r = root(first);
        self.data.def_type(r) == DefType::TypeTemplate
            && variant_enums.iter().all(|&e| root(e) == r)
    }

    fn sole_visible_variant_enum(&self, variant_enums: &[u32]) -> Option<u32> {
        let mut found = None;
        for &e_nr in variant_enums {
            let name = self.data.def(e_nr).name();
            if name.contains('<') {
                return None;
            }
            // What this file's own lookup reaches: its definitions, its imports, the stdlib.
            if self.data.def_nr(name) != e_nr {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some(e_nr);
        }
        found
    }

    /// @PLN22 Phase 1 — emit the VALUE of `enum_nr`'s variant `variant_name`,
    /// resolved within that enum (so a name two enums share picks the right one).
    /// A plain enum yields the discriminant (`attr_value`); a MIXED struct-enum's
    /// unit variant yields a freshly-allocated DbRef record with the discriminant
    /// at offset 0 (the B2-runtime form) — never a bare `u8` into a DbRef slot.
    /// Returns the enum's value type.  The single emitter every variant-value
    /// resolution site routes through (context branches + the qualified path).
    pub(crate) fn emit_variant_value(
        &mut self,
        enum_nr: u32,
        variant_name: &str,
        code: &mut Value,
    ) -> Type {
        let ret = self.data.def(enum_nr).returned().clone();
        let variant_nr = self.data.variant_of(enum_nr, variant_name);
        // @PLN165 D8 — a unit variant of an OPEN instance (`Hole` in a template returning
        // `Slot<T>`) has no layout: built by each monomorph, as a literal of one is.
        if variant_nr != u32::MAX && self.data.is_open_instance(variant_nr) {
            let pos = *self.lexer.pos();
            *code = v_block(
                vec![
                    Value::Int(variant_nr as i32),
                    self.site_file(pos.file.as_str()),
                    Value::Int(pos.line as i32),
                ],
                ret.clone(),
                Self::TV_OBJECT,
            );
            return ret;
        }
        if matches!(ret, Type::Enum(_, true, _))
            && !self.first_pass
            && variant_nr != u32::MAX
            && self.data.def(variant_nr).known_type() != u16::MAX
        {
            // Mixed struct-enum unit variant: allocate a record + set the
            // discriminant, mirroring the struct-variant construction path.
            let w = self.vars.work_refs(&ret, &mut self.lexer);
            let known_type = i32::from(self.data.def(variant_nr).known_type());
            let mut list = vec![
                v_set(w, Value::Null),
                self.cl("OpDatabase", &[Value::Var(w), Value::Int(known_type)]),
            ];
            self.object_init(
                &mut list,
                variant_nr,
                0,
                &Value::Var(w),
                &HashSet::new(),
                &HashSet::new(),
            );
            list.push(Value::Var(w));
            // #394 — `w` is a NORMAL work-ref (freed at scope end), NOT skip_free.
            // A `skip_free` here assumed the consumer ALIASES w's store (the `x = B`
            // case, where the assignment transfers ownership to the LHS).  But every
            // DEEP-COPY consumer — a vector literal/element, a struct field, a fn
            // arg, a nested vector — copies the record and orphans w, so skip_free
            // leaked w's store (bounded, one per construction site).  Aligning with
            // the struct-construct path (`parse_object`, also a plain work-ref): the
            // ownership-transfer logic already claims w for the alias / return
            // consumers, and copy consumers free it at scope end — no double-free.
            // The block names the work-ref it fills, as `parse_object`'s `Object` block does:
            // that dep is how a call site finds the literal's owner and hoists it out of an
            // argument (`Scopes::inline_built_borrow_source`) — without it the call's witness
            // set read incomplete and the callee's fresh answer was freed by nobody (loft#2385).
            *code = v_block(
                list,
                Type::Enum(enum_nr, true, crate::data::Deps::frame1(w)),
                "EnumUnitLit",
            );
            return ret;
        }
        if let Some(a_nr) = self.data.variant_attr(enum_nr, variant_name) {
            *code = self.data.attr_value(enum_nr, a_nr);
        }
        ret
    }

    /// Re-point a pasted text constant's build buffer at a fresh buffer owned by the
    /// function doing the pasting.
    ///
    /// A file-scope constant is stored as IR and PASTED at every reference.  A text
    /// initialiser builds its value in place in ONE buffer, held as a variable number
    /// that only means what it says in the file-scope table where the constant was
    /// parsed.  Pasted into a function that number names something else: inside a
    /// formatted string it lands on the format's own `__work_N`, so the block cleared
    /// the text being built — `"[{B}]"` for `B = "x" + "y"` printed `xyxy]`, the `[`
    /// gone and the value appended to itself — and past the end of the table it
    /// panicked the parser instead.
    ///
    /// The declaration already refused any block this cannot re-point
    /// (`constant_block_is_rebindable`), so the rewrite is total.  The buffer is minted
    /// on BOTH passes: the work-buffer counter has to advance identically, or pass 2
    /// numbers every later buffer differently from pass 1.
    fn rebind_constant_buffer(&mut self, mut code: Value, mut tp: Type) -> (Value, Type) {
        let fresh = self.vars.work_text(&mut self.lexer);
        crate::parser::definitions::visit_constant_vars(&mut code, &mut |v| *v = fresh);
        // The type names the same buffer (`text["b"]`), so it has to move with it: a dep
        // still pointing at the declaration's numbering makes the text-return path
        // promote a variable this function does not have.
        if let Type::Text(deps) = &mut tp
            && !deps.is_empty()
        {
            *deps = crate::data::Deps::frame1(fresh);
        }
        (code, tp)
    }

    /// Whether a stored constant's IR carries the file-scope "no slot" sentinel.
    ///
    /// `create_var` answers `u16::MAX` when there is no frame to allocate in, which is
    /// every file-scope initialiser, so a name it could not resolve reads back as
    /// `Var(u16::MAX)` rather than as a missing definition.
    ///
    /// The sentinel alone does not mean "unresolved" — a struct-valued constant needs a
    /// work slot to build its record and gets the same answer for an entirely different
    /// reason.  The caller supplies the rest of the question.
    ///
    /// Takes `&mut` and rewrites nothing: `visit_constant_vars` is the exhaustive walker,
    /// and a read-only twin of it would be a second list of the same facts.
    pub(super) fn constant_carries_no_slot(code: &mut Value) -> bool {
        let mut sentinel = false;
        crate::parser::definitions::visit_constant_vars(code, &mut |v| {
            if *v == u16::MAX {
                sentinel = true;
            }
        });
        sentinel
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_constant_value(
        &mut self,
        code: &mut Value,
        source: u16,
        name: &str,
        name_pos: &Position,
        qualifier_enum: u32,
    ) -> Type {
        let mut t;
        let mut d_nr = if source == u16::MAX {
            // `(G-Gen)` — inside a generic header the spelling names THAT header's type
            // variable, in a value position as much as in a type one.
            self.def_nr_in_scope(name)
        } else {
            self.data.source_nr(source, name)
        };
        // (A qualified value, `Colour.Green`, names its type as a construction does.)
        let names_a_type = self.lexer.peek_token("{")
            || (name.starts_with(char::is_uppercase)
                && (self.lexer.peek_token(".") || self.lexer.peek_token("::"))
                && !self
                    .vars
                    .name_exists(crate::variables::VarName::written(name)));
        if d_nr == u32::MAX && source == u16::MAX && names_a_type {
            d_nr = self.importer_type(name);
        }
        // @PLN22 Phase 1 — a qualified `Enum::Variant` resolves WITHIN the
        // qualifier enum via the variant_of chokepoint, NOT the first-wins flat
        // key (which may point at a different enum's same-named variant).
        if qualifier_enum != u32::MAX {
            d_nr = self.data.variant_of(qualifier_enum, name);
        }
        // `Tree.Leaf` — a GENERIC enum's template followed by `.` and one of its variants
        // (loft-lang/plans#202 P8).  The plain enum's dot road reads `Color` as its TYPE and
        // `.Red` as a member of it; a template has no enum type to carry that, so the name
        // answered no type and the member read failed as "Unknown type null".  Qualify the
        // variant with the template and resolve it below, where the target names the instance.
        if qualifier_enum == u32::MAX
            && d_nr != u32::MAX
            && self.data.def_type(d_nr) == DefType::TypeTemplate
            && self.lexer.peek_token(".")
        {
            let link = self.lexer.link();
            self.lexer.cont();
            if let Some(vname) = self.lexer.has_identifier()
                && self.data.variant_of(d_nr, &vname) != u32::MAX
            {
                return self.parse_constant_value(code, source, &vname, name_pos, d_nr);
            }
            self.lexer.revert(link);
        }
        // @PLN22 Phase 1 — a library-qualified `lib::Variant` falls back to the
        // variant_in_source chokepoint.  Harmless for non-variant `lib::name`
        // (no enum has the variant → MAX → falls through).
        if d_nr == u32::MAX && source != u16::MAX {
            d_nr = self.data.variant_in_source(source, name);
        }
        // loft#788 — THE bare-name chokepoint: `source == MAX` is exactly "the
        // author wrote the name with nothing in front of it", which is the only
        // spelling an ambiguity can bite. A qualified `pkg::Name` took the other
        // branch above and says which package it means.
        if source == u16::MAX && qualifier_enum == u32::MAX {
            self.refuse_ambiguous_import(name, d_nr);
        }
        // #493 — a QUALIFIED `Enum::UnknownVariant` (a typo like `Color::Bleu`)
        // that resolves to no variant: recover as a null enum value.  Without
        // this `code` keeps the caller's default (the assignment target itself),
        // so `c = Color::Bleu` lowered to `c = c` — a first-Set self-reference
        // that reads an uninitialised slot (a garbage DbRef under a normal build,
        // a codegen self-ref assert under debug-assertions).  A `{`-construction
        // keeps resolving below (a struct-variant literal).
        if qualifier_enum != u32::MAX && d_nr == u32::MAX && !self.lexer.peek_token("{") {
            // A typo like `Color::Bleu` still recovers as null (below) but must
            // also REPORT: silently nulling an unknown variant hid the typo
            // (exit 0, `null` printed).  Emit once, on pass 2, with an
            // enum-scoped suggestion — variants live in the enum's attributes,
            // so `suggest_field_name` finds them (same source the `.`-access
            // path already suggests from).
            if !self.first_pass {
                let enum_name = self.data.def(qualifier_enum).name().to_string();
                if let Some(s) = self.suggest_field_name(qualifier_enum, name) {
                    diagnostic_at!(
                        self.lexer,
                        name_pos,
                        Level::Error,
                        "unknown variant {enum_name}::{name} — did you mean '{s}'?"
                    );
                } else {
                    diagnostic_at!(
                        self.lexer,
                        name_pos,
                        Level::Error,
                        "unknown variant {enum_name}::{name}"
                    );
                }
            }
            *code = Value::Null;
            return self.data.def(qualifier_enum).returned().clone();
        }
        // @PLN22 Phase 1 — a BARE variant used as a VALUE (not qualified, not a
        // `{ … }` construction) resolves ONLY via context: defer to parse_var's
        // context branches, which resolve it against the expected enum or error
        // if none is in scope.  So `s = Red` with no type context is an error
        // even when `Red` is currently unique — adding a second enum with that
        // variant name can never silently re-point an existing bare assignment.
        // A following `{` is a struct-variant CONSTRUCTION (`Circle { … }`) and
        // keeps resolving below, as does an `Enum::`/`lib::` qualified value.
        if d_nr != u32::MAX
            && source == u16::MAX
            && qualifier_enum == u32::MAX
            && self.data.def_type(d_nr) == DefType::EnumValue
            && !self.lexer.peek_token("{")
        {
            return Type::Null;
        }
        // A forward / cross-package type reference earlier in the body (an
        // `-> Cell` return type or a `c: Cell` annotation parsed above `struct
        // Cell`) registers an `Unknown` STUB def for the name.  For dispatch
        // here that stub is not yet a real type, so treat it like a never-seen
        // name: fall through to the construction-deferral branch below (consume
        // the `{ … }`, return Unknown) instead of the struct path, which would
        // mis-handle the stub and desync the parser into a spurious "Expect
        // token ;".  The stub upgrades to the real struct after this pass, so
        // pass-2 sees a concrete `DefType::Struct` here and builds for real.
        // @F46 — an alias IS the type it names, "anywhere one works the other does too", and a
        // construction is one of those places: `type Point = Pt; Point { x: 4 }` builds a `Pt`.
        // The alias's def is `DefType::Type`, which the construction below never looked
        // through, so the `{` was left in the stream as `Expect token ;`.  Redirected to the
        // struct (or record variant) the alias resolves to; an alias whose target is still a
        // forward stub on pass 1 lands on the stub and defers exactly as that name would.
        if d_nr != u32::MAX
            && self.data.def_type(d_nr) == DefType::Type
            && self.lexer.peek_token("{")
            && let Type::Reference(target, _) | Type::Unknown(target) =
                self.data.def(d_nr).returned().base()
            && matches!(
                self.data.def_type(*target),
                DefType::Struct | DefType::EnumValue | DefType::Unknown
            )
        {
            d_nr = *target;
        }
        if d_nr != u32::MAX && matches!(self.data.def_type(d_nr), DefType::Unknown) {
            d_nr = u32::MAX;
        }
        // @PLN165 D3/D4 — a literal of a generic struct names the INSTANCE it builds: the one
        // the expected type (a binding's annotation, a parameter) is, as `v: vector<integer> =
        // []` takes its element type from the annotation, or else the one its field values
        // bind.
        // The template a literal of `d_nr` is an instance of: a generic struct's own, or — for
        // a VARIANT of a generic enum (@PLN165 D8) — its enum's, the payload being the
        // variant's fields.
        let literal_template = if d_nr == u32::MAX {
            u32::MAX
        } else if self.data.def_type(d_nr) == DefType::TypeTemplate {
            d_nr
        } else if self.data.is_template_part(d_nr) {
            self.data.def(d_nr).parent
        } else if let Some(parent) = self.open_variant_parent(d_nr) {
            // Inside a template an expected `Slot<T>` resolves the name to its OPEN instance's
            // variant, which has no layout: the literal is the template's, deferred to each
            // monomorph.  A closed instance's variant is already the literal's own.
            self.data.def(parent).instance_of
        } else {
            u32::MAX
        };
        if literal_template != u32::MAX && self.lexer.peek_token("{") {
            let template = literal_template;
            // An OPEN expected instance (`Box<T>`) is the literal's own only inside the
            // template that names it; a call's argument reaching a generic `f(b: Box<T>)` is
            // expected as the parameter's open instance, and infers from its values instead.
            let in_template =
                self.context != u32::MAX && self.data.def_type(self.context) == DefType::Generic;
            let expected = match self.expected.base() {
                Type::Reference(inst, _) | Type::Enum(inst, _, _)
                    if self.data.def(*inst).instance_of == template
                        && (in_template || !self.data.is_open_instance(*inst)) =>
                {
                    *inst
                }
                _ => u32::MAX,
            };
            let Some(inst) = self.literal_instance(d_nr, template, name_pos, expected) else {
                return if self.first_pass {
                    Type::Unknown(0)
                } else {
                    Type::Never
                };
            };
            // An instance taken from the binding's type was not named through `instance_def`.
            self.check_named_instance(inst);
            // @PLN165 D5 — an open instance has no layout: its literal is deferred to each
            // monomorph (`Parser::TV_OBJECT`) — a variant's literal as the open instance's
            // variant of that name (D8).
            if self.data.is_open_instance(inst) {
                let target = if template == d_nr {
                    inst
                } else {
                    self.data.variant_of(inst, name)
                };
                return self.open_literal(target, code);
            }
            // The expected instance never passed `instance_def` here; one whose layout waited
            // for pass 2 (a field naming a generic struct declared below) is laid out now.
            self.lay_out_instance(inst);
            d_nr = if template == d_nr {
                inst
            } else {
                // The instance's own variant of that name.
                for v in self.data.children_of(inst).collect::<Vec<_>>() {
                    self.lay_out_instance(v);
                }
                self.data.variant_of(inst, name)
            };
        }
        // A UNIT variant of a generic enum, QUALIFIED (`Tree.Leaf`): its instance comes from the
        // target, as a literal's does above — the template's own variant has no layout, and
        // left as the value it reached the binding as "Unknown type null" (loft-lang/plans#202
        // P8).  With no target the refusal names the typed-target cure; the bare spelling keeps
        // its own road.
        if literal_template != u32::MAX
            && qualifier_enum != u32::MAX
            && d_nr != u32::MAX
            && self.data.def_type(d_nr) == DefType::EnumValue
            && !self.lexer.peek_token("{")
        {
            let template = literal_template;
            let in_template =
                self.context != u32::MAX && self.data.def_type(self.context) == DefType::Generic;
            let expected = match self.expected.base() {
                Type::Reference(inst, _) | Type::Enum(inst, _, _)
                    if self.data.def(*inst).instance_of == template
                        && (in_template || !self.data.is_open_instance(*inst)) =>
                {
                    *inst
                }
                _ => u32::MAX,
            };
            if expected == u32::MAX {
                if !self.first_pass {
                    let declared = self.data.def(template).name().to_string();
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`{declared}.{name}` is a variant of a generic enum, whose type arguments \
                         come from the target — bind it to a typed local (`x: {declared}<…> = \
                         {name}`) or pass it where a `{declared}<…>` is expected"
                    );
                }
                // Recover as the `::` road's unknown variant does (#493): a null value typed
                // as the enum, so a read of it afterwards is an ordinary error — a `Never`
                // here met the two-pass contract's refusal.
                *code = Value::Null;
                return self.data.def(template).returned().clone();
            }
            if !self.data.is_open_instance(expected) {
                self.lay_out_instance(expected);
                for v in self.data.children_of(expected).collect::<Vec<_>>() {
                    self.lay_out_instance(v);
                }
            }
            d_nr = self.data.variant_of(expected, name);
        }
        if d_nr != u32::MAX {
            self.data.def_used(d_nr);
            t = self.data.def(d_nr).returned().clone();
            if self.data.def_type(d_nr) == DefType::Function {
                t = Type::Routine(d_nr);
            } else if self.is_whole_enum_copy(d_nr) {
                let tp = self.parse_object(d_nr, code);
                if tp != Type::Unknown(0) {
                    return tp;
                }
            } else if matches!(
                self.data.def_type(d_nr),
                DefType::Struct | DefType::EnumValue
            ) && !matches!(self.data.def(d_nr).returned(), Type::Enum(_, false, _))
            {
                if self.lexer.peek_token("{") {
                    let tp = self.parse_object(d_nr, code);
                    if tp != Type::Unknown(0) {
                        return tp;
                    }
                } else if self.lexer.peek_token(".") {
                    self.lexer.cont();
                    if self.lexer.has_keyword("parse") {
                        return self.parse_type_parse(d_nr, code);
                    }
                }
            // Type.parse() for struct-enums.  Must not consume the
            // "." unless "parse" follows — `Enum.Variant` is a qualified
            // variant reference, not a method call.  Save a link and
            // revert if "parse" doesn't follow.
            } else if self.data.def_type(d_nr) == DefType::Enum
                && matches!(self.data.def(d_nr).returned(), Type::Enum(_, true, _))
                && self.lexer.peek_token(".")
            {
                let link = self.lexer.link();
                self.lexer.cont();
                if self.lexer.has_keyword("parse") {
                    return self.parse_type_parse(d_nr, code);
                }
                self.lexer.revert(link);
            } else if self.data.def_type(d_nr) == DefType::Constant {
                let mut const_code = self.data.body(d_nr).code().clone();
                let const_tp = self.data.def(d_nr).returned().clone();
                self.read_untyped_constant = self.first_pass && const_tp.has_unknown();
                // loft#962 — a constant reached before pass 2 has re-read its own
                // declaration still holds pass 1's answer, and pass 1 resolves names
                // against an incomplete table.  `create_var` has no frame at file scope,
                // so a name it could not find left `Var(u16::MAX)` behind, and pasting
                // that panicked the variable allocator at `index 65535` — one file away
                // from the constant that failed, with the caret on an unrelated function.
                // Refuse it here, the only site that knows a paste is about to happen.
                //
                // Three conditions, and the last two are what keep it off working code:
                //
                // * pass 2 — on pass 1 the sentinel is the expected forward-reference
                //   stub, and the declaration has not been re-read yet either way;
                // * the use is textually ABOVE the declaration in the same file.  That is
                //   precisely the window the pass-2 re-store cannot reach, and it is the
                //   sentence the message says.  Without it this fired on a struct-valued
                //   constant used normally: `POINT_NONE = Point { x: 1 };` needs a work
                //   slot to build the record and file scope has none, so `Var(u16::MAX)`
                //   is what that initialiser legitimately holds;
                // * not a `Reference` — that struct-valued kind is refused at the
                //   declaration with a message that names the real limitation, and one
                //   rule keeps one home.
                let decl_pos = *self.data.def(d_nr).position();
                let use_pos = self.lexer.pos();
                let reads_above_its_declaration = use_pos.file == decl_pos.file
                    && (use_pos.line, use_pos.pos) < (decl_pos.line, decl_pos.pos);
                if !self.first_pass
                    && reads_above_its_declaration
                    && !matches!(const_tp.base(), Type::Reference(_, _))
                    && Self::constant_carries_no_slot(&mut const_code)
                {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "constant '{name}' is read here, above its declaration at \
                         {decl_pos}, and that declaration reads a name of its own that is \
                         only known later — move `{name}`'s declaration above this use"
                    );
                    *code = Value::Null;
                    return Type::Unknown(0);
                }
                // vector constants are pre-built in CONST_STORE during
                // byte_code(). Emit OpConstRef + OpCopyRecord to deep-copy
                // from the constant store into a fresh runtime store.
                // On pass 1 const_ref is None but we still emit the same IR
                // shape so create_unique runs on both passes (counter sync).
                // `@FR-H-ConstRecord` — a struct-valued constant is the one element of a
                // constant vector, read in place: `OpConstRef(k)[0]`, the very IR of `C[0]` for a
                // vector constant `C`, its anchor the same skip-free `const_view` borrow.  So a
                // bind, an argument, a return and a field initialiser copy it where they copy a
                // constant's element, and nothing frees the constant store.  Asked of the TYPE
                // (not the body, which pass 1 may hold unbuilt) so both passes mint the anchor.
                if let Type::Reference(s_nr, _) = const_tp.peel_rewritten().base()
                    && self.data.def(*s_nr).def_type() == DefType::Struct
                {
                    let elem = const_tp.peel_rewritten().base().without_deps();
                    let vec_tp = Type::Vector(Box::new(elem.clone()), crate::data::Deps::none());
                    let anchor = self.vars.unique("const_view", &vec_tp, &mut self.lexer);
                    self.vars.set_skip_free(anchor);
                    self.vars.const_views.insert(anchor);
                    let at = self.cl("OpConstRef", &[Value::Int(d_nr as i32)]);
                    let known = self.data.def(*s_nr).known_type;
                    *code = if known != u16::MAX && self.database.is_linked(known) {
                        self.cl("OpVectorRef", &[at, Value::Int(0)])
                    } else {
                        let size = if known == u16::MAX {
                            0
                        } else {
                            i32::from(self.database.size(known))
                        };
                        self.cl("OpGetVector", &[at, Value::Int(size), Value::Int(0)])
                    };
                    return elem.depending(anchor);
                }
                if matches!(const_tp, Type::Vector(_, _)) && matches!(const_code, Value::Block(_)) {
                    // Emit a simple Call to OpConstRef. The constant's DbRef
                    // will be deep-copied at the call site — the caller's
                    // gen_set_first_ref_call_copy handles the CopyRecord.
                    *code = self.cl("OpConstRef", &[Value::Int(d_nr as i32)]);
                    // The declaration's deps name variables of the context that BUILT the
                    // constant; read here they point at an unrelated local of this function,
                    // or past its table — the ownership oracle then indexed the table with
                    // them and the compiler panicked (loft#1936, loft#666's class).  The read
                    // is a BORROW of the constant store, which nothing in this frame owns: it
                    // depends on a skip-free anchor of this function's own, never assigned,
                    // so every reader of the dep finds a real variable and no free follows.
                    let anchor =
                        self.vars
                            .unique("const_view", &const_tp.without_deps(), &mut self.lexer);
                    self.vars.set_skip_free(anchor);
                    self.vars.const_views.insert(anchor);
                    // A constant returned whole is COPIED into the caller's buffer: the
                    // return ladder binds an anchor (`classify_ret_promotion_inner`), never
                    // renames it into the buffer, which would return the constant itself.
                    return const_tp.without_deps().depending(anchor);
                }
                // A text constant builds its value in a buffer whose NUMBER is only
                // valid where the constant was parsed — re-point it at one this
                // function owns before pasting.
                if matches!(const_tp.base(), Type::Text(_))
                    && matches!(const_code.unspan(), Value::Block(_))
                {
                    let (rebound, tp) = self.rebind_constant_buffer(const_code, const_tp);
                    *code = rebound;
                    return tp;
                }
                // loft#744 — an initialiser that carries a frame slot is refused at
                // the DECLARATION (`parse_constant`), where the text case refuses
                // too and where the constant can be named. By the time a paste
                // reaches here the useful line is already behind us, so there is no
                // second policy at the use site — one home for the rule.
                // loft#2530 — …and never pasted.  A constant the declaration refused for
                // carrying a slot (`NAMES = ["a", "b"][0..0]`, an iterator over a literal's
                // temporaries) would bring slot numbers of its own declaration into this
                // function, whose table they do not index: the walk after the parse panicked
                // before the declaration's refusal was ever printed.
                let mut carries_a_slot = false;
                let accounted = crate::parser::definitions::visit_constant_vars(
                    &mut const_code.clone(),
                    &mut |_| carries_a_slot = true,
                );
                // The use is poisoned, so it reports nothing more (loft#3345): the declaration's
                // refusal is the one error, and it stops the build.
                if !self.first_pass && (carries_a_slot || !accounted) {
                    *code = Value::Null;
                    return Type::Never;
                }
                *code = const_code;
                return const_tp;
            }
            // @PLN22 Phase 1 — a qualified `Enum::Variant` / `lib::Variant` value:
            // emit via the shared emitter (plain discriminant or mixed-enum
            // allocation), resolved within the variant's own enum.
            if let Type::Enum(en, _, _) = t
                && self.data.variant_attr(en, name).is_some()
            {
                return self.emit_variant_value(en, name, code);
            }
            if !self.first_pass
                && !self.lexer.peek_token(".")
                // (A function may carry the name of a built-in type: `radix(…)` is its call.)
                && !self.lexer.peek_token("(")
                && !self.at_binding_name()
                && !self
                    .vars
                    .name_exists(crate::variables::VarName::written(name))
                && let Some(msg) = self.type_as_value(d_nr, name)
            {
                diagnostic_at!(self.lexer, name_pos, Level::Error, "{msg}");
                return self.reported_call(code);
            }
        }
        // #271 — a brace-construction `Name { … }` of a type that exists in a
        // `use`d library but is NOT `pub` arrives here unresolved (`use` only
        // imports pub names), so the `{` would otherwise trip a baffling
        // "Expect token ;".  Name the real cause and recover by consuming the
        // balanced `{ … }` so neither pass cascades.  Reported on pass 2 only: on
        // pass 1 a construction ahead of the file's OWN `struct Name` is
        // unresolved too, and is no error once that declaration is read.
        if d_nr == u32::MAX && self.lexer.peek_token("{") && self.data.has_private_type(name) {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "type '{name}' is private — declare it `pub` to construct it outside its library"
                );
            }
            self.lexer.has_token("{");
            let mut depth = 1u32;
            while depth > 0 {
                let before = self.lexer.peek().position;
                if self.lexer.has_token("{") {
                    depth += 1;
                } else if self.lexer.has_token("}") {
                    depth -= 1;
                } else {
                    self.lexer.cont();
                }
                if self.lexer.peek().position == before {
                    break; // no forward progress (EOF) — bail rather than spin
                }
            }
            return Type::Unknown(0);
        }
        // A brace-construction `Name { field: … }` of a type that does not
        // exist at all.  Without naming the real cause, the unconsumed `{`
        // trips a baffling `Expect token ;` mid-literal.  Recover by consuming
        // the balanced `{ … }` so the statement parses.  `!name_exists` gates
        // out known variables (`items { … }` opening a loop body, `b { … }` an
        // if body) BEFORE the stateful struct-shape lookahead — a genuinely
        // unknown type has not been turned into a placeholder variable yet, so
        // it still passes — and the `ident :` / `ident ,` shape check (the same
        // `parse_block` uses) keeps a control-flow block from matching.
        if d_nr == u32::MAX
            && !self
                .vars
                .name_exists(crate::variables::VarName::written(name))
            && self.lexer.peek_token("{")
            && self.peek_struct_literal_body(super::is_camel(name))
        {
            // Pass 1 leaves a forward-reference STUB for the name, the same one a written
            // type would leave (`r: Roofs = …` goes through `parse_type`, which registers
            // one).  That stub is the entire mechanism by which a cross-module forward
            // reference ever resolves: `use inner;` imports the module's names into the
            // importer, and the importer's own `struct Roofs` then ADOPTS the stub in
            // place, so both files end up sharing one def.  Without a stub there is
            // nothing to import and nothing to adopt, which is why `r: Roofs = Roofs {…}`
            // compiled and the identical `r = Roofs {…}` did not (loft#801).
            //
            // Only in pass 1, and only for a `Name { … }` construction — the shape check
            // above has already ruled out a variable and a control-flow block.
            //
            // Ask the def table, not `d_nr`: an existing stub was blanked to `u32::MAX`
            // just above so this branch would handle it, so `d_nr` cannot tell "no such
            // name" from "a stub is already waiting".  Registering a second def under a
            // name the source already has aborts `add_def` — which is what a declaration
            // plus a construction of the same type (`h: Roofs` and `Roofs { … }`, the
            // ordinary shape) did.
            if self.first_pass && self.data.def_nr(name) == u32::MAX {
                self.speculative_type_refs.insert(self.data.add_def(
                    name,
                    name_pos,
                    DefType::Unknown,
                ));
            }
            // Emit on pass 2, NOT pass 1: unlike the private-type branch above
            // (a private type is `u32::MAX` in BOTH passes, so pass-1 emission
            // fires once and is always correct), a FORWARD-REFERENCED or
            // cross-package struct is `u32::MAX` only in pass-1 — its definition
            // registers before pass-2.  Emitting in pass-1 raised a false
            // "unknown type" for `Cell { … }` written above `struct Cell`.
            // Pass-2 has every def, so `u32::MAX` there means the type is
            // genuinely undefined; emit then (still once).  Both passes still
            // recover by consuming the balanced `{ … }`, so pass-1 never
            // cascades while it waits for pass-2 to resolve the forward ref.
            if !self.first_pass {
                if let Some(msg) = self
                    .data
                    .import_cure("unknown type", name, self.data.source)
                {
                    diagnostic_at!(self.lexer, name_pos, Level::Error, "{msg}");
                } else if let Some(msg) =
                    super::registry_type_hint("unknown type", name, &self.data.resolved_libraries())
                {
                    diagnostic_at!(self.lexer, name_pos, Level::Error, "{msg}");
                } else if let Some(s) = self.suggest_type_name(name) {
                    diagnostic_at!(
                        self.lexer,
                        name_pos,
                        Level::Error,
                        "unknown type '{name}' — did you mean '{s}'?"
                    );
                } else {
                    diagnostic_at!(self.lexer, name_pos, Level::Error, "unknown type '{name}'");
                }
            }
            self.lexer.has_token("{");
            // `@FR-O-Borrow-Final` — the position `parse_object` keys a literal by.  A literal of
            // a type pass 1 cannot name yet is skipped here, so its `..base` is the one fact pass
            // 1 can still record: pass 2 then takes the update road at once instead of building
            // a fresh record, meeting the `..`, and abandoning it (pass 1's other literals record
            // the same at their `..`).
            let literal_pos = *self.lexer.pos();
            // loft#2763 — pass 1 PARSES the entries it can, against no field type: what they
            // define is named by the order pass 1 meets it (a lambda is `__lambda_<fn>_<k>`,
            // the def pass 2 looks up by that name), so a value stepped over here left pass 2
            // a lambda with no def and every later lambda of the function one name off.
            let entry_start = if self.first_pass {
                let stub = self.data.def_nr(name);
                self.defer_literal_entries(literal_pos, stub)
            } else {
                true
            };
            let mut depth = 1u32;
            // A spread starts an ENTRY of this literal: right after its `{` or a `,` of its own,
            // with no bracket or parenthesis open — a range's `..` (`[for i in 0..n { i }]`)
            // starts none.
            let mut nested = 0u32;
            let mut entry_start = entry_start;
            while depth > 0 {
                let before = self.lexer.peek().position;
                if self.lexer.has_token("{") {
                    depth += 1;
                    entry_start = false;
                } else if self.lexer.has_token("}") {
                    depth -= 1;
                    entry_start = false;
                } else {
                    let top = depth == 1 && nested == 0;
                    if top
                        && entry_start
                        && self.first_pass
                        && self.context != u32::MAX
                        && self.lexer.peek_token("..")
                    {
                        self.update_literals.insert((
                            self.context,
                            literal_pos.line,
                            literal_pos.pos,
                        ));
                    }
                    entry_start = top && self.lexer.peek_token(",");
                    if self.lexer.peek_token("(") || self.lexer.peek_token("[") {
                        nested += 1;
                    } else if (self.lexer.peek_token(")") || self.lexer.peek_token("]"))
                        && nested > 0
                    {
                        nested -= 1;
                    }
                    self.lexer.cont();
                }
                if self.lexer.peek().position == before {
                    break; // no forward progress (EOF) — bail rather than spin
                }
            }
            // POISON the errored construction, PASS 2 ONLY.
            //
            // Pass 1 must DEFER as `Unknown(0)`: the construction may be a
            // forward / cross-package `Cell { … }` (or `[Cell { … }]`) whose
            // `struct Cell` registers before pass 2.  `Unknown` is the type
            // every container / materialisation path already handles, so the
            // forward ref re-resolves cleanly in pass 2.  (Returning the poison
            // in pass 1 leaks `Never` into e.g. the vector-literal materialiser,
            // which then can't find a type for it.)
            //
            // Pass 2 is final — a still-unknown name is a genuine typo (the
            // `unknown type '…'` above just fired).  Leaving the variable
            // `Unknown` makes every downstream use (`p.name`, the `{p.name}`
            // format string, the post-parse unknown-type sweep) re-report: a
            // 9-error cascade off one typo (#376).  `Type::Never` (the bottom
            // type) makes the variable a registered, silently-typed poison that
            // field access, format interpolation, and the sweep all skip, so the
            // single `unknown type '…'` is the only diagnostic.  The program
            // still aborts on that error, so the poison never reaches runtime.
            // (`change_var_type` overwrites the pass-1 `Unknown` with this
            // `Never`; single-pass #284/#302 got this for free by skipping
            // pass 2, but two-pass deferral needs the explicit poison.)
            if self.first_pass {
                self.last_forward_value = Some(name.to_string());
                return Type::Unknown(0);
            }
            return Type::Never;
        }
        Type::Null
    }

    /// loft#2763 — the entries of a literal whose type pass 1 cannot name yet, each value
    /// parsed against no field type and discarded, so the definitions inside it (a lambda,
    /// a nested literal's) exist and are named as pass 2 will name them.  A `..base` is
    /// recorded as the update it is (`update_literals`).  Stops before the closing `}`, or at
    /// the first entry it cannot read, leaving the caller's skip to step over the rest;
    /// answers whether that rest starts an entry.  A capturing lambda written into a field is
    /// recorded against the type's stub (`deferred_lambda_fields`): the field's split layout
    /// needs it, and the field cannot be named until the type is declared.
    fn defer_literal_entries(&mut self, literal_pos: crate::lexer::Position, stub: u32) -> bool {
        loop {
            if self.lexer.peek_token("}") {
                return false;
            }
            let mut value = Value::Null;
            let outer = std::mem::replace(&mut self.expected, Type::Unknown(0));
            if self.lexer.has_token("..") {
                if self.context != u32::MAX {
                    self.update_literals
                        .insert((self.context, literal_pos.line, literal_pos.pos));
                }
                self.expression(&mut value);
            } else {
                let field_link = self.lexer.link();
                let (field, is_ident) = if let Some(id) = self.lexer.has_identifier() {
                    (id, true)
                } else if let Some(s) = self.lexer.has_cstring() {
                    (s, false)
                } else {
                    self.expected = outer;
                    return true;
                };
                if self.lexer.has_token(":") {
                    self.expression(&mut value);
                    if stub != u32::MAX
                        && let Some((lambda, _)) = super::find_capturing_fn_ref(&self.data, &value)
                    {
                        self.deferred_lambda_fields
                            .push((stub, field, lambda as u32));
                    }
                } else if !(is_ident && (self.lexer.peek_token(",") || self.lexer.peek_token("}")))
                {
                    self.lexer.revert(field_link);
                    self.expected = outer;
                    return true;
                }
            }
            self.expected = outer;
            if !self.lexer.has_token(",") {
                return true;
            }
        }
    }

    /// Peek past a `{` to decide whether it opens a struct literal (`{ field:
    /// … }` / `{ field, … }` / `{ }`) rather than a control-flow block.
    /// Non-consuming (uses a lexer link/revert); mirrors the disambiguation in
    /// `parse_block`.
    ///
    /// loft#986 — an EMPTY body is a struct literal too, and it is the one spelling the
    /// field-shape test cannot recognise: `T { }` asks for the whole default record, so
    /// there is no `field:` or `field,` to look at.  Without this the `{` went
    /// unconsumed and the statement failed with `Expect token ;` pointing at the line
    /// rather than at the type — but ONLY when `T` was declared BELOW the use, since a
    /// declared type never reaches this fallback at all.  Legality by declaration order,
    /// for the spelling a reader reaches for first.
    ///
    /// Checked BEFORE the identifier peek, which consumes.  The caller has already ruled
    /// out a known variable (`items { … }` opening a loop body), so a bare unknown name
    /// followed by `{ }` here is a construction of a type that does not exist yet.
    ///
    /// In a control head (`in_control_head`) an empty `{ }` is the BODY — except where
    /// the token after its `}` cannot follow a body: `)`, `]`, `,`, `.` or `??` put the
    /// braces inside a call, an index or a vector in the condition, where they can only be
    /// a literal (loft#1768: `if w(v[0] ?? Helper { })` read the `{` as the `if`'s body).
    /// The flag cannot say that itself — it does not reset inside nested delimiters.
    fn peek_struct_literal_body(&mut self, is_camel_name: bool) -> bool {
        let link = self.lexer.link();
        self.lexer.token("{");
        let empty = self.lexer.peek_token("}");
        let empty_literal = empty
            && (!self.in_control_head || {
                self.lexer.token("}");
                [")", "]", ",", ".", "??"]
                    .iter()
                    .any(|t| self.lexer.peek_token(t))
            });
        let looks_like_struct = empty_literal
            || (!empty && self.lexer.peek_token(".."))
            || (!empty
                && self.lexer.has_identifier().is_some()
                && ((self.lexer.peek_token(":") && !self.lexer.peek_token(":="))
                    || self.lexer.peek_token(",")
                    || (is_camel_name && self.lexer.peek_token("}"))));
        self.lexer.revert(link);
        looks_like_struct
    }

    /// Report a name READ that resolves to nothing; answers whether it reported, so a caller
    /// that goes on to use the value can poison it instead of explaining it again.
    pub(crate) fn known_var_or_type(&mut self, code: &Value, pos: &Position) -> bool {
        if let Value::Var(nr) = code {
            if !self.vars.exists(*nr) {
                return false;
            }
            if self.default && matches!(self.vars.tp(*nr), Type::Vector(_, _)) {
                return false;
            }
            if !self.first_pass && (self.vars.tp(*nr).is_unknown() || !self.vars.is_defined(*nr)) {
                // A PARAMETER still untyped on pass 2 is a lambda's whose type could not be
                // inferred: that refusal is the report, so answer "reported" and let the caller
                // poison the value rather than add an "Unknown variable" per read (loft#2085).
                if self.vars.is_argument(*nr) && self.vars.tp(*nr).is_unknown() {
                    return true;
                }
                if self.starts_binding(*nr) {
                    // `read-in-own-binding` named the read already.
                    return true;
                }
                let name = self.vars.name(*nr).to_string();
                if name == "_" {
                    // loft#795 — `_` DISCARDS its value (each `_ = …` gets its own slot),
                    // so there is nothing here to read back.  Say that rather than
                    // "Unknown variable '_'", which reads as a typo in the one case where
                    // the name is deliberate — and never offer a rename suggestion for it.
                    diagnostic_at!(
                        self.lexer,
                        pos,
                        Level::Error,
                        "`_` discards the value assigned to it — there is nothing to read \
                         back; give the value a name if you need it"
                    );
                    return true;
                }
                // loft#826 — a file-scope constant declared by the file that
                // `use`d this one reaches here as an unknown VARIABLE, because
                // that is all a name with no definition behind it can be.  Same
                // boundary as the unknown-function and undefined-type cases, and
                // the same cure; without it the reader is told `TOP` is a typo
                // while looking straight at `TOP` in the importing file.
                if let Some(note) = self.importer_boundary_note(&name) {
                    diagnostic_at!(self.lexer, pos, Level::Error, "{note}");
                    return true;
                }
                let candidates: Vec<&str> = (0..self.vars.count())
                    .filter(|&v| {
                        v != *nr && self.vars.is_defined(v) && !self.vars.tp(v).is_unknown()
                    })
                    .map(|v| self.vars.name(v))
                    .collect();
                // Plan-07 phase 5: skip suggestions for very short names
                // (1 char) where typos are too ambiguous to be meaningful
                // (`x` vs `y` is a coin flip).  Standard `suggest_similar`
                // (distance ≤ 2) used here instead of the more aggressive
                // `suggest_similar_capped` because variable typos like
                // `result` vs `reuslt` (6-char transposition, distance 2)
                // are common and worth suggesting; the capped version's
                // `min(2, n/4)` formula is too strict for short names.
                // loft#1008 — a METHOD is registered as `t_<len><Type>_<name>`, so its bare
                // name has no definition to bind and reads as unknown wherever a VALUE is
                // wanted: a fn-ref argument, `map(v, f)`. Reporting that the file's own
                // function does not exist sends the reader looking for a typo; name what it
                // is and what to write instead. Checked BEFORE the spelling suggestion,
                // which would otherwise offer the nearest local.
                if let Some(msg) = self.generic_value_refusal(&name) {
                    diagnostic_at!(self.lexer, pos, Level::Error, "{msg}");
                    return true;
                }
                let receivers = self.method_receivers_named(&name);
                if !receivers.is_empty() {
                    let on = receivers.join("`, `");
                    diagnostic_at!(
                        self.lexer,
                        pos,
                        Level::Error,
                        "`{name}` is a method on `{on}`, and a method is not a function VALUE — \
                         there is nothing to bind here. Wrap it: `|x| {{ x.{name}(…) }}`, or \
                         declare the function with a plain first-parameter name (not `self` / \
                         `both`), which makes it a free function and a usable fn-ref"
                    );
                    return true;
                }
                let suggestion = if name.chars().count() <= 1 {
                    None
                } else {
                    crate::diagnostics::suggest_similar(&name, &candidates)
                };
                if let Some(msg) = self.lambda_self_use(&name) {
                    // `@FR-L-CapSelf`: the name a lambda is being assigned to.
                    diagnostic_at!(self.lexer, pos, Level::Error, "{msg}");
                } else if let Some(msg) =
                    self.data
                        .import_cure("Unknown variable", &name, self.data.source)
                {
                    diagnostic_at!(self.lexer, pos, Level::Error, "{msg}");
                } else if let Some(s) = suggestion {
                    diagnostic_at!(
                        self.lexer,
                        pos,
                        Level::Error,
                        code = "unknown-variable",
                        "Unknown variable '{}' — did you mean '{}'?",
                        name,
                        s
                    );
                    self.lexer.suggest_last(s);
                    // `pos` is the name's START (unlike the field site, which reports at
                    // the cursor), so the span is the name exactly.
                    self.lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Mechanical,
                        title: format!("rename to `{s}`"),
                        condition: None,
                        edit: Some(crate::diagnostics::Edit {
                            line: pos.line,
                            col: pos.pos,
                            len: u32::try_from(name.len()).unwrap_or(0),
                            text: s.to_string(),
                        }),
                        concept: "declarations",
                        concept_ref: "@F16",
                    });
                } else {
                    diagnostic_at!(self.lexer, pos, Level::Error, "Unknown variable '{}'", name);
                }
                return true;
            }
        }
        false
    }

    /// `Type.parse(arg)` — populate a struct from a JsonValue.
    ///
    /// Single-walker design: regardless of the struct's
    /// shape, this emits exactly one IR call to
    /// `n_struct_from_jsonvalue(arg, struct_kt)`.  The walker uses
    /// `stores.types[struct_kt].parts` at runtime to dispatch on each
    /// field's declared type — primitives get extracted with
    /// path-qualified Q1 schema-side type checks, nested struct
    /// fields recurse, JsonValue-passthrough fields byte-copy, and
    /// vector fields iterate the JArray and recurse per element for
    /// struct elements.
    ///
    /// **Auto-wrap:** when the argument is plain
    /// text, transparently wrap with `json_parse(text)` first so
    /// legacy `Struct.parse(text)` keeps compiling but routes
    /// through the typed-tree pipeline (malformed input populates
    /// `json_errors()` instead of silently zero-filling the struct).
    /// Users wanting explicit staging can write
    /// `Struct.parse(json_parse(text))` themselves.
    fn parse_type_parse(&mut self, d_nr: u32, code: &mut Value) -> Type {
        self.lexer.token("(");
        let mut arg_expr = Value::Null;
        let arg_tp = self.expression(&mut arg_expr);
        self.lexer.token(")");
        // `T.parse(…)` answers a T, so a field the parse can leave without a value
        // (an enum with no default, `@FR-D-Enum`) is refused here as `text as T` is.
        if !self.first_pass {
            let target = if self.data.def_type(d_nr) == DefType::Enum {
                Type::Enum(d_nr, true, crate::data::Deps::none())
            } else {
                Type::Reference(d_nr, crate::data::Deps::none())
            };
            if let Some(reason) = self.data.parse_unfillable(&target) {
                let t = self.data.def(d_nr).name().to_string();
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    code = "text-parse-may-leave-a-field-unfilled",
                    "`{t}.parse(…)` answers a `{t}` that every field of the text fills, and it \
                     cannot: {reason}; or parse with `text as {t}?`, which answers null when the \
                     text leaves such a field out"
                );
                self.lexer.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Conditional,
                    title: format!("parse with the checked cast `text as {t}?`"),
                    condition: Some(
                        "a text that leaves the field out is an expected input — the result is \
                         then nullable"
                            .to_string(),
                    ),
                    edit: None,
                    concept: "checked cast",
                    concept_ref: "@F5",
                });
            }
        }
        if !self.first_pass {
            // JsonValue resolves to either Type::Reference (if a
            // user-declared alias) or Type::Enum(_, true, _) (mixed
            // struct-enum, the actual stdlib decl shape).
            let is_jsonvalue = match &arg_tp {
                Type::Reference(d, _) | Type::Enum(d, true, _) => {
                    self.data.def(*d).name() == "JsonValue"
                }
                _ => false,
            };
            if is_jsonvalue {
                // Direct JsonValue → walker.  This is the new
                // typed-tree path used by `Struct.parse(json_parse(text))`
                // and by the `Struct.parse(JsonValue)` codegen elsewhere.
                let n_walker = self.data.def_nr("n_struct_from_jsonvalue");
                debug_assert_ne!(
                    n_walker,
                    u32::MAX,
                    "n_struct_from_jsonvalue must be registered in NATIVE_FNS"
                );
                let known_tp = self.data.def(d_nr).known_type();
                *code = Value::Call(n_walker, vec![arg_expr, Value::Int(i32::from(known_tp))]);
            } else {
                // Text or other → legacy lenient text-parse path
                // (`OpCastVectorFromText` calls
                // `src/database/structures.rs::parsing`, which accepts
                // both standard JSON and loft-native bare-key syntax).
                // Preserves the legacy data-import semantics.
                let mut text_expr = arg_expr;
                if !matches!(arg_tp, Type::Text(_)) {
                    self.convert(
                        &mut text_expr,
                        &arg_tp,
                        &Type::Text(crate::data::Deps::none()),
                    );
                }
                let known_tp = self.data.def(d_nr).known_type();
                *code = self.cl(
                    "OpCastVectorFromText",
                    &[text_expr, Value::Int(i32::from(known_tp)), Value::Int(0)],
                );
            }
        }
        // The parse answers a value of the type it was asked for, in that type's own
        // spelling: a struct-enum is `Type::Enum`, and typed as a bare record it could not
        // be bound, stored or returned where its own type was declared (loft#1986).
        if self.data.def_type(d_nr) == DefType::Enum {
            Type::Enum(d_nr, true, crate::data::Deps::none())
        } else {
            Type::Reference(d_nr, crate::data::Deps::none())
        }
    }

    /// Parse `vector<T>.parse(text)` — parse a JSON array into a vector of T.
    /// Returns `Type::Vector(T)` so the result is directly iterable.
    fn parse_vector_parse(&mut self, elem_d_nr: u32, code: &mut Value) -> Type {
        self.lexer.token("(");
        let mut text_expr = Value::Null;
        let tp = self.expression(&mut text_expr);
        self.lexer.token(")");
        // The element is a value of the named type, in that type's own spelling: a struct is
        // a record, and `text`, a number or an enum is what its definition answers.  Typed as
        // a record whatever it named, a `vector<integer>.parse` had elements no operator
        // took and a `vector<text>.parse` rendered its texts quoted (loft#1985).
        let elem_tp = if self.data.def_type(elem_d_nr) == DefType::Struct {
            Type::Reference(elem_d_nr, crate::data::Deps::none())
        } else {
            self.data.def(elem_d_nr).returned().without_deps()
        };
        let vec_type = Type::Vector(Box::new(elem_tp.clone()), crate::data::Deps::none());
        if !self.first_pass {
            if !matches!(tp, Type::Text(_)) {
                self.convert(&mut text_expr, &tp, &Type::Text(crate::data::Deps::none()));
            }
            // Get the database vector type for vector<elem>.
            // A narrow number's alias has no store type of its own: its elements' row is asked.
            let elem_kt = self.data.def(elem_d_nr).known_type();
            let vec_kt = if elem_kt == u16::MAX {
                self.vector_of(&elem_tp)
            } else {
                self.database.vector(elem_kt)
            };
            let vec_kt = self.text_list_type(&elem_tp, vec_kt);
            let parse_call = self.cl(
                "OpCastVectorFromText",
                &[text_expr, Value::Int(i32::from(vec_kt)), Value::Int(0)],
            );
            // `@FR-H-View` — the parse answers the vector itself, the one field of the store
            // it minted, at that store's root: the call IS the value and whoever binds it
            // owns the store.  Read as field 0 of the call instead, the same address was a VIEW of a
            // lifted temporary that nothing recorded: a local bound to it and returned, or
            // bound inside a block and read after it, named a store already freed
            // (loft#1985).
            *code = parse_call;
        }
        // Ensure the vector def exists for type resolution.
        self.data.vector_def(&mut self.lexer, &elem_tp);
        vec_type
    }

    // @F35 — string literals ({expr} interpolation + backtick multiline)
    //
    // @PLN124 — `target` is the struct this string BUILDS (from
    // `Parser::interpolation_target`), or `u32::MAX` for an ordinary text string.
    // On the build path the literal/hole boundary the parser already knows is
    // handed to the type instead of being erased into one buffer: literals reach
    // `lit`, values reach `hole_<kind>`. That erasure is the only reason a value
    // can become syntax, so not erasing it is the whole feature.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_string(&mut self, code: &mut Value, string: &str, target: u32) -> Type {
        let mut append_value = u16::MAX;
        *code = Value::str(string);
        let mut var = u16::MAX;
        let mut list = vec![];
        if target != u32::MAX {
            // The accumulator is built even when the string has NO holes: a
            // `SqlText` with no parameters is still a `SqlText`, and the target
            // type is what the caller asked for.
            var = self.begin_format_object(target, &mut list);
            self.format_lit(target, var, string, &mut list);
        } else if self.lexer.mode() == Mode::Formatting {
            // Define a new variable to append to
            var = self.vars.work_text(&mut self.lexer);
            list.push(v_set(var, code.clone()));
        }
        while self.lexer.mode() == Mode::Formatting {
            self.lexer.set_mode(Mode::Code);
            // The hole's first token was read in the string's mode, where whitespace is a
            // token; the expression is code, so a space after the `{` is not part of it
            // (`@FR-F-Interp`: a hole holds an expression parsed at full language level).
            self.lexer.whitespace();
            let mut format = Value::Null;
            // `@FR-F-Target-Pos` — a hole is not the destination, so the template's expected
            // type does not reach into it: `q: SqlText = "{"seed"}"` hands "seed" to the hole as
            // a value, never builds a second `SqlText`.  The channel is CLEARED for the hole
            // rather than gated, because a call inside it sets the channel for its own
            // arguments, and those do target (`"{take("x{n}")}"`).
            let saved_in_fmt = self.in_format_expr;
            self.in_format_expr = true;
            let around = self.stands_in(IN_TEXT);
            let saved_expected = std::mem::replace(&mut self.expected, Type::Unknown(0));
            // `@FR-F-Interp` — a hole holds an expression.  An empty one (`"{}"`) is almost always
            // a literal pair of braces the author meant; parsed as an expression it reported
            // `Expect token )` and `Expect token ;` at the brace, which names neither the hole
            // nor the escape.
            let empty_hole = self.lexer.peek_token("}");
            if empty_hole && !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "an empty `{{}}` in a text is a format hole with nothing in it — write `{{{{}}}}` \
                     for a literal pair of braces, or put the value to show between them"
                );
            }
            let mut tp = if empty_hole {
                format = Value::str("");
                Type::Text(crate::data::Deps::none())
            } else if self.lexer.has_token("for") {
                self.iter_for(&mut format, &mut append_value)
            } else {
                self.expression(&mut format)
            };
            self.expected = saved_expected;
            self.stands_again(around);
            self.in_format_expr = saved_in_fmt;
            // `@FR-F-FaultSafe` (@C142) — formatting never traps: a fault in the hole yields
            // the null VALUE (no op halts, @C80) and the hole renders it as a plain `null`.
            // It is reported as the same fault anywhere else is (`@FR-E-Report`): the hole
            // keeps the plain op, so `"{a / b}"` and `"{v[9]}"` log their line.  A `??` inside
            // the hole still takes the silent peer.
            self.un_ref(&mut tp, &mut format);
            // The format expression resolved to `Unknown`: a directly
            // interpolated unresolved name (`print("{zzz}")`, zzz undefined)
            // whose root "Unknown variable 'zzz'" already fired.  Returning
            // `Void` here aborted mid-placeholder — the lexer never entered
            // `Formatting` mode nor consumed the rest of the `{…}`, cascading
            // "Expect token )", "expected text, got void", and a nested-string
            // fatal.  Poison `tp` to `Never` and fall through to the normal flow:
            // the placeholder parses + is consumed cleanly, the format dispatch
            // silences `Never`, and only the root error remains.
            if !self.first_pass && tp.is_unknown() {
                tp = Type::Never;
            }
            self.lexer.set_mode(Mode::Formatting);
            let mut state = OUTPUT_DEFAULT;
            let mut token = "0".to_string();
            let mut spec_string = String::new();
            // @PLN99 Arc B — a value whose type has an `operator to_text(self, spec: text)`
            // owns the RENDERING part of its `{x:spec}`: that part reaches the operator as the
            // author wrote it, character for character (`date`, `yyyy-mm`, `.2`, `0.00`), and
            // is not read by the numeric width/radix grammar.  `@FR-F-Spec` — the
            // field-shaping part (fill, alignment, width) shapes ⟦v⟧ for EVERY type, so it is
            // split off the front and pads what the operator returns.  `@FR-F-Spec-Exec` — a
            // `to_text(self)` with no spec parameter owns no spec vocabulary: its hole reads
            // the built-in grammar, its width pads, and any part it cannot execute is refused
            // rather than dropped.  Pass-stable: the `t_<len><Type>_to_text` def is collected
            // in both parser passes, so both take the same branch.  `@FR-N-Shape` — a
            // nullable value (`D?`, a keyed element's field) owns the same DSL: the shape is
            // asked of the peeled type, and an absent value renders `null` before the hook
            // would run (`append_user_text_unless_null`).  `peel_link` reads through the
            // marker a struct or variant literal carries on the first pass too, so both
            // passes read one spec grammar for `{B { x: 7 }:>9q}`.
            let owns_spec = self.type_owns_spec(&tp);
            let had_spec = self.lexer.has_token(":");
            // `@FR-G-Mono`, `@FR-F-Spec` — a hole on a bound type variable keeps its spec as
            // written: the instance whose type owns its spec hands that type the spec, as the
            // hand-written twin does (`Parser::resolve_pending_formats`).
            let type_var_spec = if had_spec
                && !owns_spec
                && let Type::Reference(tv, _) = tp.peel_link()
                && self.data.is_type_var_placeholder(*tv)
            {
                self.owned_spec_text()
            } else {
                String::new()
            };
            let owned = if had_spec && owns_spec {
                let raw = self.owned_spec_text();
                let shape = Self::field_shape(&raw);
                // `@C177`, `(F-Mode)` — `:j` is the DATA form: the built-in JSON at every
                // depth, never the type's own `operator to_text`, whose text is for a reader.
                // The built-in grammar reads it, field-shaping included.
                (!Self::spec_is_data(&shape.rest)).then_some(shape)
            } else {
                None
            };
            if had_spec {
                if let Some(shape) = owned {
                    self.skip_owned_spec();
                    if let Some(fill) = shape.fill {
                        token.clear();
                        token.push(fill);
                        state.token = &token;
                    }
                    if let Some(dir) = shape.dir {
                        state.dir = dir;
                    }
                    let mut rest = shape.rest;
                    if shape.width > 0 {
                        state.width = Value::Int(shape.width);
                    } else if let Some((name, after)) = Self::leading_name(&rest)
                        && self.names_integer_variable(name)
                    {
                        // `@FR-F-Spec` — a width is digits or an integer variable in scope, for a
                        // type that owns its spec as for a number (`{n:w}`): `{t:cols}` pads by
                        // `cols` and hands it to a `to_text(self, spec, width)`.  Any other word
                        // is the type's spec, as written.
                        let (name, after) = (name.to_string(), after.to_string());
                        let pos = *self.lexer.pos();
                        let mut w = Value::Null;
                        let mut parent = Type::Unknown(0);
                        self.parse_var(&mut w, &name, &mut parent, &pos);
                        state.width = w;
                        rest = after;
                    }
                    spec_string = rest;
                } else {
                    if let LexResult {
                        has: LexItem::Token(t),
                        position: _pos,
                    } = self.lexer.peek().clone()
                    {
                        let st: &str = t;
                        if !SKIP_TOKEN.contains(&st) {
                            token.clear();
                            token += t;
                            state.token = &token;
                            self.lexer.cont();
                        }
                    }
                    self.string_states(&mut state);
                    let LexResult {
                        has: h,
                        position: _pos,
                    } = self.lexer.peek().clone();
                    if self.starts_format_width(&h) {
                        // @FR-F-Spec — a leading zero on the WIDTH is the zero-pad flag.
                        // Both literal spellings carry it: `{n:08}` lexes as an Integer and
                        // the dotted `{f:08.2}` — the only spelling that gives a width and a
                        // precision at once — lexes as a Float, whose parsed value cannot
                        // answer the question because `08.2` and `8.2` are the same number.
                        //
                        // A bare `.P` is the one spelling where the literal ahead is the
                        // PRECISION and not the width, and a precision has no padding to
                        // flag.  `state.float` is set by the `.` that `string_states` just
                        // consumed, so it is what tells the two apart: without it `{f:.0}`
                        // read its own precision digit as a leading zero and zero-padded a
                        // field it never asked for.
                        if !state.float
                            && matches!(
                                self.lexer.peek().has,
                                LexItem::Integer(_, true) | LexItem::Float(_, true)
                            )
                        {
                            state.token = "0";
                        }
                        self.lexer.set_mode(Mode::Code);
                        let w_tp = self.expression(&mut state.width);
                        self.lexer.set_mode(Mode::Formatting);
                        // @FR-F-Spec — the width is a NUMBER.  The slot parses a full
                        // expression so a variable can supply the width, and it used to
                        // accept whatever that expression produced.  `{n:0>5}` — the
                        // zero-pad-right spelling a Rust reader writes — parsed `0 > 5`
                        // as a comparison and handed a BOOLEAN to the width: no padding
                        // at all on `--interpret`, and a type error on `--native`.
                        // Neither named the spec.
                        //
                        // It is the residual of the defect `string_states` closed for the
                        // FLAGS.  A pad character is claimed before the flags, but only
                        // when it lexes as a Token — a digit lexes as an Integer, so the
                        // pad branch cannot claim it and it falls through to the width
                        // exactly as an out-of-order flag used to.
                        //
                        // A dotted spec (`{f:8.3}`) legitimately arrives as a Float
                        // LITERAL, which `append_data_fp` splits into width and
                        // precision; a float VARIABLE is not that spelling and is refused
                        // with the rest.
                        // `never` is a width that already reported.
                        let width_is_a_number =
                            matches!(w_tp, Type::Integer(_) | Type::Unknown(_) | Type::Never)
                                || (matches!(w_tp, Type::Float)
                                    && matches!(state.width, Value::Float(_)));
                        if !self.first_pass && !width_is_a_number {
                            if matches!(w_tp, Type::Boolean) {
                                diagnostic!(
                                    self.lexer,
                                    Level::Error,
                                    "a format width must be a number, and this one is a \
                                     comparison — a digit before `<`, `>` or `^` reads as \
                                     an operator (`0>5` is `0 > 5`); write `05` to \
                                     zero-pad, or `*>5` to pad with a non-digit character"
                                );
                            } else {
                                diagnostic!(
                                    self.lexer,
                                    Level::Error,
                                    "a format width must be a number, not {}",
                                    w_tp.source_name(&self.data)
                                );
                            }
                        }
                    }
                    state.radix = self.get_radix();
                    spec_string = type_var_spec;
                }
            }
            state.spec = &spec_string;
            if target == u32::MAX {
                self.append_data(tp, &mut list, var, append_value, &format, state);
            } else {
                self.format_hole(target, var, &tp, format, had_spec, &mut list);
            }
            if let Some(text) = self.lexer.has_cstring() {
                if target != u32::MAX {
                    self.format_lit(target, var, &text, &mut list);
                } else if !text.is_empty() {
                    let call = if matches!(self.vars.tp(var), Type::RefVar(_)) {
                        "OpAppendStackText"
                    } else {
                        "OpAppendText"
                    };
                    list.push(self.cl(call, &[Value::Var(var), Value::str(&text)]));
                }
            } else {
                // The hole's expression ended, an optional `:spec` was read, and what follows is
                // neither the `}` that closes the hole nor the rest of the text.
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "this format hole does not close here — a hole holds one expression, then \
                     an optional `:spec`, then `}}`; write `{{{{` and `}}}}` for literal braces"
                );
                return Type::Void;
            }
        }
        if target != u32::MAX {
            list.push(Value::Var(var));
            let tp = Type::Reference(target, crate::data::Deps::frame1(var));
            *code = v_block(list, tp.clone(), "Formatted object");
            return tp;
        }
        if var < u16::MAX {
            list.push(Value::Var(var));
            *code = v_block(
                list,
                Type::Text(crate::data::Deps::frame1(var)),
                "Formatted string",
            );
            Type::Text(crate::data::Deps::frame1(var))
        } else {
            Type::Text(crate::data::Deps::none())
        }
    }

    /// `@FR-Op-Conv` — `x as text` IS `"{x}"` (owner, @PLN236 C6): the canonical text of any
    /// value, a type's own `operator to_text` included.  Built from the pieces a format hole
    /// uses — the hole's `un_ref`, a fresh work text, `append_data` with the default spec, the
    /// same `Formatted string` block — so the two spellings lower to one IR and cannot drift.
    pub(crate) fn format_as_text(&mut self, code: &mut Value, tp: &Type) -> Type {
        let mut tp = tp.clone();
        let mut value = code.clone();
        self.un_ref(&mut tp, &mut value);
        let var = self.vars.work_text(&mut self.lexer);
        let mut list = vec![v_set(var, Value::str(""))];
        self.append_data(tp, &mut list, var, u16::MAX, &value, OUTPUT_DEFAULT);
        list.push(Value::Var(var));
        let result = Type::Text(crate::data::Deps::frame1(var));
        *code = v_block(list, result.clone(), "Formatted string");
        result
    }

    /// `@FR-R-FormatAppend` — a format string appended to a text is written INTO it.
    ///
    /// `out += "{c}"` lowers as a `Formatted string` block — the work text set to the
    /// literal prefix, every part appended to it, the work text handed to the append — so
    /// each character an escape loop emits cost a `String` cleared and grown, then copied:
    /// 13 ns a character on native against 3.4 for the push itself (the html `escape_html`
    /// row, 10×; zttext `materialise`, 24×; markdown `html_escape`, 8.6×).  The value is the
    /// same when every part is appended to the destination directly, PROVIDED no part reads
    /// the destination — `out += "{out}!"` must see the text as it stood before the
    /// statement, which only the buffer gives it — and every part is one of the format
    /// family's writes on the work text, so that renaming the target is the whole rewrite.
    /// A `for` hole (a loop, not a write), a part naming the work text anywhere but as its
    /// target, and a statement whose destination is not a text variable keep the buffer.
    /// So does a destination that may be absent: an absent text stays absent (`@FR-E-NullArg`),
    /// and only the append of the whole value asks — a formatted value is written whatever the
    /// text holds, which made a text of the value alone (loft#3310).
    /// A `&text` destination (`stack`) takes each write's STACK twin
    /// (`text_calls::refvar_text_stack_variant`, the one home), as every other write
    /// the parser emits on such a target does — the store-text instance of the function
    /// (`store_text.rs`) recognises the stack spellings and turns them into store writes,
    /// so a plain op there would write the link's slot as a `String`.  A wrong decline is
    /// the buffer the program already paid; a wrong admission would be a part reading a
    /// half-written text, which the read test excludes.
    ///
    /// `LOFT_NO_FORMAT_APPEND=1` keeps every buffer; `LOFT_TRACE_FORMAT_APPEND=1` names
    /// each append written through and each kept, with the reason.
    pub(crate) fn format_append_in_place(
        &mut self,
        var_nr: u16,
        code: &mut Value,
        stack: bool,
    ) -> bool {
        const WRITES: [&str; 7] = [
            "OpAppendText",
            "OpAppendCharacter",
            "OpFormatText",
            "OpFormatInt",
            "OpFormatFloat",
            "OpFormatSingle",
            "OpFormatDatabase",
        ];
        if var_nr == u16::MAX || !crate::keys::format_append_enabled() {
            return false;
        }
        let b = match code.unspan() {
            Value::Block(b) if b.name == "Formatted string" => b,
            _ => return false,
        };
        let ops = &b.operators;
        let n = ops.len();
        let (work, prefix) = match ops.first().map(Value::unspan) {
            Some(Value::Set(work, prefix)) => match prefix.as_ref() {
                Value::Text(prefix) => (*work, prefix.clone()),
                _ => return false,
            },
            _ => return false,
        };
        if n < 2 || !matches!(ops[n - 1].unspan(), Value::Var(v) if *v == work) {
            return false;
        }
        let mut parts = Vec::with_capacity(n);
        let mut kept = self
            .vars
            .may_be_absent(var_nr)
            .then_some("a destination that may be absent");
        for s in &ops[1..n - 1] {
            let Value::Call(d, args) = s.unspan() else {
                kept = Some("a part that is not a write (a `for` hole)");
                break;
            };
            let name = self.data.def(*d).name();
            if !WRITES.contains(&name) {
                kept = Some("a part outside the format family");
                break;
            }
            if !matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if *v == work) {
                kept = Some("a write whose target is not the work text");
                break;
            }
            if args[1..].iter().any(|a| a.reads_var(var_nr)) {
                kept = Some("a part that reads the destination");
                break;
            }
            if args[1..].iter().any(|a| a.reads_var(work)) {
                kept = Some("a part that reads the work text");
                break;
            }
            let mut a = args.clone();
            a[0] = Value::Var(var_nr);
            let op = if stack {
                let twin = crate::text_calls::refvar_text_stack_variant(name)
                    .expect("every write of the format family has a stack twin");
                self.data.def_nr(twin)
            } else {
                *d
            };
            parts.push(Value::Call(op, a));
        }
        let traced = crate::keys::trace_format_append();
        if let Some(why) = kept {
            if traced {
                eprintln!(
                    "[format-append] {}: `{}` keeps its buffer: {why}",
                    self.data.def(self.context).name(),
                    self.vars.name(var_nr)
                );
            }
            return false;
        }
        if !prefix.is_empty() {
            let append = if stack {
                "OpAppendStackText"
            } else {
                "OpAppendText"
            };
            let lit = self.cl(append, &[Value::Var(var_nr), Value::Text(prefix)]);
            parts.insert(0, lit);
        }
        if !self.first_pass {
            // @decline-owed: a hole that reads the appended text itself; a part that is no
            //   format-family write on the work text (a `for` hole), or that names the work
            //   text anywhere but as its target; a prefix that is no literal; a target that is
            //   no text variable (a field or an element)
            crate::rewrite_census::fired("R-FormatAppend", 1);
        }
        if traced {
            eprintln!(
                "[format-append] {}: {} part(s) written into `{}`",
                self.data.def(self.context).name(),
                parts.len(),
                self.vars.name(var_nr)
            );
        }
        *code = Value::Insert(parts);
        true
    }

    /// @PLN124 — mint the accumulator a format string builds into, and emit its
    /// construction: an empty record of the target type, every field defaulted.
    ///
    /// The same prelude a `T { }` literal in value position emits, for the same
    /// reason — this IS such a literal, the parser just wrote it instead of the
    /// author. Reusing `object_init` is what keeps field defaults, vector headers
    /// and constraint-free construction in ONE place rather than a second copy
    /// that drifts.
    fn begin_format_object(&mut self, target: u32, list: &mut Vec<Value>) -> u16 {
        let ret = self.data.def(target).returned();
        let var = self.vars.work_format(ret, &mut self.lexer);
        let kt = i32::from(self.data.def(target).known_type());
        self.data.set_referenced(target, self.context, Value::Null);
        list.push(v_set(var, Value::Null));
        list.push(self.cl("OpDatabase", &[Value::Var(var), Value::Int(kt)]));
        if !self.first_pass {
            let none = HashSet::new();
            let code = Value::Var(var);
            self.object_init(list, target, 0, &code, &none, &HashSet::new());
        }
        var
    }

    /// Emit `acc.lit("…")` for a literal chunk the AUTHOR wrote.
    ///
    /// An empty chunk is skipped: it carries no bytes, and a `lit("")` would only
    /// make the emitted sequence depend on where the holes happen to sit. What a
    /// target must NOT infer from that is chunk boundaries — those come from the
    /// `hole_*` calls, which is the one thing `lit` cannot be asked to report.
    fn format_lit(&mut self, target: u32, var: u16, text: &str, list: &mut Vec<Value>) {
        if text.is_empty() {
            return;
        }
        let d_nr = self.type_method(target, crate::data::Data::LIT_KEY);
        if d_nr == u32::MAX {
            return;
        }
        // @FR-F-Target — `lit` is what makes the type a target, so a `lit` of another shape is
        // refused here rather than skipped: skipped, every literal run of the template was
        // dropped and only the holes reached the target.
        if self.data.attributes(d_nr) != 2 {
            // Once per template: every literal run reaches the same `lit`, so a second refusal
            // says nothing the first did not.
            if !self.first_pass && self.lit_shape_refused != Some((self.context, var)) {
                self.lit_shape_refused = Some((self.context, var));
                let nm = self.data.def(target).name().to_string();
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "{nm}'s `operator lit` takes {} parameters — a format target's is \
                     `operator lit(self: {nm}, s: text)`, and every literal run reaches it",
                    self.data.attributes(d_nr)
                );
            }
            return;
        }
        let self_tp = self.vars.tp(var).clone();
        let mut call = Value::Null;
        self.call_nr(
            &mut call,
            d_nr,
            &[Value::Var(var), Value::str(text)],
            &[self_tp, Type::Text(crate::data::Deps::none())],
            true,
            &[],
            None,
        );
        if call != Value::Null {
            list.push(call);
        }
    }

    /// Emit `acc.hole_<kind>(value)` for an interpolated VALUE.
    ///
    /// The kind is read off the expression's own type, so the target receives the
    /// value rather than a rendering of it — which is the property that makes a
    /// hole unable to become syntax. A kind the target does not accept is REFUSED
    /// naming the method to add, and never quietly rendered to text: silently
    /// falling back to `hole_text` would put a value back on the text path, i.e.
    /// exactly the hole this design exists to close.
    fn format_hole(
        &mut self,
        target: u32,
        var: u16,
        tp: &Type,
        value: Value,
        had_spec: bool,
        list: &mut Vec<Value>,
    ) {
        // @PLN25 — nullability is not a KIND. A `text?` hole is a text hole whose
        // value may be absent, and whether that is acceptable is decided by the
        // target's own `hole_text` parameter type (`v: text?` takes both, `v: text`
        // takes only the non-null one). Peeling here is what lets a type make SQL
        // NULL a distinct bound value rather than the text "null".
        let written = tp.clone();
        let (tp, _) = tp.peel_optional();
        let kind = match tp {
            Type::Text(_) => "text".to_string(),
            Type::Integer(_) => "int".to_string(),
            Type::Float => "float".to_string(),
            Type::Single => "single".to_string(),
            Type::Boolean => "boolean".to_string(),
            Type::Character => "character".to_string(),
            // @PLN124 H6 — a hole may also be a value of the library's OWN type,
            // and that is what lets a target hold something apart from both a
            // literal and a bound value: a `SqlIdent` is a table name, which is
            // genuinely syntax, so it goes in INLINE. The safety then rests on
            // the type rather than on the parser — nothing constructs a
            // `SqlIdent` but its validating constructor, so there is still one
            // place to audit. The kind is the type's own name in the case a loft
            // method is spelled in, so `SqlIdent` asks for `hole_sql_ident`.
            Type::Reference(d_nr, _) if self.data.def_type(*d_nr) == DefType::Struct => {
                Self::hole_kind(self.data.def(*d_nr).name())
            }
            Type::Enum(d_nr, _, _) => Self::hole_kind(self.data.def(*d_nr).name()),
            // `Never` is a poisoned hole whose own diagnostic already fired;
            // adding a second one would bury the root error.
            Type::Never | Type::Unknown(_) => return,
            _ => {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a {} cannot be interpolated into a {} — a hole is a scalar or a value \
                         of a named type, handed to the type rather than rendered into it",
                        tp.source_name(&self.data),
                        self.data.def(target).name()
                    );
                }
                return;
            }
        };
        if had_spec && !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Error,
                "a format spec has no meaning on a {} hole — the value is handed to the type, \
                 not rendered, so there is nothing for the spec to format",
                self.data.def(target).name()
            );
        }
        let nm = self.data.def(target).name().to_string();
        let d_nr = self.type_method(target, &crate::data::Data::hole_key(&kind));
        if d_nr == u32::MAX || self.data.attributes(d_nr) != 2 {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "{nm} has no `operator hole_{kind}(self: {nm}, v: {})` — declare one to \
                     accept this hole",
                    tp.source_name(&self.data)
                );
            }
            return;
        }
        // @FR-F-Target-Kind — a hole IS a call of the target's method, so it is checked and
        // converted as one: emitted bare, a text into an `integer` parameter crashed the
        // interpreter and failed rustc, a 300 reached a `u8` parameter, and an `integer?` hole
        // into an `integer` parameter gave no `(N-Store)` warning.
        let self_tp = self.vars.tp(var).clone();
        let mut call = Value::Null;
        self.call_nr(
            &mut call,
            d_nr,
            &[Value::Var(var), value],
            &[self_tp, written],
            true,
            &[],
            None,
        );
        if call != Value::Null {
            list.push(call);
        }
    }

    /// @PLN124 H6 — the hole kind a value of type `name` asks for: the type's own
    /// name, in the case a loft method is written in (`SqlIdent` → `sql_ident`,
    /// so the method is `hole_sql_ident`).
    ///
    /// Derived rather than chosen, so a target and the parser cannot disagree
    /// about what a type's hole is called, and the diagnostic can name the exact
    /// method to add. An acronym run keeps its boundary at the last capital, the
    /// place where the next word starts (`SQLIdent` → `sql_ident`).
    fn hole_kind(name: &str) -> String {
        let chars: Vec<char> = name.chars().collect();
        let mut out = String::with_capacity(name.len() + 4);
        for (i, c) in chars.iter().enumerate() {
            if i > 0 && c.is_uppercase() {
                let prev = chars[i - 1];
                let starts_word = prev.is_lowercase()
                    || prev.is_numeric()
                    || (prev.is_uppercase() && chars.get(i + 1).is_some_and(|n| n.is_lowercase()));
                if starts_word {
                    out.push('_');
                }
            }
            out.extend(c.to_lowercase());
        }
        out
    }

    /// Read the flags of a `{value:spec}` placeholder, in whatever order they are
    /// written.
    ///
    /// Order used to be fixed — alignment, then `+` — and a flag written out of that
    /// order was simply left in the stream for the WIDTH expression to find: `{f:+<8.3}`
    /// read `+`, then parsed `<8.3` as a comparison.  The interpreter rendered `0.5`
    /// (no sign, no width, no precision) and the native backend emitted a comparison
    /// between an i64 and an f64, so the program failed to compile with rustc errors
    /// about loft's own internals.  Neither said the spec was the problem.
    ///
    /// Looping until a round consumes nothing is what makes the order not matter.  Each
    /// flag is a distinct token, so a round that matches none of them has reached the
    /// width — and a round that matches one has consumed it, which is what ends the loop.
    pub(crate) fn string_states(&mut self, state: &mut OutputState) {
        loop {
            let mut consumed = false;
            if self.lexer.has_token("<") {
                state.dir = -1;
                consumed = true;
            } else if self.lexer.has_token("^") {
                state.dir = 0;
                consumed = true;
            } else if self.lexer.has_token(">") {
                state.dir = 1;
                consumed = true;
            }
            if self.lexer.has_token("+") {
                state.plus = true;
                consumed = true;
            }
            if self.lexer.has_token("#") {
                // show 0x 0b or 0o in front of numbers when applicable
                state.note = true;
                consumed = true;
            }
            if self.lexer.has_token(".") {
                state.float = true;
                consumed = true;
            }
            if !consumed {
                return;
            }
        }
    }

    /// The spec of a `{x:spec}` hole whose type owns its spec, as the author wrote it — the
    /// characters from the token ahead (the first after the `:`) up to the `}` that closes the
    /// hole.  Reads the source line and consumes nothing.  A hole closes on its own line
    /// (`@FR-F-Escape`), so the line holds the whole spec.  Where the lexer cannot name
    /// the line, the tokens' own spellings stand in — exact for a word, a mark or a plain
    /// number.
    fn owned_spec_text(&mut self) -> String {
        if matches!(self.lexer.peek().has, LexItem::CString(_) | LexItem::None)
            || self.lexer.peek_token("}")
        {
            return String::new();
        }
        let at = self.lexer.peek().position;
        if let Some(line) = self.lexer.source_line(&at) {
            let start = (at.pos as usize).saturating_sub(1);
            let mut chars = line.chars().skip(start.saturating_sub(1));
            // The character before the spec is the `:` just read — the check that the line
            // and the column are the ones the token came from.
            if start > 0 && chars.next() == Some(':') {
                let spec: String = chars.take_while(|c| *c != '}').collect();
                if !spec.is_empty() {
                    return spec;
                }
            }
        }
        let link = self.lexer.link();
        let mut spec = String::new();
        loop {
            if matches!(self.lexer.peek().has, LexItem::CString(_) | LexItem::None)
                || self.lexer.peek_token("}")
            {
                break;
            }
            match &self.lexer.peek().has {
                LexItem::Token(t) => spec += t,
                LexItem::Identifier(t) => spec += t,
                LexItem::Integer(n, lead) => {
                    if *lead {
                        spec.push('0');
                    }
                    spec += &n.to_string();
                }
                LexItem::Float(f, _) => spec += &f.to_string(),
                _ => {}
            }
            self.lexer.cont();
        }
        self.lexer.revert(link);
        spec
    }

    /// Step over an owned spec's tokens to the `}` that closes its hole, leaving the lexer on
    /// the rest of the text.  The tokens may have been scanned as code by a look-ahead
    /// (`skip_format_spec_ahead` reads a width that way), where the `}` is a token of its own;
    /// `set_mode` exchanges it for the text it resumes, as it does after a width.
    fn skip_owned_spec(&mut self) {
        loop {
            if matches!(self.lexer.peek().has, LexItem::CString(_) | LexItem::None) {
                return;
            }
            if self.lexer.peek_token("}") {
                self.lexer.set_mode(Mode::Formatting);
                return;
            }
            self.lexer.cont();
        }
    }

    /// `@FR-F-Spec`, `@FR-F-Spec-Fill` — split an owned spec into the FIELD-SHAPING part a
    /// spec has for every type, which pads the rendering, and the rest, which chooses the
    /// rendering and so belongs to the type's `operator to_text`.  The shaping part is an
    /// optional fill (one character that is not a digit, and only before an alignment), an
    /// optional `<` `>` `^`, and an optional width — digits not starting with `0`.  A leading
    /// `0` is the zero pad, which fills a NUMBER (`@FR-F-Spec-Zero`): it is no field-shaping,
    /// so it stays with the rest (`0.00` is the type's).
    pub(super) fn field_shape(spec: &str) -> FieldShape {
        let chars: Vec<char> = spec.chars().collect();
        let align = |c: char| match c {
            '<' => Some(-1),
            '^' => Some(0),
            '>' => Some(1),
            _ => None,
        };
        let mut at = 0;
        let mut fill = None;
        let mut dir = None;
        if chars.len() >= 2
            && !chars[0].is_ascii_digit()
            && let Some(d) = align(chars[1])
        {
            fill = Some(chars[0]);
            dir = Some(d);
            at = 2;
        } else if let Some(d) = chars.first().and_then(|c| align(*c)) {
            dir = Some(d);
            at = 1;
        }
        let digits = chars[at..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count();
        let mut width = 0;
        if digits > 0
            && chars[at] != '0'
            && let Ok(w) = chars[at..at + digits]
                .iter()
                .collect::<String>()
                .parse::<i32>()
        {
            width = w;
            at += digits;
        }
        FieldShape {
            fill,
            dir,
            width,
            rest: chars[at..].iter().collect(),
        }
    }

    /// `@FR-F-Spec` — does a value of `tp` own its spec: an `operator to_text` with a `spec:
    /// text` parameter on its struct or enum (a variant held as itself takes its enum's)?
    /// Such a hole hands the spec to the type; any other reads the built-in grammar.  Only an
    /// `operator to_text` owns the spec (`@FR-Op-Mark`).
    pub(super) fn type_owns_spec(&self, tp: &Type) -> bool {
        let (Type::Reference(fd, _) | Type::Enum(fd, _, _)) = tp.peel_link() else {
            return false;
        };
        let fd = self.data.display_owner(*fd);
        matches!(self.data.def_type(fd), DefType::Struct | DefType::Enum) && {
            let m = self.type_method(fd, &crate::data::Data::op_key("to_text"));
            m != u32::MAX
                && self.data.def(m).operator_form()
                && (1..self.data.attributes(m))
                    .any(|a| matches!(self.data.attr_type(m, a).base(), Type::Text(_)))
        }
    }

    /// The name a spec's rest opens with, and what follows it: `cols` and `compact` in
    /// `colscompact` cannot be told apart, so a name runs to the first character that cannot
    /// continue one.  `None` when the rest does not open with a name.
    pub(super) fn leading_name(rest: &str) -> Option<(&str, &str)> {
        let first = rest.chars().next()?;
        if !(first.is_ascii_alphabetic() || first == '_') {
            return None;
        }
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        Some((&rest[..end], &rest[end..]))
    }

    /// Is `name` an integer variable this hole can read — a local, or a capture of the
    /// enclosing function's?  `@FR-F-Spec`: only such a name is a width; any other word in an
    /// owned spec is the type's.
    fn names_integer_variable(&self, name: &str) -> bool {
        let v = self.vars.var(crate::variables::VarName::written(name));
        if v != u16::MAX {
            return matches!(self.vars.tp(v).base(), Type::Integer(_));
        }
        self.capture_context
            .iter()
            .any(|(n, t)| n == name && matches!(t.base(), Type::Integer(_)))
    }

    /// Does the item ahead, after a spec's fill and flags, start its WIDTH — read as code — or
    /// is it the radix letter (or nothing) that closes the spec?  One predicate for the two
    /// readers of the grammar, `parse_string` and `skip_format_spec_ahead`: the answer picks
    /// the lexer mode the closing `}` is read in, so the two must never disagree.
    ///
    /// A NAME is a width only when it names a value — a variable or capture in scope, a
    /// constant, a function.  `{42:B}` read `B` as a variable and reported *"Unknown variable
    /// 'B'"* plus an upper-case-local advice, where the author wrote a radix letter in the
    /// wrong case (loft#1805); a name that resolves to nothing is left to `get_radix`, which
    /// says the spec is unknown.  Pass 1 keeps it a width: it is silent about unknown names,
    /// and has not yet met a variable declared further down.
    fn starts_format_width(&self, item: &LexItem) -> bool {
        match item {
            LexItem::Token(s) => !SKIP_WIDTH.contains(s) && crate::parser::radix_for(s).is_none(),
            LexItem::Identifier(s) => {
                !SKIP_WIDTH.contains(&s.as_str())
                    && crate::parser::radix_for(s).is_none()
                    && (self.first_pass
                        || self.names_a_variable(s)
                        || self.capture_context.iter().any(|(n, _)| n == s)
                        || self.data.def_nr(s) != u32::MAX
                        || self.called_def(u16::MAX, s) != u32::MAX)
            }
            LexItem::Integer(_, _) | LexItem::Float(..) => true,
            _ => false,
        }
    }

    /// Does `name` name a variable with a value — not merely an entry pass 1 left behind for
    /// a name it could not resolve (the table keeps one, typed unknown)?
    fn names_a_variable(&self, name: &str) -> bool {
        let v = self.vars.var(crate::variables::VarName::written(name));
        v != u16::MAX && self.vars.is_defined(v) && !self.vars.tp(v).is_unknown()
    }

    /// Read the radix letter closing a `{x:…}` spec, defaulting to decimal when the spec
    /// has none.  The letter set lives in [`crate::parser::radix_for`], which the width
    /// decision above consults too, so the two cannot drift apart.
    pub(crate) fn get_radix(&mut self) -> i32 {
        let Some(id) = self.lexer.has_identifier() else {
            return 10;
        };
        if let Some(radix) = crate::parser::radix_for(&id) {
            radix
        } else {
            // Name the letters, and the one meant when only its case is wrong (`B` for `b`):
            // a name that could have been a width reaches here too (loft#1805).
            let lower = id.to_lowercase();
            let meant = if lower != id && crate::parser::radix_for(&lower).is_some() {
                format!(" — the spec is lower-case `{lower}`")
            } else {
                String::new()
            };
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{id}` is not a format spec{meant}.  The specs are `d` (decimal), `b` (binary), `o` (octal), \
                 `x` / `X` (hex), `e` (exponent) and `j` (JSON), after an optional width — a \
                 number, or a variable in scope"
            );
            10
        }
    }

    /// Is the parenthesised group just opened a TUPLE literal — does a top-level `,`
    /// reach the caller before the group's own `)`?
    ///
    /// The caller needs the answer BEFORE it parses member 0, which is the only member
    /// parsed before a `,` has proved anything: a tuple MEMBER is not the enclosing
    /// assignment's whole value, so it must not adopt that assignment's destination
    /// variable as its build accumulator the way a parenthesised expression legitimately
    /// does (`v = (["{x}"] + w)` needs it; `t = (["{x}"], 1)` must not take it).
    ///
    /// Every token this walk reads is REMEMBERED, and the real parse replays those tokens
    /// after the revert rather than scanning them again.  So the walk must read each token
    /// the way the parse will: a string that opens an interpolation hole is followed as
    /// [`parse_string`](Self::parse_string) follows it — the hole's first token in the
    /// string's own mode, the hole's expression as code, the closing `}` resuming the string
    /// through [`set_mode`](crate::lexer::Lexer::set_mode), and a spec after a `:` read by
    /// [`skip_format_spec_ahead`](Self::skip_format_spec_ahead).  A walk that crosses a hole
    /// any other way hands the parse a mis-scanned string.
    ///
    /// The walk stops short of the closer, answering `false`, at a depth-0 `;` or at end of
    /// input — inside parentheses that means the source is malformed, and stopping keeps
    /// the scan STATEMENT-LOCAL.  That bound is not only about speed: `revert` restores the
    /// token STREAM and not the reporting cursor (a replayed token deliberately leaves
    /// `position` where the scan reached), so however far this walks is how far a
    /// diagnostic raised inside the replayed region has its caret pushed.  Unbounded, an
    /// unclosed `(` moved its caret from the offending line to the end of the function.
    ///
    /// Deliberately not `Lexer::recover_to`, whose depth walk this otherwise mirrors:
    /// recovery may cross anything, and this stops at the statement's end.
    ///
    /// The same holds for a parenthesised value a POSTFIX follows — `(v + [9]).len()`,
    /// `(a + b)[0]` — whose value is the postfix's operand, not the destination: so the walk
    /// also answers `true` when the closer is followed by `.` or `[`.
    pub(crate) fn peek_paren_value_apart(&mut self) -> bool {
        let saved = self.lexer.link();
        let mut found = false;
        let closed = self.walk_group(|lexer| {
            found = lexer.peek_token(",") || lexer.peek_token("..") || lexer.peek_token("..=");
            found
        });
        if closed {
            self.lexer.cont();
            found = self.lexer.peek_token(".")
                || self.lexer.peek_token("[")
                || self.lexer.peek_token("as");
        }
        self.lexer.revert(saved);
        found
    }

    /// `@FR-G-Assoc` (loft#3248) — `(x ?? y) ?? d` standing here is read as `x ?? y ?? d`: the
    /// brackets of a `??` chain that another default follows are taken out of the tokens.  The
    /// same operand answers either way, and without them each one is an arm of its own, whose
    /// bind copies or moves it; with them the chain is one subject, held in a temporary that
    /// the bind and the scope pass then have to tell apart from its operands.
    ///
    /// A group keeps its brackets when it is no plain chain (a tuple, a range) and when a
    /// `return`, `break` or `continue` stands in it, which would take the `?? d` as its own.
    pub(crate) fn open_coalesce_group(&mut self) {
        while self.lexer.peek_token("(") {
            let open = self.lexer.link();
            let mut chain = false;
            // Brackets that hold nothing but brackets: the walk meets the inner opener and its
            // own closer at its level, and no other token.
            let (mut met, mut opens) = (0, false);
            self.lexer.cont();
            let closed = self.walk_group(|lexer| {
                chain |= lexer.peek_token("??");
                opens |= met == 0 && lexer.peek_token("(");
                met += 1;
                [",", "..", "..=", "return", "break", "continue"]
                    .iter()
                    .any(|t| lexer.peek_token(t))
            });
            if closed && (chain || (opens && met == 2)) {
                let close = self.lexer.link();
                self.lexer.cont();
                if self.lexer.peek_token("??") {
                    self.lexer.revert_without_group(open, close);
                    continue;
                }
            }
            self.lexer.revert(open);
            return;
        }
    }

    /// Walk from inside a group just opened to its own closer, asking `stop` at each token of
    /// the group's own level.  `true` with the lexer on the closing `)`; `false` when `stop`
    /// answered yes, or at a `;`, another closer or the end of the input.  The caller holds a
    /// [`link`](crate::lexer::Lexer::link) and goes back to it.
    fn walk_group(&mut self, mut stop: impl FnMut(&crate::lexer::Lexer) -> bool) -> bool {
        let mut depth: i32 = 0;
        // The depth to return to as each open interpolation hole closes.
        let mut holes: Vec<i32> = Vec::new();
        loop {
            match self.lexer.peek().has.clone() {
                LexItem::None => return false,
                LexItem::CString(_) => {
                    // Past the string, then the parse's own two questions: does a NESTED
                    // literal still hold a hole open, or did a plain one leave the lexer in
                    // `Formatting`, which `parse_string` loops on?
                    self.lexer.cont();
                    if self.lexer.nested_hole_open() || self.lexer.mode() == Mode::Formatting {
                        self.lexer.set_mode(Mode::Code);
                        holes.push(depth);
                        depth = 0;
                    }
                    continue;
                }
                _ => {}
            }
            if depth == 0 {
                if let Some(&outer) = holes.last() {
                    let closes = if self.lexer.peek_token(":") {
                        self.skip_format_spec_ahead();
                        true
                    } else {
                        self.lexer.peek_token("}")
                    };
                    if closes {
                        if self.lexer.peek_token("}") {
                            self.lexer.set_mode(Mode::Formatting);
                        }
                        holes.pop();
                        depth = outer;
                        continue;
                    }
                } else if stop(&self.lexer) || self.lexer.peek_token(";") {
                    return false;
                }
            }
            if self.lexer.peek_token("(")
                || self.lexer.peek_token("[")
                || self.lexer.peek_token("{")
            {
                depth += 1;
            } else if self.lexer.peek_token(")")
                || self.lexer.peek_token("]")
                || self.lexer.peek_token("}")
            {
                if depth == 0 {
                    return self.lexer.peek_token(")");
                }
                depth -= 1;
            }
            self.lexer.cont();
        }
    }

    /// Read ahead over a `{x:…}` spec, from its `:`, in the modes the spec branch of
    /// [`parse_string`](Self::parse_string) reads it in: the fill and the flags in
    /// `Formatting` mode, where whitespace is a token (a space is a fill), and a width as
    /// code.  Stops on the string the closing `}` resumed — without a width that `}` is
    /// read in `Formatting` mode, which resumes it — or on the `}` itself when the width's
    /// code read it, for the caller to resume.  The one other reader of this grammar is
    /// that branch; this reads the same tokens and computes nothing.
    pub(super) fn skip_format_spec_ahead(&mut self) {
        self.lexer.set_mode(Mode::Formatting);
        self.lexer.cont();
        if let LexItem::Token(t) = self.lexer.peek().has.clone()
            && !SKIP_TOKEN.contains(&t)
        {
            self.lexer.cont();
        }
        let mut flags = OUTPUT_DEFAULT;
        self.string_states(&mut flags);
        let width = self.starts_format_width(&self.lexer.peek().has.clone());
        if width {
            self.lexer.set_mode(Mode::Code);
        }
        let mut depth: i32 = 0;
        loop {
            match self.lexer.peek().has.clone() {
                LexItem::None => return,
                LexItem::CString(_) if !width => return,
                _ => {}
            }
            if self.lexer.peek_token("(")
                || self.lexer.peek_token("[")
                || self.lexer.peek_token("{")
            {
                depth += 1;
            } else if self.lexer.peek_token(")")
                || self.lexer.peek_token("]")
                || self.lexer.peek_token("}")
            {
                if depth == 0 {
                    return;
                }
                depth -= 1;
            }
            self.lexer.cont();
        }
    }

    /// The set a format loop runs before its walk: a keyed source's snapshot (`keyed_snapshot`, as a
    /// `for` statement and a comprehension take it), or — `@FR-I-For` — the hold of a
    /// vector or ordered keyed source that runs a call (`hold_loop_source`), which was handed to
    /// every step, so `"{for p in mk(c) { … }}"` called `mk` per element.  `None` for every other
    /// source, which reads the same place each step.
    fn format_loop_source(&mut self, expr: &mut Value, in_type: &mut Type) -> (u16, Option<Value>) {
        if let Some((sv, fill)) = self.keyed_snapshot(expr, in_type, false) {
            return (sv, Some(fill));
        }
        (
            u16::MAX,
            (matches!(
                in_type.base(),
                Type::Vector(..) | Type::Sorted(..) | Type::Index(..)
            ) && self.ir_has_user_call(expr))
            .then(|| self.hold_loop_source(expr, in_type)),
        )
    }

    // Iterator for
    // <for> ::= <identifier> 'in' <range> '{' <block>
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per kind of source a `for` walks"
    )]
    pub(crate) fn iter_for(&mut self, val: &mut Value, append_value: &mut u16) -> Type {
        if let Some(src_id) = self.lexer.has_identifier() {
            // `@FR-B-Scope` — the name this loop BINDS; its companions hang off it too.
            let id = self.vars.loop_binding(&src_id);
            // Create {id}#index first (always needed, regardless of type).
            let index_var = self.create_var(
                crate::variables::VarName::written(&format!("{id}#index")),
                &self.count_type(),
            );
            let index_var = self.vars.renew_counter(index_var);
            self.vars.defined(index_var);
            self.lexer.token("in");
            let loop_nr = self.vars.start_loop();
            let mut expr = Value::Null;
            let mut in_type = self.parse_in_range(&mut expr, &mut Value::Null, &Type::Null, &id);
            let range_bounds = (self.last_range_from.take(), self.last_range_till.take());
            // A `&vector` ends on its length, as the vector does (`walk_link_as_vector`).
            Self::walk_link_as_vector(&mut in_type);
            let orig_coll_expr = expr.clone();
            let slice_subj = self.slice_source(&expr);
            let walk_src = self.extract_walk_source(&expr, &in_type);
            // A keyed source is walked through its snapshot here as in a `for` statement and a
            // comprehension (`keyed_snapshot`, the one home).  Without it `"{for e in h {…}}"`
            // walked the HASH as if it were a snapshot and read a record number out of its
            // table header: a store panic on both backends.  The scope-exit release frees the
            // scratch, as it does for a comprehension's.
            let named_source = self.name_loop_source(&id, &mut expr, &mut in_type);
            let (fmt_scratch_var, snapshot) = self.format_loop_source(&mut expr, &mut in_type);
            // For text loops: {id}#next drives the loop; {id}#index is saved per-iteration.
            let (iter_var, pre_var) = if super::collections::walks_text(&in_type) {
                let pos_var = self.create_var(
                    crate::variables::VarName::written(&format!("{id}#next")),
                    &self.count_type(),
                );
                self.vars.defined(pos_var);
                (pos_var, Some(index_var))
            } else {
                (index_var, None)
            };
            let var_tp = self.for_type(&in_type);
            *append_value = self.create_unique("val", &Type::Unknown(0));
            let for_var = self.create_loop_var(&id, &var_tp);
            // The body reads the name the program wrote.
            if id != src_id {
                self.vars
                    .set_name(crate::variables::VarName::written(&src_id), for_var);
            }
            self.vars.defined(for_var);
            self.mark_constant_view(for_var, slice_subj.as_ref().unwrap_or(&orig_coll_expr));
            let walk_active = self.begin_walk_replace(walk_src.as_ref().map(|(s, ..)| s));
            let if_step = self.loop_filter(for_var);
            // The source as written, before `iterator` rewrites it: a vector walk ends on its
            // length (`@FR-I-For`), as the statement `for` and the comprehension end.
            let src_coll = expr.clone();
            let mut create_iter = expr;
            super::collections::slice_counter_is_index(&mut create_iter, iter_var, pre_var);
            let it = Type::Iterator(
                Box::new(var_tp.clone()),
                Box::new(Type::Null),
                crate::data::CursorKeeps::NONE,
            );
            let errors_before_iterable = self.lexer.diagnostics().error_count();
            let (iter_next, walk_keep) =
                self.iterator_by_key(&mut create_iter, &in_type, &it, iter_var, pre_var);
            if !self.first_pass && iter_next == Value::Null {
                if self.lexer.diagnostics().error_count() == errors_before_iterable
                    && !self.source_refused
                {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Need an iterable expression in a for statement"
                    );
                }
                // Recovered as a comprehension is: the loop closed, its body read past, and the
                // poison of the error that is told.
                self.vars.finish_loop(loop_nr);
                self.finish_walk_replace(walk_active, None);
                self.skip_braced();
                return Type::Never;
            }
            let fmt_held_var = if fmt_scratch_var == u16::MAX
                && let Some(ref f) = snapshot
                && let Value::Set(hv, _) = f.unspan()
            {
                Some(*hv)
            } else {
                None
            };
            // The snapshot is filled before the walk's init reads it (`append_iter` emits the
            // init first); `Insert` keeps both at the loop's own scope level.
            if let Some(fill) = snapshot
                && fill != Value::Null
            {
                create_iter = Value::Insert(vec![fill, create_iter]);
            }
            if let Some(bind) = named_source {
                create_iter = Value::Insert(vec![bind, create_iter]);
            }
            let mut for_next = v_set(for_var, iter_next);
            self.vars.loop_var(for_var);
            let in_loop = self.in_loop;
            self.in_loop = true;
            let mut block = Value::Null;
            let captures = self.take_is_captures();
            // `@FR-N-Guard` — the body runs again after its end, as a `for` statement's does.
            let body_at = self.lexer.peek().position;
            let range_facts = self.fact_mark();
            self.assume_counter(&range_bounds, for_var);
            let loop_writes = self.loop_writes_begin(&body_at);
            let filter_facts = self.assume_filter(&if_step);
            let format_type = self.parse_block("for", &mut block, &Type::Unknown(0));
            self.loop_writes_end(loop_writes);
            self.place_is_captures(captures, &mut block);
            self.forget_facts(filter_facts);
            self.forget_facts(range_facts);
            self.change_var_type(*append_value, &format_type);
            self.in_loop = in_loop;
            let is_coro = matches!(in_type.base(), Type::Iterator(..))
                && matches!(for_next.unspan(), Value::Set(_, rhs)
                    if matches!(rhs.unspan(), Value::Call(d, _) if self.data.def(*d).name() == "OpCoroutineNext"));
            let existing_step = self.vars.loop_step_var(loop_nr);
            let step_var = self.split_loop_item_view(
                for_var,
                &var_tp,
                &in_type,
                is_coro,
                existing_step,
                &[&orig_coll_expr],
                &mut for_next,
                &[&block, &if_step],
            );
            let loop_state_var = self.vars.loop_state_var(for_var);
            let walk_rw = Self::build_walk_rewrite(
                walk_src,
                fmt_held_var,
                fmt_scratch_var,
                iter_var,
                loop_state_var,
                for_var,
                step_var,
            );
            self.finish_walk_replace(walk_active, walk_rw);
            // `@FR-I-Resume` — the key a resumed walk gave, kept ahead of the filter and body.
            let keep =
                self.walk_keep_reads(walk_keep, step_var, &mut for_next, &[&block, &if_step]);
            let mut lp = vec![for_next];
            let source = if pre_var.is_some() {
                &create_iter
            } else {
                &src_coll
            };
            let end = self.iter_for_end(
                &lp[0],
                source,
                &in_type,
                (iter_var, pre_var),
                step_var,
                &var_tp,
            );
            lp.extend(end);
            lp.extend(keep);
            if step_var != for_var {
                lp.push(v_set(for_var, Value::Var(step_var)));
            }
            if if_step != Value::Null {
                lp.push(v_if(if_step, Value::Null, Value::Continue(0)));
            }
            let result_tp = if let Value::Block(bl) = &block {
                bl.result.clone()
            } else {
                var_tp.clone()
            };
            lp.push(block);
            let tp = Type::Iterator(
                Box::new(format_type),
                Box::new(Type::Null),
                crate::data::CursorKeeps::NONE,
            );
            // For text loops, extra_init holds v_set(index_var, 0) which must be emitted at
            // the same scope level as the iterator init (outside the loop) so the slot
            // assigner sees {id}#index as live across the entire loop body.
            let extra_init = if let Some(idx_var) = pre_var {
                Box::new(v_set(idx_var, Value::Int(0)))
            } else {
                Box::new(Value::Null)
            };
            // The text source's bind and cursor init stand in the loop's own prelude
            // (`iter_init_steps`): kept as their nested block, `c#next` was that block's local,
            // its slot reused by `c#count` after it, and a text walk never ended.
            *val = Value::Iter(
                for_var,
                Box::new(Value::Insert(super::collections::iter_init_steps(
                    create_iter,
                ))),
                Box::new(v_block(lp, result_tp, "Iter For")),
                extra_init,
            );
            self.vars.finish_loop(loop_nr);
            return tp;
        }
        diagnostic!(self.lexer, Level::Error, "Expect variable after for");
        Type::Null
    }

    /// Where a format string's `for` ends — where a comprehension's does (`vectors.rs`): a text
    /// on its position (`@FR-I-Text`), a vector on its length, anything else on its
    /// item's null test (`item_absent`, `@FR-I-For`) — never on the item's truthiness, which
    /// stopped a `boolean` walk at its first `false` and refused a vector or struct-enum item.
    /// `source` is the text the walk reads, or the vector as written before
    /// `iterator` rewrote it; `cursor` is the walk's counter and a text walk's index.
    fn iter_for_end(
        &mut self,
        for_next: &Value,
        source: &Value,
        in_type: &Type,
        cursor: (u16, Option<u16>),
        for_var: u16,
        var_tp: &Type,
    ) -> Vec<Value> {
        let (iter_var, pre_var) = cursor;
        if let Some(idx) = pre_var {
            let tcn = self.data.def_nr("OpTextCharacterNullable");
            let coll =
                super::collections::find_text_coll(for_next, tcn).unwrap_or_else(|| source.clone());
            return self.text_loop_break(&coll, idx);
        }
        if matches!(in_type.base(), Type::Vector(_, _)) {
            let reversible =
                for_next.any_node(&mut |n| matches!(n, Value::Block(bl) if bl.name == "rev step"));
            return self.vector_loop_break(source, iter_var, reversible);
        }
        if matches!(in_type.base(), Type::Iterator(..)) {
            return Vec::new();
        }
        let absent = self.item_absent(for_var, var_tp);
        vec![v_if(
            absent,
            v_block(vec![Value::Break(0)], Type::Void, "break"),
            Value::Null,
        )]
    }

    /// Resolve one slice bound to a valid `[0, len]` index: a negative bound
    /// counts from the end (`b + len`), an inclusive end is shifted to its
    /// exclusive form (`b + 1`) so a single clamp path serves both, and the
    /// result is clamped into range.  This keeps a vector slice's iteration
    /// endpoints in bounds so it never runs off either side (`@FR-Slice-Value`).
    /// `len_var` must already hold `OpLengthVector(base)`; `bound` should be a
    /// `Var` so the duplicated reads below cost nothing and re-run no effects.
    fn slice_clamp_bound(&mut self, bound: Value, len_var: u16, inclusive_end: bool) -> Value {
        // from-end: (b < 0) ? b + len : b
        let is_neg = self.conv_op(
            "<",
            bound.clone(),
            Value::Int(0),
            self.count_type(),
            self.count_type(),
        );
        let add_len = self.conv_op(
            "+",
            bound.clone(),
            Value::Var(len_var),
            self.count_type(),
            self.count_type(),
        );
        let resolved = v_if(is_neg, add_len, bound);
        let resolved = if inclusive_end {
            self.conv_op(
                "+",
                resolved,
                Value::Int(1),
                self.count_type(),
                self.count_type(),
            )
        } else {
            resolved
        };
        // clamp high to len: (len < r) ? len : r   (loft has `<`/`<=`, not `>`)
        let gt_len = self.conv_op(
            "<",
            Value::Var(len_var),
            resolved.clone(),
            self.count_type(),
            self.count_type(),
        );
        let hi = v_if(gt_len, Value::Var(len_var), resolved);
        // clamp low: (r < 0) ? 0 : r
        let lt_zero = self.conv_op(
            "<",
            hi.clone(),
            Value::Int(0),
            self.count_type(),
            self.count_type(),
        );
        v_if(lt_zero, Value::Int(0), hi)
    }

    // range ::= rev(<expr> '..' ['='] <expr>) | <expr> [ '..' ['='] <expr> ]
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_in_range_body(
        &mut self,
        expr: &mut Value,
        data: &mut Value,
        subject_tp: &Type,
        name: &str,
        in_type: Type,
        reverse: bool,
    ) -> Type {
        // `@FR-I-Range`, `@FR-I-For` — `x` is the VALUE, and a range's bounds are values taken
        // once: a bound held behind a `&` (a `&integer` parameter) types the range by what it
        // refers to.  Typed `&integer`, the hidden start, the counter and `x` were references
        // to the caller's variable, so each step wrote it: `a..=5` answered `null` and left the
        // caller's `4` at `6`, `a..6` never ended, and the C backend refused the program.
        let in_type = match in_type {
            Type::RefVar(pointee) => *pointee,
            // A `τ?` start keeps its `?`: the bound's absence is `(I-RangeNull)`'s to judge.
            nullable @ Type::Optional(_) => nullable,
            other => other,
        };
        let mut incl = self.lexer.has_token("=");
        // A range over no subject (`a..b`), as against a slice (`v[a..b]`): read before the
        // subject is named below.
        let plain_range = *data == Value::Null;
        // loft#1521 — the slice's SUBJECT is evaluated once for the length and again for every
        // element read, so a subject that is not free to repeat is NAMED here, once, and every
        // use below reads the name.  Measured before this: `src(c)[0..2]` called `src` FOUR
        // times on both backends, and a `vn?[0..2]` rebuilt the discharge default's work-ref
        // store per read — the second build re-minted the store IN PLACE while the previous
        // view of it was being freed, so `OpSetInt4` wrote into a freed store.
        //
        // `(Slice-Value)` governs the RESULT and says nothing about the subject's evaluation
        // count; the principle is already written for the neighbouring construct, in
        // `(E-Asgn-Compound)` — *the place evaluates exactly once* — for exactly this hazard.
        // `is_repeatable_place` is the shared answer to "is repeating this free?", and the
        // name BORROWS (`skip_free` + `inline_ref`: no allocation of its own, and whatever
        // built the value keeps the release), so a plain `v[a..b]` and a projection subject
        // are untouched and gain no copy.
        // Built here rather than at its use below, so the naming set is the FIRST statement in
        // it and the length and bounds already read the name.
        let mut iter_prelude = Vec::new();
        // `*data != Value::Null` is also what says `subject_tp` is a real type: the three
        // callers that pass no subject pass `Type::Null` beside it, and a fourth that ever
        // passed a subject without its type would fall out at `named == u16::MAX`.
        if self.names_slice_source(data, subject_tp) {
            iter_prelude.push(self.name_slice_source(data, subject_tp));
        } else if *data != Value::Null && !Self::is_repeatable_place(&self.data, data) {
            let named = self.vars.work_refs(subject_tp, &mut self.lexer);
            if named != u16::MAX {
                // …unless nothing else keeps it.  A CALL whose result carries no deps hands
                // back a FRESH store — a native `arguments()`, the `split` kernel — which no
                // caller buffer holds, so the name is its only owner, exactly as the bind
                // `x = arguments()` owns it (@FR-O-Owner).  Borrowing there leaked the whole
                // subject on both backends.  A loft function's result arrives in its caller
                // buffer (an `inline_container` block, not a bare call) and a discharge
                // default in its work-ref, and both keep the release.
                // A PROJECTION is no fresh store, deps or not: `held(c, h).v[1..3]`
                // reads a field of the call's result, whose `inline_container` keeps the
                // release, and owning it freed that store a second time (`@FR-H-FreeTwice`).
                // Nor is the read of a handle a record holds: in a closure body a captured
                // vector is `OpGetDbRef(__closure, …)`, and the record keeps its release.
                let fresh = matches!(data.unspan(), Value::Call(d, _)
                        if !crate::use_analysis::is_projection_op(&self.data, *d)
                            && self.data.def(*d).name() != "OpGetDbRef")
                    && subject_tp.deps_ref().is_none_or(|d| d.is_empty())
                    && !matches!(subject_tp.base(), Type::Text(_));
                if !fresh {
                    self.vars.set_skip_free(named);
                    self.vars.mark_inline_ref(named);
                }
                iter_prelude.push(v_set(named, data.clone()));
                *data = Value::Var(named);
            }
        }
        // O8.5 (`@FR-I-Comp`): capture range bounds for const-unroll detection — of a RANGE
        // only.  A slice's bounds (`data` set) are positions in a vector, an end below zero
        // counting from its end; read as the integers `0..-1` they made
        // `[for x in v[..-1] { x }]` an empty range, folded to `[]` (`@FR-Slice-Value`).
        let pure_range = *data == Value::Null;
        let start = pure_range.then(|| expr.clone());
        let mut till = Value::Null;
        // `@FR-I-RangeFrom` — `for i in a.. { … }` has no end: it counts up until the body
        // leaves (`break`, `return`), as a Rust `RangeFrom` does.  With nothing
        // sliced, a `{` right after the `..` is the loop's body, never a bound — read as
        // the bound, it made the body an expression (`break` "outside a loop") and compared
        // the counter with its value.  Lowered as `a..=MAX`: `(I-RangeIncl)` already stops
        // exactly after the type's maximum, so the counter never has to overflow.
        // The maximum is the START's type's (loft#2275): a start of a declared narrow width
        // (`u8`, `i16`, `u32`, …) stops after its type's maximum, where `i64::MAX` ran the
        // counter past every value the loop variable's type holds.  A computed `integer`
        // keeps `i64::MAX`: its spec's `max` describes a value, not the type's storage.
        let mut open_end_tp = None;
        let whole_enum = std::mem::take(&mut self.whole_enum_range);
        let range_from = *data == Value::Null && !incl && self.lexer.peek_token("{");
        // The coding standard's census (`crate::cs_census`): a counter with no end of its own.
        // A plain enum's open end is its last variant, so that range has one.
        self.last_range_open =
            Some(range_from && !whole_enum && !matches!(in_type.base(), Type::Enum(..)));
        let mut open_end = whole_enum || range_from;
        if open_end {
            incl = true;
            till = Value::Long(i64::MAX);
            if let Type::Integer(spec) = in_type.base()
                && spec.forced_size.is_some_and(|n| n.get() < 8)
            {
                till = Value::Long(spec.max);
                open_end_tp = Some(in_type.base().clone());
            }
        }
        // `rev(a..)`: the `)` closing the `rev(` ends the range, so its end is OPEN — read as
        // an expression, that `)` gave a null end.  `@FR-I-Enum` — a plain enum's open end is
        // its last variant, so `rev(Gr..)` walks down from it (the enum lowering below sets the
        // end).  `@FR-I-RangeFrom` — over integers or characters there is no last value to
        // start from, so it is refused, in the words the cursor spelling uses.  A slice's open
        // end is the subject's length, read below.
        if reverse && *data == Value::Null && !incl && !open_end && self.lexer.peek_token(")") {
            if !self.first_pass && !matches!(in_type.base(), Type::Enum(..)) {
                diagnostic!(self.lexer, Level::Error, "{REV_OPEN_RANGE}");
            }
            open_end = true;
            incl = true;
            till = Value::Long(i64::MAX);
        }
        // Where the end bound was WRITTEN, for a diagnostic about it; an open end has none.
        let mut till_at: Option<Position> = None;
        let mut slice_open_end = false;
        let mut till_tp = if let Some(tp) = open_end_tp {
            tp
        } else if till != Value::Null {
            crate::data::I64.clone()
        } else if self.lexer.peek_token("]")
            || (reverse && *data != Value::Null && self.lexer.peek_token(")"))
        {
            // `@FR-Slice-Value` — an end that is not WRITTEN is the subject's length.  A
            // reversed slice closes its range with the `rev(`'s `)` (`v[rev(1..)]`), not with
            // the `]`; read as an expression, that `)` gave a null end and an empty slice.
            slice_open_end = *data != Value::Null;
            till = if *data == Value::Null {
                Value::Int(i32::MAX)
            } else {
                self.cl("OpLengthVector", std::slice::from_ref(data))
            };
            in_type.clone()
        } else {
            till_at = Some(*self.lexer.peek_pos());
            if self.range_end_casts_to_cursor() {
                // `@FR-I-Cursor` — refused once; the end is read and then stood in for by the
                // start, so the cursor it became is not compared with the counter.
                self.refuse_range_end_cast();
                self.expression(&mut till);
                till = expr.clone();
                in_type.clone()
            } else {
                self.expression(&mut till)
            }
        };
        // `@FR-I-Range`, `@FR-I-Enum` — a range walks integers, characters or a plain enum's
        // variants.  Any other start is refused here, once, before the lowering below builds the
        // counter's `+ 1` and its compare with the end, whose operator errors were all a reader
        // got for `Ci { r: 1 }..`, `"a".."c"` or `true..false`; a `float` start ran on the
        // interpreter and was refused by the C backend.  The start then stands in at `0`, so
        // nothing cascades from it.
        till_tp = match till_tp {
            Type::RefVar(pointee) => *pointee,
            // A `τ?` end keeps its `?`, as the start does.
            nullable @ Type::Optional(_) => nullable,
            other => other,
        };
        let mut in_type = in_type;
        if *data == Value::Null
            && let Some(why) = self.range_start_refusal(&in_type)
        {
            diagnostic!(self.lexer, Level::Error, "{why}");
            *expr = Value::Int(0);
            till = Value::Int(0);
            in_type = crate::data::I64.clone();
            till_tp = crate::data::I64.clone();
        }
        // `@FR-I-Enum` — a range of a plain enum's variants (`Red..=Blue`, `Green..`) walks
        // them in declaration order: the range runs over their ordinals `1..=n`, and only the
        // value the loop binds is the variant again (below).  An open end is the last variant.
        // The counters were enum-typed and stored integers, which the C backend refused.
        let enum_range = match in_type.base() {
            Type::Enum(e, struct_enum, _) if *data == Value::Null => {
                if *struct_enum {
                    // A variant that carries fields has no value until its fields are given,
                    // so there is nothing to bind it to: name what lists them instead.
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`for` walks the variants of an enum without fields, and `{}`'s variants \
                         carry fields — `type_of(x).variants` lists their names",
                        in_type.base().source_name(&self.data)
                    );
                }
                Some((in_type.clone(), *e))
            }
            _ => None,
        };
        let in_type = if let Some((etp, e)) = &enum_range {
            let variants = self
                .data
                .children_of(*e)
                .filter(|&c| self.data.def_type(c) == crate::data::DefType::EnumValue)
                .count();
            // Which enum, not only "an enum": `is_same` answers the shape, and any two enums
            // share it.
            let same_enum = matches!(till_tp.base(), Type::Enum(t, _, _) if t == e);
            if !open_end && !till_tp.is_unknown() && !same_enum {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a range of `{}` ends at a `{}`: both ends are variants of one enum",
                    etp.base().source_name(&self.data),
                    till_tp.base().source_name(&self.data)
                );
            }
            let start = std::mem::replace(expr, Value::Null);
            *expr = self.cl("OpConvIntFromEnum", &[start]);
            till = if open_end {
                Value::Int(i32::try_from(variants).unwrap_or(i32::MAX))
            } else {
                let end = std::mem::replace(&mut till, Value::Null);
                self.cl("OpConvIntFromEnum", &[end])
            };
            till_tp = crate::data::I64.clone();
            crate::data::I64.clone()
        } else {
            // `@FR-Op-EnumNum` — a number range that ends at a plain enum asks for its variant
            // number without an `as`: refused at the range, naming the cure, and the end read
            // as that number so the lowering's own test says nothing more.
            if !open_end
                && matches!(in_type.base(), Type::Integer(..))
                && !matches!(till_tp, Type::Optional(_))
                && matches!(till_tp.base(), Type::Enum(_, false, _))
            {
                if !self.first_pass {
                    let cure = self.enum_number_cure(&till_tp, &in_type);
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a range of `{}` ends at a `{}`{cure}",
                        in_type.base().source_name(&self.data),
                        till_tp.base().source_name(&self.data)
                    );
                }
                let end = std::mem::replace(&mut till, Value::Null);
                till = self.cl("OpConvIntFromEnum", &[end]);
                till_tp = crate::data::I64.clone();
            }
            in_type
        };
        // The end's type as written, for the element type's join below (`till_tp` is moved
        // into the lowering).
        let end_tp = till_tp.clone();
        // The largest value the range yields, where the end says it: `..=b` yields `b`, `..b`
        // one less.  A start type that holds it needs no widening, so `u8_start..=255` stays
        // a `u8` range.
        let end_fits_start = self.int_range(&till).is_some_and(|(_, hi)| {
            let last = if incl { hi } else { hi.saturating_sub(1) };
            matches!(in_type.base(), Type::Integer(spec)
                if last <= spec.max && last >= i64::from(spec.min))
        });
        // O8.5: store the bounds (the end adjusted for inclusive ranges), after the end was read:
        // a range inside it recorded its own.
        self.last_range_from = start;
        if !pure_range {
            self.last_range_till = None;
        } else if incl {
            // 0..=9 means till is 9, but the range includes 9.
            // Store till+1 so the unroller can use from..till_exclusive.
            if let Value::Int(t) = &till {
                self.last_range_till = Some(Value::Int(t + 1));
            } else {
                self.last_range_till = None;
            }
        } else {
            self.last_range_till = Some(till.clone());
        }
        // @PLN102 strict-index lint — for a pure exclusive `for i in 0..len(X)` range, record
        // X's `VecKey` on the current loop so a mismatched-vector index (`w[i]` with `w != X`)
        // can be flagged under `LOFT_LINT_STRICT_INDEX`. Only a bare `len(<addressable vector>)`
        // upper bound qualifies; `0..n`, `0..=len(X)` (inclusive), and slices do not.
        // `len(v)` stays as the `len` builtin call at parse time; `LengthVector` is the internal
        // slice-bound form. Match both, mirroring the bounds-proof recogniser in `operators.rs`
        // (`matches!(name, "len" | "LengthVector")`).
        // A bound HELD IN A LOCAL (`n = len(s); for i in 0..n`) counts as the same
        // bound: `len_bound_locals` carries `len(X)` forward from the assignment.
        // That form is not a stylistic variant — it is the one the published `cbor`
        // encoder shipped, so a lint that only sees the inline `0..len(X)` would have
        // missed the real bug.
        if *data == Value::Null && !incl {
            let vk = match till.unspan() {
                Value::Call(d, largs)
                    if matches!(
                        self.data.def(*d).original_name().as_str(),
                        "len" | "LengthVector"
                    ) && largs.len() == 1 =>
                {
                    crate::parser::operators::vec_key(&largs[0], &self.data)
                }
                Value::Var(n) => self.vars.len_bound_locals.get(n).copied(),
                _ => None,
            };
            if let Some(vk) = vk {
                self.vars.set_loop_len_bound(vk);
            }
        }
        // @FR-I-For, @FR-I-Range — `it := ⟨0, src⟩`: a range's bounds are VALUES, taken once
        // before the first round.  The lowering spells the end in the per-round test (and the
        // start too, in the reverse and null-encoded forms), so a bound that is not a literal
        // is bound to a hidden local here and every spelling reads the local.  Before, a
        // bound was re-read each round: `for i in 0..m { m = 10 }` ran ten rounds, and
        // `0..=f()` called `f` nine times for three rounds, on both backends.  The variables a
        // bound reads are recorded on the loop, so a body that writes one is told the write
        // no longer moves the end (`loop-source-written`).  A slice clamps and binds its own
        // bounds below.
        if *data == Value::Null {
            // `@FR-I-RangeNull` — a bound that is `null` where it is WRITTEN can never yield a
            // round, so it is refused here rather than lowered: the loop it spells never runs.
            // Judged on the second pass only: on the first, a call to a function declared
            // further down the file (`0..layer_count(ly)`) parses as a `Null` placeholder.
            if !self.first_pass
                && (matches!(expr.unspan(), Value::Null) || matches!(till.unspan(), Value::Null))
            {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a range bound is `null`, so this loop never runs"
                );
            }
            for bound in [&*expr, &till] {
                self.record_source_places(bound);
            }
            // A bound that folds to a constant (`-3`, `2 * 4`) is written as that literal: the
            // lowering's literal-start forms and the native range proofs key on a literal.
            for bound in [&mut *expr, &mut till] {
                if let Some(c @ (Value::Int(_) | Value::Long(_))) =
                    crate::const_eval::const_eval(bound, &self.data)
                {
                    *bound = c;
                }
            }
            if !matches!(expr.unspan(), Value::Int(_) | Value::Long(_)) {
                let lo = self.create_unique("range_start", &in_type);
                iter_prelude.push(v_set(lo, std::mem::replace(expr, Value::Var(lo))));
            }
            if !matches!(till.unspan(), Value::Int(_) | Value::Long(_)) {
                let hi = self.create_unique("range_end", &till_tp);
                iter_prelude.push(v_set(hi, std::mem::replace(&mut till, Value::Var(hi))));
            }
            // `@FR-I-RangeNull` — a bound only known at run time that turns out `null` makes
            // the range EMPTY.  Without this a null start never advances (`null + 1` is null,
            // and `null` orders below every end) and the loop runs forever — or, on native,
            // counts up from the null sentinel.  A null END already gives zero rounds under
            // the order, so only a start that is not a literal needs the guard, and it runs
            // ONCE, before the first round: a null bound resets the pair to `1` and `0`, which
            // is empty in every form (`a..b`, `a..=b`, `a..`, and each reversed).  A literal
            // end below the type's maximum keeps its literal — the start is moved past it
            // instead — so a counted loop keeps its literal-end lowering.
            if let Value::Var(lo) = *expr.unspan() {
                let lit = |tp: &Type, n: i64| -> Value {
                    match tp.base() {
                        Type::Integer(spec) if spec.max > i64::from(i32::MAX) => Value::Long(n),
                        _ => Value::Int(i32::try_from(n).unwrap_or(i32::MAX)),
                    }
                };
                let past_end = match till.unspan() {
                    Value::Int(t) => Some(i64::from(*t) + i64::from(incl)),
                    _ => None,
                };
                // The guard is ONE statement, a block named `Range null guard`, so a rewrite
                // that matches this prelude by its shape (`compact::match_loop`) can step over
                // it rather than decline the loop.
                let mut guard = Vec::new();
                if let Some(past) = past_end {
                    let start_null = self.single_op("!", Value::Var(lo), in_type.clone());
                    guard.push(v_if(
                        start_null,
                        v_set(lo, lit(&in_type, past)),
                        Value::Null,
                    ));
                } else {
                    if !matches!(till.unspan(), Value::Var(_)) {
                        let hi = self.create_unique("range_end", &till_tp);
                        iter_prelude.push(v_set(hi, std::mem::replace(&mut till, Value::Var(hi))));
                    }
                    if let Value::Var(hi) = *till.unspan() {
                        for bound in [lo, hi] {
                            let tp = if bound == lo { &in_type } else { &till_tp };
                            let is_null = self.single_op("!", Value::Var(bound), tp.clone());
                            guard.push(v_if(
                                is_null,
                                v_block(
                                    vec![v_set(lo, lit(&in_type, 1)), v_set(hi, lit(&till_tp, 0))],
                                    Type::Void,
                                    "empty range",
                                ),
                                Value::Null,
                            ));
                        }
                    }
                }
                iter_prelude.push(v_block(guard, Type::Void, crate::data::RANGE_NULL_GUARD));
            }
        }
        // `@FR-Slice-Value`: a vector slice (`data` present, not a pure `0..n` range) must
        // resolve negative bounds from the end and clamp into `[0, len]`, else the
        // iteration endpoints run off an edge: a negative end breaks immediately
        // (silent empty), a negative start wraps past the end, and an over-range
        // end reads OOB nulls/garbage in raw iteration.  Both bounds are bound to
        // temps (evaluated once) and clamped; the slice then runs as a plain
        // exclusive range, so pure ranges keep their raw bounds untouched.
        let raw_slice_bounds = (*data != Value::Null).then(|| {
            (
                expr.clone(),
                in_type.clone(),
                if slice_open_end {
                    Value::Int(0)
                } else {
                    till.clone()
                },
                if slice_open_end {
                    self.count_type()
                } else {
                    till_tp.clone()
                },
                incl,
                slice_open_end,
                reverse || self.reverse_iterator,
            )
        });
        if *data != Value::Null {
            let len_var = self.create_unique("slice_len", &self.count_type());
            let lo_var = self.create_unique("slice_lo", &self.count_type());
            let hi_var = self.create_unique("slice_hi", &self.count_type());
            iter_prelude.push(v_set(
                len_var,
                self.cl("OpLengthVector", std::slice::from_ref(data)),
            ));
            // @FR-N-Store — a slice bound is an index, and "a null index reads null": a bound
            // whose type is `τ?` is read ONCE into a temp of its own type and tested before the
            // clamp, which would read the null as a position.  A null bound leaves the pair
            // empty, so a walk takes no round (`@FR-I-RangeNull`), and `_slice_null` tells a bind
            // to leave its local ABSENT (`Parser::materialize_iterator`, loft#2306).
            let mut null_flag = None;
            let mut null_tests = Vec::new();
            for (bound, tp, name, at) in [
                (&mut *expr, &in_type, "slice_from", None),
                (&mut till, &till_tp, "slice_till", till_at),
            ] {
                if matches!(tp, Type::Optional(_)) {
                    // The end bound is a slot, as a single index and a text slice's bound are:
                    // a `τ?` stored into it warns, on the bound as written (an open end has
                    // none).  The start is asked where it is parsed, in `parse_in_range`.
                    if let Some(at) = at {
                        let mut probe = bound.clone();
                        self.convert_store_lenient(
                            &mut probe,
                            tp,
                            &crate::data::I32,
                            "the index",
                            Some(&at),
                        );
                    }
                    let raw = self.create_unique(name, tp);
                    iter_prelude.push(v_set(raw, std::mem::replace(bound, Value::Var(raw))));
                    null_tests.push(self.single_op("!", Value::Var(raw), tp.clone()));
                }
            }
            if let Some(last) = null_tests.pop() {
                let flag = self.create_unique("slice_null", &Type::Boolean);
                let test = null_tests
                    .into_iter()
                    .rev()
                    .fold(last, |rest, t| v_if(t, Value::Boolean(true), rest));
                iter_prelude.push(v_set(flag, test));
                null_flag = Some(flag);
            }
            iter_prelude.push(v_set(lo_var, expr.clone()));
            let lo = self.slice_clamp_bound(Value::Var(lo_var), len_var, false);
            iter_prelude.push(v_set(lo_var, lo));
            iter_prelude.push(v_set(hi_var, till.clone()));
            let hi = self.slice_clamp_bound(Value::Var(hi_var), len_var, incl);
            iter_prelude.push(v_set(hi_var, hi));
            if let Some(flag) = null_flag {
                iter_prelude.push(v_if(
                    Value::Var(flag),
                    v_block(
                        vec![v_set(lo_var, Value::Int(0)), v_set(hi_var, Value::Int(0))],
                        Type::Void,
                        "null slice bound",
                    ),
                    Value::Null,
                ));
            }
            *expr = Value::Var(lo_var);
            till = Value::Var(hi_var);
            till_tp = self.count_type();
            incl = false;
        }
        // The loop counter is named after the binder — which COLLIDES for `_`, the one
        // binder people write more than once in a function.  Two `for _ in 0..n` loops
        // both bind `_#index`, so the inner loop's counter IS the outer's: the inner
        // runs to its end, the outer sees an exhausted counter and stops after ONE
        // iteration.  Silently: `for _ in 0..3 { for _ in 0..4 { … } }` counted 4
        // instead of 12 on both backends, and a two-layer world file saved correctly
        // then loaded back with one layer, reporting success (moros H5 / H8).
        //
        // `_` is exempt from the C61 nested-same-name guard in `parse_for_iter_setup`
        // — it has to be, since `_` must work across different element types in one
        // function — so nothing else was left to catch this.
        //
        // Give each `_` loop its own counter, the same way `$` already does. The
        // VISIBLE binding is untouched, so a body that reads `_` is unaffected; only
        // the hidden companion becomes distinct.
        let ivar = if name == "$" || name == "_" {
            self.create_unique("index", &in_type.clone())
        } else {
            let counter = self.create_var(
                crate::variables::VarName::written(&format!("{name}#index")),
                &in_type,
            );
            self.vars.renew_counter(counter)
        };
        let mut ls = Vec::new();
        // A `rev(...)` wrapping a slice subscript (`rev(v[2..5])`) arrives via the
        // reverse_iterator flag: the inner subscript parse never sees the `rev`
        // token, so `reverse` (the param) is false here.  Honour the flag for the
        // loop direction and consume it.  The closing `)` for that form is consumed
        // by the enclosing `parse_in_range`, so only the `rev(range)` param drives
        // the `token(")")` below — leave that gated on `reverse`.
        let want_reverse = reverse || self.reverse_iterator;
        self.reverse_iterator = false;
        // The counter's init: the typed null for the null-encoded form, the plain value
        // for a form whose first step needs no "not started yet" state.
        let mut counter_init: Option<Value> = None;
        // `@FR-I-Range` lowers to ONE compare and ONE step per iteration.  A start that is
        // not a literal cannot seed the counter at `a - 1` — that is unrepresentable when
        // `a` is the type's minimum, where `a - 1` IS the null sentinel — so such a loop
        // runs a second counter, `next`, that starts AT `a`: the bound is tested against
        // `next`, `next` is yielded into the visible counter, then stepped.  Every value
        // the compare and the step see is the one the null-encoded form computed, so a
        // null bound, a start at the type minimum and an inclusive end at the type maximum
        // behave as before, and the visible counter (`i#index`, readable in the body) is
        // never a step ahead of `i`.  The null-encoded form — `if !i#index { a } else
        // { i#index + 1 }` — paid a null test and a select on every iteration, half the
        // cost of a tight loop (@PLN157 § V-ab).
        //
        // `LOFT_NO_NEXT_COUNTER=1` emits the null-encoded form on both backends
        // (`@FR-R-Switch`): the before-half of an A/B, and the first bisect step for a
        // wrong value out of a counted loop whose start is not a literal.
        let next_counter = crate::env_once!(std::env::var_os("LOFT_NO_NEXT_COUNTER").is_none());
        let mut next_init: Option<Value> = None;
        if want_reverse {
            if incl && next_counter {
                // rev(a..=b): `next` starts at b, is yielded, then steps down.
                let nxt = self.create_unique("next", &in_type);
                next_init = Some(v_set(nxt, till));
                let test =
                    self.conv_op("<", Value::Var(nxt), expr.clone(), in_type.clone(), till_tp);
                ls.push(v_if(test, Value::Break(0), Value::Null));
                ls.push(v_set(ivar, Value::Var(nxt)));
                let step = self.conv_op(
                    "-",
                    Value::Var(nxt),
                    Value::Int(1),
                    in_type.clone(),
                    self.count_type(),
                );
                ls.push(v_set(nxt, step));
            } else {
                if incl {
                    ls.push(v_set(
                        ivar,
                        v_if(
                            self.single_op("!", Value::Var(ivar), in_type.clone()),
                            till,
                            self.conv_op(
                                "-",
                                Value::Var(ivar),
                                Value::Int(1),
                                in_type.clone(),
                                self.count_type(),
                            ),
                        ),
                    ));
                } else {
                    // rev(a..b): the counter starts AT b and steps before the test, so
                    // the first value is b - 1 and no "not started yet" state is needed.
                    if next_counter {
                        counter_init = Some(till);
                    } else {
                        ls.push(v_if(
                            self.single_op("!", Value::Var(ivar), in_type.clone()),
                            v_set(ivar, till),
                            Value::Null,
                        ));
                    }
                    let step = self.conv_op(
                        "-",
                        Value::Var(ivar),
                        Value::Int(1),
                        in_type.clone(),
                        self.count_type(),
                    );
                    ls.push(v_set(ivar, step));
                }
                let test = self.conv_op(
                    "<",
                    Value::Var(ivar),
                    expr.clone(),
                    in_type.clone(),
                    till_tp,
                );
                ls.push(v_if(test, Value::Break(0), Value::Null));
            }
        } else {
            // @PLN157 P3b — a forward loop over a literal non-negative `lo` needs no
            // second counter either: the one counter starts at `lo - 1` (folded here) and
            // every iteration is one increment and one compare.  The break test needs no
            // proof — a null bound is i64::MIN, which sorts below every `lo` under the
            // plain order exactly as under the sentinel-aware one, so both forms run such
            // a loop zero times.  Declined for a counter whose spec cannot hold `lo - 1`
            // in range — a narrow unsigned counter's -1 IS its null sentinel — which takes
            // the `next` form instead.
            let plain_init = match (expr.unspan(), &in_type) {
                (Value::Int(lo), Type::Integer(spec))
                    if *lo >= 0 && i64::from(spec.min) < i64::from(*lo) =>
                {
                    Some(lo - 1)
                }
                _ => None,
            };
            let cmp = if incl { "<" } else { "<=" };
            let step = self.conv_op(
                "+",
                Value::Var(ivar),
                Value::Int(1),
                in_type.clone(),
                self.count_type(),
            );
            // `@FR-I-RangeIncl` — an INCLUSIVE range stops on the value it just
            // yielded, BEFORE the step, so it never has to represent `till + 1`.  The overshoot
            // test below cannot do that job when `till` is the type's maximum: the step
            // overflows to the null sentinel (`i64::MIN` for `integer`), and `till < null` is
            // false under the plain order — so the loop either restarts (the null-init form
            // reads the sentinel as "not started yet") or runs on with `i = null` forever.
            //
            // Both spellings of the counter take this test unchanged.  In the plain-counter
            // form `i` starts at `lo - 1`, so `i == till` on entry is exactly the empty range
            // `lo..=lo-1`, where breaking is the right answer; in the null-init form `i` starts
            // at the sentinel, which equals `till` only when `till` is itself null — a range
            // that already ran zero times.  So no "have we started" test is needed, and the
            // cost is one compare in `..=` loops only.
            //
            // Skipped entirely when the end is a CONSTANT strictly below the type's maximum
            // (`0..=9`), where the step cannot overflow — that keeps @PLN157 § V-ab's counted
            // loop at one increment and one compare for the common form.
            // `@FR-N-Shape` — the scrutinee is PEELED (`base()`), so a nullable loop type is
            // asked the same question as its dense twin rather than falling through the match
            // and taking the test it does not need.
            let end_can_reach_max = !matches!(
                (till.unspan(), in_type.base()),
                (Value::Int(t), Type::Integer(spec)) if i64::from(*t) < spec.max
            );
            if incl && end_can_reach_max {
                let reached = self.conv_op(
                    "==",
                    Value::Var(ivar),
                    till.clone(),
                    in_type.clone(),
                    till_tp.clone(),
                );
                ls.push(v_if(reached, Value::Break(0), Value::Null));
            }
            if let Some(init) = plain_init {
                counter_init = Some(Value::Int(init));
                ls.push(v_set(ivar, step));
                let test = self.conv_op(cmp, till, Value::Var(ivar), till_tp, in_type.clone());
                ls.push(v_if(test, Value::Break(0), Value::Null));
            } else if next_counter {
                let nxt = self.create_unique("next", &in_type);
                next_init = Some(v_set(nxt, expr.clone()));
                let test = self.conv_op(cmp, till, Value::Var(nxt), till_tp, in_type.clone());
                ls.push(v_if(test, Value::Break(0), Value::Null));
                ls.push(v_set(ivar, Value::Var(nxt)));
                let next_step = self.conv_op(
                    "+",
                    Value::Var(nxt),
                    Value::Int(1),
                    in_type.clone(),
                    self.count_type(),
                );
                ls.push(v_set(nxt, next_step));
            } else {
                ls.push(v_set(
                    ivar,
                    v_if(
                        self.single_op("!", Value::Var(ivar), in_type.clone()),
                        expr.clone(),
                        step,
                    ),
                ));
                let test = self.conv_op(cmp, till, Value::Var(ivar), till_tp, in_type.clone());
                ls.push(v_if(test, Value::Break(0), Value::Null));
            }
        }
        ls.push(if enum_range.is_some() {
            self.cl("OpCastEnumFromInt", &[Value::Var(ivar)])
        } else {
            Value::Var(ivar)
        });
        // The loop init runs once before iteration.  For a slice it carries the
        // bound-clamp prelude (len/lo/hi temps) ahead of the iterator-var reset;
        // `iterator()` keeps this init slot (it drops only `extra_init`), so the
        // clamp is emitted on both the for-loop and the materialisation paths.
        let init_ivar = v_set(ivar, counter_init.unwrap_or_else(|| self.null(&in_type)));
        // The second counter is seeded in the init, ahead of the visible counter's reset.
        if let Some(seed) = next_init {
            iter_prelude.push(seed);
        }
        let iter_init = if iter_prelude.is_empty() {
            init_ivar
        } else {
            // `Insert` is a flat statement sequence, NOT a scoped block: the clamp
            // temps must live across the loop body, so they cannot sit in a nested
            // block scope (its slots are reclaimed on block exit — two-zone design).
            iter_prelude.push(init_ivar);
            Value::Insert(iter_prelude)
        };
        // @FR-I-RangeNull — a null bound empties the range before the first round, so the value
        // a round yields is never null: the loop variable takes the bound's type without its
        // `?`.  The counter above keeps `in_type`, whose null is its not-started
        // state.
        // `@FR-I-Range` — the values run from the start to the end, so the loop variable's type
        // holds both bounds: an integer range's type is the UNION of its bounds' types
        // (`@FR-I-Join`).  The start's type alone gave a `u8`-typed variable every value up to
        // an `integer` end (loft#2275).  A slice's end is a length, not a value: only a range
        // over no subject joins.
        let elm_type = match in_type {
            Type::Optional(inner) => *inner,
            plain => plain,
        };
        let elm_type = if let Some((etp, _)) = &enum_range {
            etp.base().clone()
        } else if plain_range && !end_fits_start {
            self.integer_arm_union(&elm_type, &end_tp)
                .map_or(elm_type, |joined| match joined {
                    Type::Optional(inner) => *inner,
                    plain => plain,
                })
        } else {
            elm_type
        };
        self.last_slice_bounds = raw_slice_bounds;
        *expr = Value::Iter(
            u16::MAX,
            Box::new(iter_init),
            Box::new(v_block(ls, elm_type.clone(), "Iter range")),
            Box::new(Value::Null),
        );
        if reverse {
            self.lexer.token(")");
            self.reverse_iterator = false;
        }
        Type::Iterator(
            Box::new(elm_type),
            Box::new(Type::Null),
            crate::data::CursorKeeps::NONE,
        )
    }

    /// `@FR-I-For` — record on the current loop every PLACE a loop source reads: a variable,
    /// or a field path rooted at one, found through operators and `len` / `size`.  A user
    /// function's result is a value the loop takes once, so its arguments are not recorded:
    /// a write to them changes nothing the loop could have re-read.
    pub(crate) fn record_source_places(&mut self, v: &Value) {
        if Self::is_source_place(v, &self.data) {
            self.vars.add_loop_source_place(v);
            return;
        }
        if let Value::Call(d, args) = v.unspan() {
            let def = self.data.def(*d);
            if def.name().starts_with("Op")
                || matches!(def.original_name().as_str(), "len" | "size")
            {
                for a in args {
                    self.record_source_places(a);
                }
            }
        }
    }

    pub(crate) fn is_source_place(v: &Value, data: &crate::data::Data) -> bool {
        match v.unspan() {
            Value::Var(_) => true,
            // A field of an OPEN instance (`Parser::TV_FIELD`), the deferred `OpGetField`.
            Value::Block(bl) if bl.name == Self::TV_FIELD => bl
                .operators
                .get(2)
                .is_some_and(|root| Self::is_source_place(root, data)),
            Value::Call(d, args) => {
                // `OpVarRef(t)` is a store-kind text link's own place, spelled as the field
                // it names (`OpGetText(OpVarRef(t), 0)`, @PLN167 decision 2).
                (data.def(*d).name().starts_with("OpGet") || data.def(*d).name() == "OpVarRef")
                    && args
                        .first()
                        .is_some_and(|root| Self::is_source_place(root, data))
            }
            _ => false,
        }
    }

    /// `@FR-I-Cursor` — parse `rev(…)` when followed by `as iterator<…>` in expression position.
    pub(crate) fn parse_rev_cursor_source(&mut self, val: &mut Value) -> Type {
        self.lexer.has_identifier();
        self.lexer.token("(");
        if let LexItem::Identifier(n) = &self.lexer.peek().has
            && !self.vars.name_exists(crate::variables::VarName::written(n))
            && self.data.def_nr(n) != u32::MAX
            && self.data.def_type(self.data.def_nr(n)) == DefType::Enum
        {
            let n = n.clone();
            let link = self.lexer.link();
            self.lexer.has_identifier();
            if self.lexer.peek_token(")")
                && let Some(tp @ Type::Enum(_, struct_enum, _)) =
                    self.parse_type_inner(u32::MAX, &n, false)
            {
                self.lexer.token(")");
                *val = Value::Int(0);
                self.pending_range_cursor = Some(crate::parser::RangeCursorSpec {
                    from: Value::Int(0),
                    from_tp: crate::data::I64.clone(),
                    till: Value::Null,
                    till_tp: Type::Null,
                    inclusive: true,
                    open_end: true,
                    rev: true,
                    whole_enum: Some((n, tp.clone(), struct_enum)),
                });
                return tp;
            }
            self.lexer.revert(link);
        }
        let outer_rev = std::mem::replace(&mut self.reverse_iterator, true);
        let tp = self.expression(val);
        if self.lexer.has_token("..") {
            let incl = self.lexer.has_token("=");
            let open_end = !incl && self.lexer.peek_token(")");
            let mut till = Value::Null;
            let till_tp = if open_end {
                Type::Null
            } else if self.range_end_casts_to_cursor() {
                // `@FR-I-Cursor` — `rev(a..b as iterator<T>)`: refused once, the end stood in
                // for by the start.
                self.refuse_range_end_cast();
                self.expression(&mut till);
                till = val.clone();
                tp.clone()
            } else {
                self.expression(&mut till)
            };
            self.reverse_iterator = outer_rev;
            self.lexer.token(")");
            // `@FR-I-Enum` — a plain enum's open end is its last variant, so its reversed
            // cursor walks down from it; over integers or characters it is refused
            // (`@FR-I-RangeFrom`).
            if open_end && !matches!(tp.base(), Type::Enum(..)) {
                if !self.first_pass {
                    diagnostic!(self.lexer, Level::Error, "{REV_OPEN_RANGE}");
                }
                *val = Value::Null;
                return Type::Never;
            }
            let from_expr = std::mem::replace(val, Value::Null);
            self.pending_range_cursor = Some(crate::parser::RangeCursorSpec {
                from: from_expr,
                from_tp: tp.clone(),
                till,
                till_tp,
                inclusive: incl,
                open_end,
                rev: true,
                whole_enum: None,
            });
            return Type::Iterator(
                Box::new(tp.base().clone()),
                Box::new(Type::Null),
                crate::data::CursorKeeps::NONE,
            );
        }
        let unconsumed_rev = self.reverse_iterator;
        self.reverse_iterator = outer_rev;
        self.lexer.token(")");
        if unconsumed_rev {
            self.rev_cursor_pending = true;
        }
        tp
    }

    /// `@FR-I-Range`, `@FR-I-RangeFrom`, `@FR-I-Enum` — why a range cannot start at a value of
    /// `tp`, or `None` when it can.  A range walks integers, characters and the variants of an
    /// enum without fields; a fielded enum or one of its variants gets `(I-Enum)`'s refusal.
    /// Only the value kinds no range rule names are refused: an unresolved type (`Unknown`, the
    /// first pass), the poison `Never`, a `null` start (`(I-RangeNull)` refuses it in its own
    /// words) and any kind not listed here are left to the lowering.
    pub(crate) fn range_start_refusal(&self, tp: &Type) -> Option<String> {
        let tp = tp.peel_link();
        let fielded = match tp {
            Type::Enum(e, true, _) => Some(*e),
            Type::Reference(..) => match self.variant_parent_enum(tp) {
                Some(Type::Enum(e, _, _)) => Some(e),
                _ => None,
            },
            _ => None,
        };
        if let Some(e) = fielded {
            return Some(format!(
                "`for` walks the variants of an enum without fields, and `{}`'s variants carry \
                 fields — `type_of(x).variants` lists their names",
                self.data.def(e).name
            ));
        }
        matches!(
            tp,
            Type::Boolean
                | Type::Float
                | Type::Single
                | Type::Text(_)
                | Type::Reference(..)
                | Type::Vector(..)
                | Type::Iterator(..)
                | Type::Sorted(..)
                | Type::Index(..)
                | Type::Radix(..)
                | Type::Trie(..)
                | Type::Hash(..)
                | Type::Function(..)
                | Type::Tuple(_)
        )
        .then(|| {
            format!(
                "a range walks integers, characters or the variants of an enum without fields, \
                 and this one starts at a `{}`",
                tp.source_name(&self.data)
            )
        })
    }

    pub(crate) fn parse_in_range(
        &mut self,
        expr: &mut Value,
        data: &mut Value,
        subject_tp: &Type,
        name: &str,
    ) -> Type {
        self.unordered_iterator = false;
        self.source_refused = false;
        // Borrowed, not cloned: this runs for every `for` header, and a cloned identifier is
        // an allocation each time (the front-end allocation pins count it).
        if matches!(&self.lexer.peek().has, LexItem::Identifier(u) if u == "unordered") {
            return self.parse_unordered_source(expr);
        }
        let mut reverse = false;
        if let LexItem::Identifier(rev) = self.lexer.peek().has.clone()
            && &rev == "rev"
        {
            self.lexer.has_identifier();
            self.lexer.token("(");
            reverse = true;
            // set the reverse flag BEFORE parsing the inner expression so that
            // rev(col[lo..hi]) passes the flag through parse_key → fill_iter.
            self.reverse_iterator = true;
        }
        // D-key-1: mark that we are parsing the *iterable* of a `for`/comprehension, so a
        // keyed range / partial-key subscript in this position is legitimate (it produces a
        // `for`-only `Value::Iter`).  Restored immediately after, so the loop BODY parsed
        // later by the caller sees it false — `x = coll[lo..hi]` in a body is still rejected.
        let prev_iterable_context = self.iterable_context;
        self.iterable_context = true;
        let mut start_at = None;
        // `@FR-I-Enum` — `for c in Color`: the type is the set of its values, a range from
        // the first variant to the last (an enum whose variants carry fields is refused there).
        if let LexItem::Identifier(n) = &self.lexer.peek().has
            && !self.vars.name_exists(crate::variables::VarName::written(n))
            && self.data.def_nr(n) != u32::MAX
            && self.data.def_type(self.data.def_nr(n)) == DefType::Enum
        {
            let n = n.clone();
            self.lexer.has_identifier();
            if let Some(tp @ Type::Enum(e, _, _)) = self.parse_type_inner(u32::MAX, &n, false) {
                *expr = self
                    .data
                    .def(e)
                    .attributes()
                    .first()
                    .map_or(Value::Null, |a| a.value.clone());
                self.iterable_context = prev_iterable_context;
                self.whole_enum_range = true;
                return self.parse_in_range_body(expr, data, subject_tp, name, tp, reverse);
            }
        }
        let in_type = if self.lexer.peek_token("..") || self.lexer.peek_token("..=") {
            // Open-start range: treat missing start as 0.
            *expr = Value::Int(0);
            self.count_type()
        } else {
            start_at = Some(*self.lexer.peek_pos());
            self.chain_stage_source(expr)
                .unwrap_or_else(|| self.expression(expr))
        };
        self.iterable_context = prev_iterable_context;
        if !self.lexer.has_token("..") {
            // `@FR-I-Range` — a range read inside this source (`g([for j in 0..3 { j }])`) is not
            // the source: its bounds are no bounds of this loop.
            self.last_range_from = None;
            self.last_range_till = None;
            if reverse {
                // if the inner expression was a subscript that already produced
                // a range iterator (parse_key consumed the `..`), the Value::Iter is
                // ready with the reverse flag — just consume ')' and return.
                if matches!(expr, Value::Iter(_, _, _, _)) {
                    self.lexer.token(")");
                    self.reverse_iterator = false;
                    return in_type;
                }
                // rev() wrapping a bare collection (not a range subscript).
                // `@FR-B-Ref-Uniform`: a `&` collection parameter reverses as the collection.
                // `peel_link` reads through `?` as well (it starts from `base()`), so the
                // nullability is asked of the link-peeled type before it: a `sorted<…>?`, or a
                // `&` to one, is refused below with the `?` named (`@FR-I-NullSrc`).
                if !in_type.link_nullable()
                    && matches!(
                        in_type.peel_link(),
                        Type::Sorted(_, _, _) | Type::Index(_, _, _) | Type::Vector(_, _)
                    )
                {
                    // reverse_iterator stays set; consumed and reset by iterator()
                } else if !matches!(in_type, Type::Null)
                    // A local bound from a function declared further down is typed only on
                    // the second pass, which decides it; the first knows nothing to refuse.
                    && (!self.first_pass || !in_type.is_unknown())
                {
                    self.reverse_iterator = false;
                    // A NULLABLE collection is refused — `@FR-I-NullSrc` draws the line
                    // explicitly: a `nullref` (a runtime null of a NON-nullable type) iterates
                    // zero times, while *"a source whose TYPE is `τ?` is a different question
                    // and is REFUSED"*.  So the refusal is right and only its WORDING was
                    // wrong: `rev()` on a `sorted<…>?` reported *"must wrap a sorted, index, or
                    // vector collection"* about a receiver that IS one, and said nothing about
                    // the `?` that is the actual problem.  `for`, `map` and `filter` are
                    // answered by the same one home.
                    if !self.nullable_collection_refusal(
                        &in_type,
                        "reverse",
                        "can be reversed",
                        "zero iterations",
                    ) {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "rev() on a non-range expression must wrap a sorted, index, or vector collection"
                        );
                    }
                    self.source_refused = true;
                }
                self.lexer.token(")");
            }
            return in_type;
        }
        // A slice's start bound is a slot, as a single index is: a `τ?` stored into it warns, on
        // the bound as written (`@FR-N-Store`).
        if *data != Value::Null
            && matches!(in_type, Type::Optional(_))
            && let Some(at) = start_at
        {
            let mut probe = expr.clone();
            self.convert_store_lenient(
                &mut probe,
                &in_type,
                &crate::data::I32,
                "the index",
                Some(&at),
            );
        }
        self.parse_in_range_body(expr, data, subject_tp, name, in_type, reverse)
    }

    /// `@FR-Col-Unordered` (@C151) — the iterable `unordered(c)`: a walk of `c` in an order the
    /// program leaves to the implementation.  For a `hash` it is slot order, which skips the
    /// key sort (`keyed_snapshot` reads the flag set here); every other collection already
    /// walks in its own order without a sort, so `unordered` leaves it as it is.  A range, a
    /// text or anything else that is not a collection is refused, as `rev(…)` refuses one.
    fn parse_unordered_source(&mut self, expr: &mut Value) -> Type {
        self.lexer.has_identifier();
        self.lexer.token("(");
        let prev_iterable_context = self.iterable_context;
        self.iterable_context = true;
        let in_type = self.expression(expr);
        self.iterable_context = prev_iterable_context;
        let ranged = self.lexer.has_token("..") || self.lexer.has_token("..=");
        if ranged {
            diagnostic!(
                self.lexer,
                Level::Error,
                "unordered() takes a collection, not a range — a range already walks in its own order"
            );
            // The bound is read so the refusal is the only diagnostic, not a cascade.
            if !self.lexer.peek_token(")") {
                let mut bound = Value::Null;
                self.expression(&mut bound);
            }
        }
        self.lexer.token(")");
        // A nullable collection is refused first (`@FR-I-NullSrc`, as for `rev(…)`), so the
        // `base()` below peels only a shape whose `?` has already been answered.
        if ranged
            || self.nullable_collection_refusal(
                &in_type,
                "walk",
                "can be walked",
                "zero iterations",
            )
        {
            return in_type;
        }
        match in_type.base() {
            Type::Hash(_, _, _) => self.unordered_iterator = true,
            Type::Vector(_, _)
            | Type::Sorted(_, _, _)
            | Type::Index(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
            | Type::Null
            | Type::Unknown(_) => {}
            _ => {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "unordered() must wrap a collection (a hash, vector, sorted, index, spatial or trie)"
                );
            }
        }
        in_type
    }

    /// A closure's shared capture slot as a place, `(__closure, slot)`: the captured variable
    /// itself (`@FR-L-CapHeap`), read as `OpGetDbRef(__closure, slot)`, which the projection
    /// walk does not take for a field.  `x = A { a: ea(x) + 1 }` inside the closure reads the
    /// record the variant reset clears, so it stages as the same rebind outside does (P17-D3).
    /// A place inside the captured record (`h.v = A { a: ea(h.v) + 1 }`, a cell's value) is that
    /// slot's too: any other read of the slot counts as a read of it.
    /// `None` for anything else, which keeps the literal's behaviour for every other place.
    fn capture_slot_place(&self, code: &Value) -> Option<(u16, u32)> {
        let Value::Call(d, a) = code.unspan() else {
            return None;
        };
        if crate::use_analysis::is_projection_op(&self.data, *d) {
            return self.capture_slot_place(a.first()?);
        }
        if self.closure_param == u16::MAX || self.data.def(*d).name() != "OpGetDbRef" {
            return None;
        }
        match (a.first().map(Value::unspan), a.get(1).map(Value::unspan)) {
            (Some(Value::Var(r)), Some(Value::Int(slot))) if *r == self.closure_param => {
                Some((*r, u32::try_from(*slot).ok()?))
            }
            _ => None,
        }
    }

    /// @FR-R-InPlaceLiteral's staging clause — does `value` read the PLACE `(root, off)` a
    /// literal is about to be written into?
    ///
    /// A read of `root` at a DIFFERENT field is not a read of the destination: `bx.inner = El {
    /// a: len(bx.tag) }` reads `bx`, but nothing the literal replaces, and staging it would cost
    /// a temp for a hazard that is not there.  So a projection of `root` at a disjoint offset is
    /// SPARED and everything else about `root` is not — a bare read handed to a call, a
    /// projection this cannot resolve, a re-projection through something else.
    ///
    /// The direction is the one every producer in this area keeps: sparing wrongly costs the
    /// VALUE (the swap that answered `2,2` for `2,1`), staging wrongly costs a stack temp.  So
    /// the spare is taken only on proof, and the counting is what supplies it — every occurrence
    /// of `root` must be accounted for by a disjoint projection, or the whole literal stages.
    ///
    /// **Only `OpGetField` proves disjointness, and deliberately so.**  A field read also
    /// arrives through the TYPED accessors (`bx.tag` is `OpGetText(bx, 28)`), whose second
    /// argument is a field offset for some and a SIZE for others (`OpGetVector(v, size,
    /// index)`) — telling them apart needs a list of ops that reads offsets, and a list like
    /// that drifts silently against a new op.  So a sibling read spelled with a typed
    /// accessor stages a temp it does not need.  That is the cheap mistake, it is bounded by
    /// the literal's own field count, and closing it wants the field's declared SPAN rather
    /// than another list.
    fn reads_place(&self, value: &Value, root: u16, off: u32) -> bool {
        // A view of the destination is a read of it under another name: `e = sc.els[i]?;
        // sc.els[i] = El { a: e.b, … }` reads the very slot the literal overwrites, and `e` is
        // its own variable.  So is a loop variable over the container, whose deps reach it
        // through the iterated copy, and — where the destination is a caller's — a parameter
        // the caller may have handed the same place in (`sw(v, v[0])`).  Which variables those
        // are is `store_viewers`' answer, shared with `(R-ElemFirst)`'s window, which asks the
        // same question of a growth.
        let viewers = self.vars.store_viewers(root);
        // `ANY_FIELD` is the whole variable — the re-init clears the entire record, so no read
        // of it is disjoint from what is replaced and the spare below must never apply.
        if off == crate::use_analysis::ANY_FIELD {
            return value.reads_var(root) || viewers.iter().any(|&w| value.reads_var(w));
        }
        let mut occurrences = 0usize;
        let mut disjoint = 0usize;
        let mut hits_destination = false;
        value.walk(&mut |n| {
            // Every node that NAMES the root or a viewer of it, by the same arms
            // `Value::reads_var` uses — a `TupleGet`, a `Set` target, a `CallRef` callee and an
            // `Iter` subject carry the variable NUMBER and have no `Value::Var` child, so
            // counting only `Var` would leave them unaccounted for and the spare below would
            // fire on a read it never saw.  The count is what licenses the spare, so it has to
            // be complete: a naming this does not recognise must raise `occurrences`, never sit
            // silently at zero.  A viewer is never spared: only a projection of the root itself
            // can prove its field disjoint.
            let named = match n {
                Value::Var(x)
                | Value::Set(x, _)
                | Value::TupleGet(x, _)
                | Value::TuplePut(x, _, _)
                | Value::FnRefDnr(x)
                | Value::CallRef(x, _)
                | Value::Iter(x, _, _, _) => Some(*x),
                Value::FnRef(_, w, _) => Some(*w),
                _ => None,
            };
            if named.is_some_and(|x| x == root || viewers.contains(&x)) {
                occurrences += 1;
            }
            let Value::Call(d, args) = n else { return };
            if self.data.def(*d).name() != "OpGetField" {
                return;
            }
            let (Some(Value::Var(b)), Some(Value::Int(o))) = (
                args.first().map(Value::unspan),
                args.get(1).map(Value::unspan),
            ) else {
                return;
            };
            if *b != root {
                return;
            }
            if u32::try_from(*o).is_ok_and(|o| o == off) {
                hits_destination = true;
            } else {
                disjoint += 1;
            }
        });
        hits_destination || occurrences > disjoint
    }

    /// Is `value` the place `(root, off)` itself — `root.f` read whole, through its
    /// `OpRefFromChildRec` — rather than something read through it?  The whole variable
    /// (`ANY_FIELD`) is never read by a projection, which reads a part of it.
    fn is_the_place(&self, value: &Value, root: u16, off: u32) -> bool {
        if off == crate::use_analysis::ANY_FIELD {
            return false;
        }
        let mut at = value.unspan();
        if let Value::Call(d, a) = at
            && self.data.def(*d).name() == "OpRefFromChildRec"
            && let Some(inner) = a.first()
        {
            at = inner.unspan();
        }
        matches!(at, Value::Call(d, a) if self.data.def(*d).name() == "OpGetField"
            && matches!(a.first().map(Value::unspan), Some(Value::Var(b)) if *b == root)
            && matches!(a.get(1).map(Value::unspan),
                Some(Value::Int(o)) if u32::try_from(*o).is_ok_and(|o| o == off)))
    }

    /// `@FR-R-InPlaceLiteral`'s staging clause under `@FR-B-Copy` — what a field
    /// initialiser stages for a literal written into a PROJECTION place must be the VALUE the
    /// copy road would have read.  Bound to a temp, an embedded record's read is a VIEW
    /// (`@FR-B-View-Base`), and the field writes then overwrite what it names: a swap of two
    /// embedded records answered one of them twice, on both backends.  So a read of a PLACE —
    /// a variable or a projection — is copied into a frame-local backing first, the copy's ops
    /// join the hoists, and the field takes the backing.  A value that is no place (a call's
    /// fresh result) is already a value and keeps the temp.  A COLLECTION field never comes
    /// here: it is built in the field, and the literal declines instead (`decline_place`).  A
    /// pointer field keeps its read, because assigning one re-points it (`@FR-H-RefSet`); so
    /// does a record that owns a droppable, which a copy would leave in two records
    /// (`@FR-H-Copy-Refuse`), and a nullable field, whose copy must keep the null arm.
    fn staged_heap_copy(
        &mut self,
        value: &Value,
        tp: &Type,
        hoists: &mut Vec<Value>,
    ) -> Option<u16> {
        // A nullable field keeps the temp: its copy would have to keep the null arm.
        if matches!(tp, Type::Optional(_)) {
            return None;
        }
        let record = matches!(tp.base(), Type::Reference(d, deps)
            if !deps.is_pointer_marker() && self.data.def_type(*d) == DefType::Struct);
        let place = match value.unspan() {
            Value::Var(_) => true,
            Value::Call(d, _) => crate::use_analysis::is_projection_op(&self.data, *d),
            _ => false,
        };
        if !record || !place || self.data.type_owns_droppable_anywhere(tp) {
            return None;
        }
        let mut copy = value.clone();
        self.owned_heap_copy(&mut copy, value.unspan().clone(), tp)?;
        let Value::Block(bl) = copy.unspan() else {
            return None;
        };
        let (Some(Value::Var(o)), Some(ops)) = (
            bl.operators.last().map(Value::unspan),
            bl.operators.get(..bl.operators.len() - 1),
        ) else {
            return None;
        };
        hoists.extend(ops.iter().cloned());
        Some(*o)
    }

    /// `@FR-H-RefSet`, `@FR-R-InPlaceLiteral` — take the reference `value` answers before the
    /// literal's first write, for a `reference<T>` field whose value reads the literal's
    /// destination `dest` or a view of it.
    ///
    /// A value that only names a place (`d`, `b.d`) reads no content, so writing the literal
    /// first changes nothing it answers.  Nor does one written into the function's own return
    /// buffer that reads the parameters alone: a caller hands that buffer over a parameter's
    /// record only where the literal leaves no read of it unstaged (`@FR-R-Rebind`).  Every other
    /// value (`if o.h.n > 1 { d } else { e }`) is bound as itself to a temp that views what the
    /// value names: no copy is made, and the temp frees nothing.
    fn stage_reference(
        &mut self,
        value: &mut Value,
        tp: &Type,
        dest: u16,
        hoists: &mut Vec<Value>,
    ) {
        let own_buffer = self.return_buffer().is_some_and(|(_, buf)| buf == dest);
        let reads_param_only = || {
            !value.reads_var(dest)
                && self
                    .vars
                    .store_viewers(dest)
                    .iter()
                    .all(|&w| self.vars.is_argument(w) || !value.reads_var(w))
        };
        if self.names_a_place(value) || own_buffer && reads_param_only() {
            return;
        }
        let mut named: Vec<u16> = Vec::new();
        self.reference_roots(value, &mut named);
        let mut view = tp.without_deps();
        for v in named {
            view = view.depending(v);
        }
        let tmp = self.vars.work_refs(&view, &mut self.lexer);
        self.change_var_type(tmp, &view);
        self.vars.set_skip_free(tmp);
        let reference = std::mem::replace(value, Value::Var(tmp));
        let alias = self.cl("OpRefAlias", &[reference]);
        hoists.push(v_set(tmp, alias));
    }

    /// Does `value` only name a place: a variable, or a field at a fixed offset of one?
    fn names_a_place(&self, value: &Value) -> bool {
        match value.unspan() {
            Value::Var(_) => true,
            Value::Call(d, args) if self.data.def(*d).name() == "OpGetField" => {
                args.first().is_some_and(|a| self.names_a_place(a))
            }
            _ => false,
        }
    }

    /// The variables whose records the reference `value` answers may name, over every arm it
    /// answers through.  A value that is none of these forms adds nothing, which leaves its
    /// temp a view of no variable: `scopes::stored_reference_homes` then judges the temp itself.
    fn reference_roots(&self, value: &Value, out: &mut Vec<u16>) {
        match value.unspan() {
            Value::If(_, t, f) => {
                self.reference_roots(t, out);
                self.reference_roots(f, out);
            }
            Value::Block(b) => {
                if let Some(last) = b.operators.last() {
                    self.reference_roots(last, out);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last() {
                    self.reference_roots(last, out);
                }
            }
            Value::Var(v) if !out.contains(v) => out.push(*v),
            Value::Call(d, args) if crate::use_analysis::is_projection_op(&self.data, *d) => {
                if let Some(base) = args.first() {
                    self.reference_roots(base, out);
                }
            }
            Value::Call(d, args) if !self.data.def(*d).name().starts_with("Op") => {
                if let Some(Value::Var(buf)) = args.last().map(Value::unspan)
                    && self.vars.is_compiler_generated(*buf)
                    && !out.contains(buf)
                {
                    out.push(*buf);
                }
            }
            _ => {}
        }
    }

    /// Does rebuilding the place `(root, off)` release a record, through a hook, that the
    /// literal's initialisers must be computed BEFORE?
    ///
    /// `(H-Drop)` releases a displaced record *"after the new value has been computed"*.  A
    /// literal rebuilt into a whole local re-initialises the record first and writes its fields
    /// after, and the release follows the re-init — so an initialiser that runs code the
    /// program can observe (a call: a constructor, a logger) ran after the release.  Such a
    /// literal is built apart and bound, so the release follows the `Set`.
    ///
    /// Only a WHOLE local releases here: an element or field destination's old value is the
    /// author's to release (`H-Drop-Not`).  And only a type that owns a droppable, since for
    /// any other the order is not observable and the temp would buy nothing.  Asked of the
    /// type's MEMBERS (`Data::owns_droppable`), not of its cascade, which is synthesized after
    /// the parse and so cannot answer here.
    fn rebuild_releases(&self, root: u16, off: u32) -> bool {
        off == crate::use_analysis::ANY_FIELD
            && matches!(
                self.vars.tp(root).base(),
                Type::Reference(d, _) | Type::Enum(d, true, _) if self.data.owns_droppable(*d)
            )
    }

    /// @PLN164 C1 step 2 (@FR-R-InPlaceLiteral) — may a record literal be written straight into
    /// this vector ELEMENT place, the way one assigned to a FIELD already is?
    ///
    /// The rule names an element and a field in one breath; only the field road was built, so an
    /// element assignment builds the literal in a store of its own and deep-copies it into the
    /// slot that already exists.
    ///
    /// The receiver is emitted ONCE PER FIELD WRITE — that is how the field road works and the
    /// element road joins it — so the place must be re-derivable with no effect the program can
    /// see.  A repeatable base and an index that is a LITERAL or a BARE VARIABLE is that, and
    /// nothing else is admitted: `v[bump()]` would call `bump` once per field, and
    /// `v[len(v) - 2]` would re-read a length the writes may have changed.  Both keep the copy.
    ///
    /// The staging clause is what makes this safe for `acc_pts`'s own shape, where the literal
    /// reads the slot it overwrites — see [`Self::reads_place`], which counts a view of the
    /// destination as a read of it.
    fn builds_into_element(&self, code: &Value, td_nr: u32) -> bool {
        if !crate::keys::element_in_place_enabled() {
            return false;
        }
        // A COLLECTION field declines the whole type, and this is the one decline that was
        // measured rather than reasoned.  The staging clause binds a field expression to a
        // temp, and what that bind MEANS depends on the type: `(B-Copy)` copies a text, so a
        // literal reading the slot's own text is safe, while `(B-View-Base)` makes a collection
        // projection a VIEW — so `v[i] = S { c: e.c }` staged a view of the slot's own vector,
        // the write released that vector before storing the handle back, and the field read 0
        // on both backends.  Deciding it per FIELD would need the self-read answer, which is
        // not known until the fields are parsed and the road is already taken; deciding it by
        // TYPE is decidable here.  It is coarse — a collection-bearing record that reads
        // nothing of the slot keeps the copy it does not need — and it is the safe direction.
        // The shape this phase exists for keeps the road: `acc_pts`'s `Elem` is text and
        // scalars.
        if self.data.def(td_nr).attributes().iter().any(|a| {
            matches!(
                a.typedef.base(),
                Type::Vector(_, _)
                    | Type::Hash(_, _, _)
                    | Type::Index(_, _, _)
                    | Type::Sorted(_, _, _)
                    | Type::Radix(_, _, _)
                    | Type::Trie(_, _, _)
            )
        }) {
            return false;
        }
        let Value::Call(d, args) = code.unspan() else {
            return false;
        };
        if !matches!(self.data.def(*d).name(), "OpGetVector" | "OpVectorRef") {
            return false;
        }
        // A member of a LINKED COLLECTION GROUP declines: an element write there owes the group
        // its maintenance (`@FR-Col-Group` — the record leaves every keyed sibling before it is
        // replaced and is indexed again under the key it now carries), and writing the literal
        // straight into the slot skips the whole of it.  Measured: `by_k` went on holding the
        // record under the hash of its OLD key, which is loft#900's defect returning by another
        // road.
        if self.is_grouped_vector_elem(code) {
            return false;
        }
        let base_ok = args
            .first()
            .is_some_and(|a| Self::is_repeatable_place(&self.data, a));
        // The INDEX is the last argument in both spellings — `OpGetVector(base, size, index)`
        // and `OpVectorRef(base, index)` — so it is taken from the end rather than from a
        // fixed slot, which read the SIZE as the index for the two-argument one and declined
        // every `OpVectorRef` place by accident.
        let index_ok = args.len() >= 2
            && args
                .last()
                .is_some_and(|a| matches!(a.unspan(), Value::Int(_) | Value::Var(_)));
        base_ok && index_ok
    }

    /// `@FR-P-Cap-View` — may a value of `td_nr` cover a place a capture in scope views?  A
    /// capture keeps the value it matched, and written field by field the literal has no one
    /// statement that gives the place its new value (`scopes::capture_keep`): it is built apart
    /// and copied in.  No capture views a record still under construction, whose fields are
    /// written in place.
    fn covers_a_capture(&self, td_nr: u32, place: &Value) -> bool {
        if !crate::scopes::keeps_captures()
            || crate::scopes::places::named_place_depth(place, &self.data)
                .is_some_and(|((root, _), _)| self.vars.is_compiler_generated(root))
        {
            return false;
        }
        let whole = Type::Reference(td_nr, crate::data::Deps::none());
        self.vars.captures_in_scope().any(|v| {
            let tp = self.vars.tp(v).base();
            crate::data::holds_dbref(tp)
                && crate::data::type_may_hold(&self.data, &whole, std::slice::from_ref(tp))
        })
    }

    /// The literal of `td_nr` is written field by field into `place`: a caller of this function
    /// learns that the place gets a new value from the note (`Function::place_literals`).
    fn note_place_literal(&mut self, td_nr: u32, place: &Value) {
        let Some(((root, field), depth)) =
            crate::scopes::places::named_place_depth(place, &self.data)
        else {
            return;
        };
        if !self.vars.is_argument(root) {
            return;
        }
        let parent = self.data.def(td_nr).parent;
        let held = if self.data.def_type(td_nr) == DefType::EnumValue && parent != u32::MAX {
            parent
        } else {
            td_nr
        };
        let row = self.data.def(held).known_type();
        let noted = self.vars.place_literals.entry(root).or_default();
        let place = crate::variables::PlaceLiteral { field, depth, row };
        if !noted.contains(&place) {
            noted.push(place);
        }
    }

    /// The reset of the embedded enum place a variant literal is written into
    /// (`crate::enum_place`): `h.e = Add { … }` over a `Num`.  None for an enum field of a
    /// literal under construction, primed fresh (`Parser::fresh_enum_field`).
    fn variant_place_reset(&mut self, td_nr: u32, code: &Value) -> Vec<Value> {
        let parent = self.data.def(td_nr).parent;
        if parent == u32::MAX || self.data.def_type(parent) != DefType::Enum {
            return Vec::new();
        }
        let kt = self.data.def(parent).known_type();
        crate::enum_place::reset(&self.data, &self.database, code, kt)
    }

    /// @PLN164 C6 (`@FR-R-InPlaceLiteral`) — the place a nested record literal is written
    /// into, when this field's value is one: `Op { paint: Paint { … } }` builds `Paint`'s
    /// fields straight into `paint`, the way a literal assigned to a field already does,
    /// instead of in a store of its own followed by a deep copy.
    ///
    /// `None` keeps the copy.  Admitted only for an EMBEDDED record field (a
    /// `reference<T>` field is a pointer, and a nullable one is a tagged enum), whose value
    /// starts with the field type's own name and `{`, inside an outer record nothing can
    /// read yet — an appended element or a temporary, which is what an absent
    /// `self_read_root` means.  A destination the program can read (`x = S { … }`,
    /// `o.f = S { … }`, `v[i] = S { … }`) keeps the copy, because a nested field expression
    /// could read the old value after the outer literal has started overwriting it.
    fn nested_literal_place(
        &mut self,
        td: &Type,
        code: &Value,
        pos: u16,
        self_read_root: Option<(u16, u32)>,
    ) -> Option<Value> {
        if self.first_pass
            || !crate::keys::nested_in_place_enabled()
            || self_read_root.is_some()
            || matches!(code, Value::Null)
            || matches!(code, Value::Var(v) if *v == u16::MAX)
        {
            return None;
        }
        // A `τ?` field is declined whatever it wraps: a nullable record is a tagged
        // `__nullable<S>` enum, whose payload this road does not write.
        if matches!(td, Type::Optional(_)) {
            return None;
        }
        let Type::Reference(inner, deps) = td.base() else {
            return None;
        };
        if deps.is_pointer_marker() || self.data.def_type(*inner) != DefType::Struct {
            return None;
        }
        let link = self.lexer.link();
        let starts = self
            .lexer
            .has_identifier()
            .is_some_and(|id| id == self.data.def(*inner).name())
            && self.lexer.peek_token("{");
        self.lexer.revert(link);
        if !starts {
            return None;
        }
        let kt = i32::from(self.data.def(*inner).known_type());
        Some(self.cl(
            "OpGetField",
            &[code.clone(), Value::Int(i32::from(pos)), Value::Int(kt)],
        ))
    }

    /// `@FR-R-Demote` — does a field's value read the literal's destination `dest` anywhere but
    /// as the receiver of its own in-place build (`OpGetField(dest, pos, …)`, how a collection
    /// field is filled where it stands)?  Only such a read sees the record the move empties.
    fn reads_dest_beyond_own_field(&self, value: &Value, dest: u16, pos: u16) -> bool {
        fn go(v: &Value, dest: u16, pos: i32, get_field: u32) -> bool {
            if let Value::Call(d, a) = v.unspan()
                && *d == get_field
                && a.first().map(Value::unspan) == Some(&Value::Var(dest))
                && a.get(1).map(Value::unspan) == Some(&Value::Int(pos))
            {
                return a[2..].iter().any(|x| go(x, dest, pos, get_field));
            }
            if v.names_var_here(dest) {
                return true;
            }
            let mut hit = false;
            v.for_each_child(&mut |c| hit |= go(c, dest, pos, get_field));
            hit
        }
        go(value, dest, i32::from(pos), self.data.def_nr("OpGetField"))
    }

    /// `@FR-R-Demote` — the prelude of `h = T { …, f: h, … }`: where `h` holds a record, that
    /// record's payload is moved into a fresh child record of `h`'s own store, which becomes
    /// field `f`, and `h`'s record — its number kept — is left zeroed for the literal's other
    /// fields; where `h` is absent, the literal's own prelude runs and `f` is left absent.  Built
    /// of `OpPlaceRecord`, `OpMoveField`, `OpChildRec` and `OpFreeRecordIn`: each moves one
    /// record's bytes, so the cost does not grow with what the record holds.  `None` — the
    /// literal keeps its prelude — where `f` is not an out-of-line field of `T` itself.
    fn demote_prelude(
        &mut self,
        td_nr: u32,
        h: u16,
        fname: &str,
        prelude: &[Value],
    ) -> Option<Vec<Value>> {
        let nr = self.data.attr(td_nr, fname);
        if nr == usize::MAX || !self.data.field_is_out_of_line(td_nr, nr) {
            return None;
        }
        let attr_tp = self.data.attr_type(td_nr, nr);
        let content = match attr_tp.base() {
            Type::Reference(d, _) | Type::Enum(d, true, _) => *d,
            _ => return None,
        };
        // The VARIANT clause: `l = Cons { …, next: l }` for a struct-enum whose variant holds
        // the enum itself out of line.  Every record of the enum is the enum's size whatever
        // its variant, so the old record — any variant — moves whole into a child typed as
        // the enum, and the literal's fields and tag are written into the zeroed record.
        let own = match self.data.def_type(td_nr) {
            DefType::Struct => content == td_nr,
            DefType::EnumValue => {
                content == self.data.def(td_nr).parent
                    && matches!(self.vars.tp(h).base(), Type::Enum(d, true, _) if *d == content)
            }
            _ => false,
        };
        if !own {
            return None;
        }
        let tp = i32::from(self.data.def(content).known_type());
        let off = i32::from(self.field_position(td_nr, fname));
        let view = if content == td_nr {
            Type::Reference(td_nr, crate::data::Deps::frame1(h))
        } else {
            Type::Enum(content, true, crate::data::Deps::frame1(h))
        };
        let demote = if direct_demote() {
            let d = self.cl(
                "OpDemoteRec",
                &[Value::Var(h), Value::Int(off), Value::Int(tp)],
            );
            v_block(vec![d], Type::Void, "demote")
        } else {
            self.demote_five_ops(h, off, tp, &view)
        };
        // A record that is not there holds no variant to put away (loft#3076).
        let kept_where_absent = |op: &&Value| {
            !matches!(op.unspan(), Value::If(_, held, _)
                if matches!(held.unspan(), Value::If(_, _, reset)
                    if matches!(reset.unspan(), Value::Block(b) if b.name == "held_variant_reset")))
        };
        let mut fresh: Vec<Value> = prelude.iter().filter(kept_where_absent).cloned().collect();
        fresh.push(self.cl(
            "OpSetInt4",
            &[Value::Var(h), Value::Int(off), Value::Int(0)],
        ));
        let is_null = self.cl("OpRefIsNull", &[Value::Var(h)]);
        let has_rec = self.cl("OpConvBoolFromRef", &[Value::Var(h)]);
        let present = v_if(is_null, Value::Boolean(false), has_rec);
        Some(vec![v_if(
            present,
            demote,
            v_block(fresh, Type::Void, "demote_fresh"),
        )])
    }

    /// The demote as five ops — `OpPlaceRecord`, `OpMoveField` out, `OpChildRec`, `OpMoveField`
    /// back, `OpFreeRecordIn` — under `LOFT_NO_DIRECT_DEMOTE=1`, the switch `OpDemoteRec` is
    /// measured against.
    fn demote_five_ops(&mut self, h: u16, off: i32, tp: i32, view: &Type) -> Value {
        let placed = self.create_unique("demote_old", view);
        self.vars.defined(placed);
        self.vars.set_skip_free(placed);
        let child = self.create_unique("demote_child", view);
        self.vars.defined(child);
        self.vars.set_skip_free(child);
        let place = self.cl("OpPlaceRecord", &[Value::Var(h), Value::Int(tp)]);
        let out = self.cl(
            "OpMoveField",
            &[Value::Var(h), Value::Var(placed), Value::Int(tp)],
        );
        let field = self.cl(
            "OpGetField",
            &[Value::Var(h), Value::Int(off), Value::Int(tp)],
        );
        let claim = self.cl("OpChildRec", &[field, Value::Int(tp)]);
        let back = self.cl(
            "OpMoveField",
            &[Value::Var(placed), Value::Var(child), Value::Int(tp)],
        );
        let free = self.cl("OpFreeRecordIn", &[Value::Var(placed), Value::Int(tp)]);
        v_block(
            vec![v_set(placed, place), out, v_set(child, claim), back, free],
            Type::Void,
            "demote",
        )
    }

    /// `@FR-E-Record` — a literal gives each field once: a second value under the same name
    /// replaced the first, or joined it in a list, without a word (loft#3674).
    fn refuse_field_given_twice(&mut self, given: bool, field: &str, pos: &crate::lexer::Position) {
        if given && !self.first_pass {
            self.lexer.pos_diagnostic(
                Level::Error,
                pos,
                &format!(
                    "the field `{field}` is given twice in this literal — keep one of the two"
                ),
            );
        }
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_object_field(
        &mut self,
        td_nr: u32,
        code: &mut Value,
        list: &mut Vec<Value>,
        found_fields: &mut HashSet<String>,
        self_read_root: Option<(u16, u32)>,
        sinks: &mut FieldSinks,
    ) -> bool {
        // Accept bare identifiers (`field: expr` and `@FR-E-Record` shorthand `field`) and
        // JSON-style quoted strings (`"field": expr`) as field names.
        let field_link = self.lexer.link();
        let field_pos = self.lexer.peek().position;
        let (field, is_ident) = if let Some(id) = self.lexer.has_identifier() {
            (id, true)
        } else if let Some(s) = self.lexer.has_cstring() {
            (s, false)
        } else {
            return false;
        };
        let shorthand = if self.lexer.has_token(":") {
            false
        } else if is_ident
            && !self.in_anonymous_object
            && (self.lexer.peek_token(",") || self.lexer.peek_token("}"))
        {
            true
        } else {
            return false;
        };
        let nr = self.data.attr(td_nr, &field);
        if nr != usize::MAX {
            self.check_visibility("literal-field", td_nr, nr);
        }
        self.refuse_field_given_twice(found_fields.contains(&field), &field, &field_pos);
        if nr == usize::MAX {
            if self.default_awaits_field_of(td_nr) {
                self.default_reads_later = true;
            } else if let Some(s) = self.suggest_field_name(td_nr, &field) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Unknown field {}.{field} — did you mean '{s}'?",
                    self.data.def(td_nr).name()
                );
            } else {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Unknown field {}.{field}",
                    self.data.def(td_nr).name()
                );
            }
            // Recover past the field's `: value` so the parser continues at the
            // next `,`/`}` instead of choking on the orphaned value and cascading
            // ("Expect token }" / "Expect token ;").  Only runs on an already-
            // errored unknown field, so valid literals are unaffected.
            if !shorthand {
                let mut discard = Value::Null;
                self.expression(&mut discard);
            }
        } else {
            if shorthand {
                self.lexer.revert(field_link);
            }
            let td = self.data.attr_type(td_nr, nr);
            // @PLN25 — whether the field carries a record-pointer HEADER is a question
            // about its storage, and `Optional(τ)` shares τ's storage exactly (`@FR-L-Null`).  Peel the
            // marker for that question only; the checks further down (`n_store_violation`,
            // `convert`, the sentinel hint) read `td` itself, because those ARE about
            // nullability.  Unpeeled, a nullable collection field was not recognised as one:
            // it built through a standalone temp instead of in place, and that temp — minted
            // with a dep on the struct it sits in — skipped the `vector_db` that would have
            // defined it, so it reached codegen with no stack slot at all.
            let td_base = td.base().clone();
            let pos = self.field_position(td_nr, &field);
            found_fields.insert(field.clone());
            // `@FR-B-Ref-StoredRef` — only a `&` this field's own value spells is
            // this field's to resolve.  A `&` reaching the literal from outside (`&Lit { v: 1 }`
            // as another field's value) is refused by `parse_operators` as a non-place once the
            // literal is read; the fields inside it must not read it as their own.
            self.amp_pending = false;
            // loft#926 — is this collection field being given records, or is it the
            // `field: []` that constructing a linked group writes for every member?  An
            // empty literal is exactly two tokens, so the question is answered by looking
            // at them and putting the cursor straight back.  Scoped to a collection field,
            // so no other parse meets the lookahead.
            if Self::collection_element(&td_base).is_some() {
                let before = self.lexer.link();
                let empty = self.lexer.has_token("[") && self.lexer.has_token("]");
                self.lexer.revert(before);
                if !empty {
                    sinks.filled_collections.insert(field.clone());
                }
            }
            // `@FR-B-OutOfLine` — an out-of-line field's value is built where it stands and
            // copied into the host's store by the field write (`OpSetChildRec`); the field's
            // four bytes are no place to build it in.
            let out_of_line = self.data.field_is_out_of_line(td_nr, nr);
            let mut value = if out_of_line {
                Value::Null
            } else if let Type::Vector(_, _)
            | Type::Sorted(_, _, _)
            | Type::Hash(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
            | Type::Enum(_, true, _)
            | Type::Index(_, _, _) = td_base
            {
                // Collection/enum-big header is a 4-byte u32 record pointer.
                // Post-2c `OpSetInt` writes 8 bytes and overflows the field.
                //
                // #437 — a VECTOR field's prime goes to `primes`, which the caller
                // splices as one block directly after the `OpDatabase` prelude, so
                // every vector header is zeroed before ANY field's value is built.
                // Emitted inline it sat between the PREVIOUS field's fill and its
                // own, and a vector local whose literal build is retargeted INTO the
                // field (the elision that fires for a literal-initialised,
                // otherwise-unused local) then ran its fill BEFORE this zeroing —
                // erasing the header it had just written.  Only the first field
                // mentioned in the literal escaped, because the prelude it rides
                // along with is hoisted above the retargeted builds.
                //
                // KEYED collections (sorted / hash / index / radix) and enum-big keep
                // the inline prime: their fills are record INSERTS whose ordering
                // against a sibling's prime is load-bearing (hoisting them merged two
                // keyed fields' records — `502-keyed-slice-for-only`).  They also do
                // not take the retarget path, so #437 does not reach them.
                //
                // loft#924 — a member of a LINKED COLLECTION GROUP takes neither
                // route: `parse_object` zeroed the whole group's headers together,
                // before any member's fill, because an insert through any one of
                // them indexes the record into all of them.
                if !sinks.group_primed.contains(&pos) {
                    let prime = self.cl(
                        "OpSetInt4",
                        &[code.clone(), Value::Int(i32::from(pos)), Value::Int(0)],
                    );
                    if matches!(td_base, Type::Vector(_, _)) {
                        sinks.vector_headers.push(prime);
                    } else {
                        list.push(prime);
                    }
                }
                let info = self.type_info(&td);
                self.cl(
                    "OpGetField",
                    &[code.clone(), Value::Int(i32::from(pos)), info],
                )
            } else if let Some(place) = self.nested_literal_place(&td, code, pos, self_read_root) {
                place
            } else {
                Value::Null
            };
            let nested_place =
                matches!(td_base, Type::Reference(_, _)) && !matches!(value, Value::Null);
            let nested_link = self.lexer.link();
            let nested_work = self.vars.work_ref();
            let nested_work_p2 = self.vars.work_ref_p2();
            let mut parent_tp = Type::Reference(td_nr, crate::data::Deps::none());
            // A `u16::MAX` destination is the "no slot" sentinel a file-scope
            // construction carries (`P p = P{}` at module scope); it has no frame
            // var to borrow from, and `depending` asserts on the marker — leave the
            // parent type independent rather than panicking.
            if let Value::Var(v) = code
                && *v != u16::MAX
            {
                parent_tp = parent_tp.depending(*v);
            }
            // Collection fields prime `value` with an in-field write target
            // (the literal writes THROUGH the field) — those must not be
            // hoisted; only pure value expressions (`value` started Null).
            let primed = !matches!(value, Value::Null);
            // The place a primed value is built THROUGH: every write of the field's own items
            // takes it as its receiver, which is no read of the old record (see `staged`).
            let receiver = if primed { value.clone() } else { Value::Null };
            // `{}` is an empty Void BLOCK, not a collection literal — loft's empty
            // collection literal is `[]`.  For a collection field an empty `{}`
            // silently lowered to a 0-byte block that UNDER-FILLED the struct
            // record (a sibling field landed at the wrong offset → SIGSEGV /
            // use-after-free).  Accept it as the already-primed empty collection
            // (the `OpSetInt4(.., 0)` above zeroed the header) but steer toward
            // the canonical `[]`.
            // Filled by the brace scan below when `{}` is what stands here.
            let mut braces_span: Option<(u32, u32, u32)> = None;
            let empty_braces = crate::parser::vectors::is_collection(&td_base) && {
                let link = self.lexer.link();
                // loft#1003 — each brace's own position, taken before it is consumed, so the
                // fix can spell `{}` -> `[]` as an edit.  Both are needed: `{ }` is the same
                // construct with a gap, and a length assumed from the opener would leave the
                // `}` behind.
                let open = *self.lexer.peek_pos();
                let empty = self.lexer.has_token("{") && {
                    let close = *self.lexer.peek_pos();
                    self.lexer.has_token("}") && {
                        braces_span = (open.line == close.line && close.pos >= open.pos)
                            .then(|| (open.line, open.pos, close.pos + 1 - open.pos));
                        true
                    }
                };
                if !empty {
                    self.lexer.revert(link);
                }
                empty
            };
            // The value's first token: where a diagnostic about the value goes when the value
            // carries no span of its own (a local read).
            let value_at = *self.lexer.peek_pos();
            let exp_tp = if empty_braces {
                // Pass 2 only: the field is parsed in both passes, so an ungated notice is
                // reported twice at one position — which reads as two findings and, now that
                // the fix spells an edit, offered the same rewrite twice.  Every other
                // deprecation-style notice gates the same way.
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Warning,
                        code = "empty-braces-not-collection",
                        "empty `{{}}` is not a collection literal"
                    );
                    self.lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Mechanical,
                        title: "write `[]` for an empty collection".to_string(),
                        condition: None,
                        edit: braces_span.map(|(line, col, len)| crate::diagnostics::Edit {
                            line,
                            col,
                            len,
                            text: "[]".to_string(),
                        }),
                        concept: "vector",
                        concept_ref: "@F6",
                    });
                }

                td.clone()
            } else {
                // @PLN87 B-Ref-AnnotationOnly — a `reference<T>` FIELD is the third place a
                // prefix `&` legally annotates a binding: `Linked { link: &pool[i] }` stores
                // a cross-store pointer, which is what the field's type asks for.  (It is a
                // different type former from `&τ`, the stack link the rest of the rule is
                // about — see `Type::Reference` vs `Type::RefVar`.)  Open the head only for
                // that field type, so a `&` in a field of any OTHER type stays the
                // sub-expression use the rule forbids.
                //
                // Read through `base()`: a `?` on the field says the pointer may be
                // absent, not that the field stopped being a pointer — `@FR-L-Null`
                // gives `τ?` the same bytes as `τ`, so `reference<T>?` asks for the
                // same `&` binding `reference<T>` does.  Matching the unpeeled type
                // refused the terminator-carrying spelling of the very idiom this arm
                // exists for.
                self.amp_head = if matches!(td.base(), Type::Reference(_, _)) {
                    AmpHead::StoredRefField
                } else {
                    AmpHead::No
                };
                // loft#1067 — a field's DECLARED type is an inference context, so a short
                // lambda may stand as its value: `H { f: |x| { x * 2 } }` says exactly what
                // `takes(|x| { x * 2 })` says, and used to be refused only because the `⇐`
                // channel was never pushed here. `var_tp` (`td`, below) already carries the
                // type for everything that reads it, but `lambda_hint` reads the channel.
                // And a COLLECTION field's type is what an empty `[]` inside the
                // value builds (`@FR-T-Chk-Vec`): an `if`'s then arm `[]` asks this channel for its
                // element, as it does under a declared local or a field assignment, which push it.
                let saved_expected = std::mem::replace(&mut self.expected, Type::Unknown(0));
                let saved_anon = std::mem::replace(&mut self.in_anonymous_object, false);
                // `@FR-W-Lit` — a wide integer field in a regime file: a literal past i32 for it
                // checks at the field's width.
                if Self::seeds_lambda_hint(&td)
                    || crate::parser::vectors::is_collection(&td_base)
                    || (self.data.width32() && matches!(td_base, Type::Integer(s) if s.is_wide()))
                {
                    self.expected = td.clone();
                } else if let Some(instance) = self.literal_context(&td) {
                    self.expected = instance;
                }
                // A COLLECTION member of a literal rebuilt into a whole local — a struct literal
                // of its type or a variant of its enum (`@FR-R-InPlaceLiteral`'s variant clause)
                // — is written through its field after the re-init, so the #330 hoist below
                // cannot reach it: watch for the author naming the local, or a view of it,
                // inside it (see `Parser::rebuild_watch`).
                // A field of an enum with field-carrying variants, `T?` of a record among them, is
                // written through its field too, its variant zeroed first: `q = Arm { t: q.t }`
                // read the zeroed variant (loft#3278).  In a place that is no whole local
                // (`v[0] = Arm { t: v[0]!.t }`) the literal is built apart as well.
                // Any other member runs before the re-init, so it reads the old record; but a
                // lambda in it that captures the local holds that record on, and `@FR-L-CapRebind`
                // moves the local to a fresh store instead of refilling the one it holds.
                let variant_field = primed && matches!(td_base, Type::Enum(_, true, _));
                let placed_member =
                    variant_field || primed && crate::parser::vectors::is_collection(&td_base);
                let watch = match self_read_root {
                    Some((xv, off)) if variant_field && off == crate::use_analysis::ANY_FIELD => {
                        Some(xv)
                    }
                    Some((xv, off))
                        if off == crate::use_analysis::ANY_FIELD
                            && (placed_member || crate::keys::caprebind_mint())
                            && (matches!(self.vars.tp(xv).base(), Type::Reference(d, _) if *d == td_nr)
                                || self.is_variant_of_local(xv, td_nr)) =>
                    {
                        Some(xv)
                    }
                    _ => None,
                };
                let outer_watch = watch.map(|xv| {
                    if placed_member {
                        self.arm_rebuild_watch(xv)
                    } else {
                        self.arm_capture_watch(xv)
                    }
                });
                let value_pos = *self.lexer.peek_pos();
                // An enum field primed above was zeroed: the variant literal built in it
                // needs no reset (`variant_place_reset`).
                self.fresh_enum_field = primed && matches!(td_base, Type::Enum(_, true, _));
                let mut t = self.parse_operators(&td, &mut value, &mut parent_tp, 0);
                self.fresh_enum_field = false;
                if let Some((w, hit)) = outer_watch {
                    if self.rebuild_watch_hit {
                        sinks.build_apart = true;
                        sinks.apart_reason = "rebuild_watch";
                        if variant_field {
                            sinks.decline_place = true;
                            sinks.decline_reason = "rebuild_watch";
                        }
                    }
                    self.rebuild_watch = w;
                    self.rebuild_watch_hit = hit;
                }
                // A nested literal primed with its field place must have been parsed WHOLE:
                // the literal alone, written into the place (`Value::Insert`), and nothing
                // after it but the next field or the end of the body.  Anything else — a
                // postfix on the literal, an expression that merely starts with the type's
                // name — is parsed again the ordinary way, as loft#1304's retry does.
                if nested_place
                    && !(matches!(value, Value::Insert(_))
                        && (self.lexer.peek_token(",") || self.lexer.peek_token("}")))
                {
                    self.lexer.revert(nested_link);
                    self.abandon_work_refs(nested_work, nested_work_p2);
                    value = Value::Null;
                    parent_tp = Type::Reference(td_nr, crate::data::Deps::none());
                    if let Value::Var(v) = code
                        && *v != u16::MAX
                    {
                        parent_tp = parent_tp.depending(*v);
                    }
                    t = self.parse_operators(&td, &mut value, &mut parent_tp, 0);
                }
                // `(Slice-Value)` — a slice as the field's value is the vector the field wants.
                if let Some(vt) = self.iterator_as_vector(&mut value, &t, &td) {
                    t = vt;
                }
                self.slice_as_cursor(&mut value, &t, &td);
                // A name READ must resolve — the check `expression()` makes of its operand,
                // which a value parsed straight through `parse_operators` never met: a bare
                // unknown name reported "Cannot assign unknown(0)" for a scalar field and
                // nothing at all for a collection one, whose in-place append then reached
                // codegen with the unresolved variable (an internal compiler error).
                if !matches!(t.base(), Type::Never) && self.known_var_or_type(&value, &value_pos) {
                    t = Type::Never;
                }
                // `@FR-R-Demote` — pass 1 counts where the destination stands in the values;
                // pass 2 leaves the field the prelude filled by the move.
                if let Some(dest) = sinks.demote_dest {
                    if matches!(value.unspan(), Value::Var(v) if *v == dest) {
                        sinks.demote_candidates.push(field.clone());
                    } else if self.reads_dest_beyond_own_field(&value, dest, pos) {
                        sinks.demote_other += 1;
                    }
                }
                if !self.first_pass && sinks.demote_field.as_deref() == Some(field.as_str()) {
                    self.expected = saved_expected;
                    self.in_anonymous_object = saved_anon;
                    self.amp_head = AmpHead::No;
                    return true;
                }
                self.expected = saved_expected;
                self.in_anonymous_object = saved_anon;
                self.amp_head = AmpHead::No;
                // The field store below IS the binding a `reference<T>` field's `&` annotates,
                // so the `&` is consumed here.  Left pending, it reached the enclosing
                // binding (`b: Box = Hold { l: &leaf }`), which then read itself as `b = &…`,
                // took the link marker and was never given a stack slot.
                //
                // `@FR-B-Ref-StoredRef` — the head above opens for every record
                // field, and only a `reference<T>` field (the pointer marker) can hold the
                // link; an inline record field holds the record itself, so a `&` there is
                // refused — as the assignment `d.o = &p` is — never copied in silence.
                if !self.first_pass
                    && self.amp_pending
                    && !matches!(td.base(), Type::Reference(_, deps) if deps.is_pointer_marker())
                {
                    self.refuse_link_into_record_place(&value_pos);
                }
                self.amp_pending = false;
                t
            };
            // #330 / @FR-R-InPlaceLiteral — an initialiser that READS the place being
            // written is hoisted into a typed temp; the temps run before the first write
            // (spliced in `parse_object`), so every field expression sees the OLD record.
            //
            // The root is the DESTINATION's own variable, which is the whole variable for
            // `v = S { … }` and the base of the projection for `o.f = S { … }`.  Keyed on the
            // ROOT rather than on the exact place because a field expression reaches the
            // destination through any number of spellings — `o.f.b`, a view bound earlier
            // whose deps name `o`, a call handed `o.f` — and hoisting one that turns out not
            // to alias costs a stack temp, where missing one costs the value: `o.f = S { a:
            // o.f.b, b: o.f.a }` answered `2,2` for `2,1` on both backends, and so did the
            // same swap with the second field read through a call (@PLN164 C1).
            // `(H-Drop)`'s order: where rebuilding the whole local releases a record, an
            // initialiser whose evaluation the program can see must run before that release,
            // which follows the re-init.  Lifting it into a temp is not safe for every value —
            // a `??` join with a call, copied out of the temp, released twice — so the literal
            // is built apart and bound instead, on the construction road every value takes.
            if let Some((xv, xoff)) = self_read_root
                && self.rebuild_releases(xv, xoff)
                && matches!(self.vars.tp(xv).base(), Type::Reference(d, _) | Type::Enum(d, true, _) if *d == td_nr)
                && self.ir_has_user_call(&value)
            {
                sinks.build_apart = true;
                sinks.apart_reason = "release_before_call";
            }
            // `@FR-R-InPlaceLiteral` — for a PROJECTION place, a staged heap read is a copy, not a view.  A
            // COLLECTION field is primed: its value is built in the field after every
            // collection header of the place was zeroed, so one that reads the place cannot be
            // staged at all, and the literal declines to the copy road instead.
            //
            // A primed value names the place in every write that builds it (`OpPushInt(<the
            // field>, 7)`), and those receivers were counted as reads: `vb.inner = Vf { v:
            // [7, 8, 9] }` declined although its items read nothing, built the record apart and
            // copied it in — and on pass 1, which has no projection road, it had been built in
            // place, leaving that attempt's `_elm_N` declared and unused.  Only what the ITEMS
            // read decides, so the receiver is masked first; `[vb.inner.n]` still declines.
            // `@FR-H-RefSet` — a `reference<T>` field stores the reference itself, so what is
            // staged for one is the reference, never a copy of its record: the copy is the
            // frame's, freed at its end under the reference just stored (loft#3063).
            let stored_reference = matches!(td.base(), Type::Reference(_, deps) if deps.is_pointer_marker())
                && !crate::keys::staged_reference_off();
            if stored_reference
                && let Some((xv, xoff)) = self_read_root
                && self.reads_place(&value, xv, xoff)
            {
                self.stage_reference(&mut value, &exp_tp, xv, &mut sinks.hoists);
            }
            let staged = if !stored_reference
                && let Some((xv, xoff)) = self_read_root
                && (if primed {
                    let mut items = value.clone();
                    mask_receiver(&mut items, &receiver);
                    self.reads_place(&items, xv, xoff)
                } else {
                    self.reads_place(&value, xv, xoff)
                }) {
                // loft#2521, `@FR-B-Copy` — an OUT-OF-LINE field's value is copied in by its
                // field write (`OpSetChildRec`), which runs after the writes before it; staged,
                // the temp is a view of the place those writes overwrite (`e[0] = Wrap { tag:
                // 7, inner: e[0]! }` copied the record with `tag` already over `Leaf.v`).  A
                // projection place declines instead: the literal is built apart and copied in,
                // every value read from the old record.
                // Only an ENUM VARIANT literal declines: a struct literal's displaced child is
                // MOVED into the new record (`@FR-R-Demote`'s place clause), which reads it before
                // any write — a list push `h.next = Node { v, next: h.next }` declined copied the
                // whole chain on every push.
                if out_of_line
                    && sinks.projection_place
                    && self.data.def_type(td_nr) == DefType::EnumValue
                {
                    sinks.decline_place = true;
                    sinks.decline_reason = "variant_reads_place";
                    false
                } else if xoff == crate::use_analysis::ANY_FIELD {
                    // loft#2527 — an element of the root itself (`e[0] = Node { v: 8, next:
                    // e[0] }`) read by an OUT-OF-LINE field: staged as a view, the literal's
                    // writes overwrite the element before the field write copies it in.  The
                    // element is inline, so it is copied either way; the copy is taken first.
                    if out_of_line
                        && !crate::keys::struct_element_self_read_view()
                        && let Some(o) = self.staged_heap_copy(&value, &exp_tp, &mut sinks.hoists)
                    {
                        value = Value::Var(o);
                        if self.state_trace_on() {
                            sinks.place_notes.push(format!("{field}:copied_first"));
                        }
                        false
                    } else {
                        if primed && self.state_trace_on() {
                            sinks.place_notes.push(format!("{field}:element_primed"));
                        }
                        !primed
                    }
                } else if primed {
                    sinks.decline_place = true;
                    sinks.decline_reason = "primed_reads_place";
                    false
                } else if let Some(o) = self.staged_heap_copy(&value, &exp_tp, &mut sinks.hoists) {
                    value = Value::Var(o);
                    if self.state_trace_on() {
                        sinks.place_notes.push(format!("{field}:copy_staged"));
                    }
                    false
                } else {
                    true
                }
            } else {
                false
            };
            if staged {
                if self.state_trace_on() {
                    sinks.place_notes.push(format!("{field}:staged"));
                }
                let tmp = self.vars.work_refs(&exp_tp, &mut self.lexer);
                if !self.first_pass {
                    self.change_var_type(tmp, &exp_tp);
                }
                // loft#1683 — what is staged here is a READ of a place, and where the read is
                // a struct-typed PROJECTION (`b: o.b`, a `ref(Inner)["o"]` that names the
                // parameter's own record — `(B-View)`) the temp is a VIEW: it owns nothing
                // (`@FR-O-Derived`) and takes no scope-exit free.  Left a plain work-ref, the
                // exit freed it against the literal's destination and released the CALLER's
                // store on every call — in a loop the caller's pooled buffer, read back on the
                // next pass (46 strict-store violations on both backends).  The staged
                // expression is the fact, not the temp's deps: a staged WHOLE variable
                // (`Inner { a: a }` stages `a` itself) is a copy that owns its store while its
                // type carries the source's deps (measured: keying on the deps leaked
                // `1184-…` and `880-…`), and a pass-2 tuple buffer carries deps the same way
                // (measured: exempting every borrowing work-ref at the exit leaked one), which
                // is why the mark lives here and not in the scope pass.
                // The fact is the staged EXPRESSION and its type alone — a struct projection
                // mints no store whatever its base, so the temp's deps are not consulted.
                let staged_view = !self.first_pass
                    && matches!(value.unspan(), Value::Call(d, _)
                        if crate::use_analysis::is_projection_op(&self.data, *d))
                    && matches!(
                        self.vars.tp(tmp).base(),
                        Type::Reference(_, _) | Type::Enum(_, true, _)
                    );
                if staged_view {
                    self.vars.set_skip_free(tmp);
                }
                let whole_place =
                    self_read_root.is_some_and(|(xv, xoff)| self.is_the_place(&value, xv, xoff));
                let prev = std::mem::replace(&mut value, Value::Var(tmp));
                sinks.hoists.push(v_set(tmp, prev));
                // `@FR-E-Record`, `@FR-B-Copy` (P4-D2) — every field is reduced before the record
                // is built, and the build re-initialises the place this view names: the view
                // is read into a temp of its own, a copy the frame owns (`BindOrCopy`), as a
                // field value bound first (`l = a.left; a = T { left: l }`) is.  Read later,
                // the view saw the re-initialised record: a child freed, a struct field zero.
                // A read of the destination place ITSELF is not copied: the old record moves
                // into the new one's field (`@FR-R-Demote`'s place clause), and nothing else
                // reads it.
                if staged_view
                    && !whole_place
                    && !crate::env_once!(std::env::var_os("LOFT_NO_PART_READ_COPY").is_some())
                {
                    let own = self.vars.work_refs(&exp_tp, &mut self.lexer);
                    self.change_var_type(own, &exp_tp.without_deps());
                    let view = std::mem::replace(&mut value, Value::Var(own));
                    sinks.hoists.push(v_set(own, view));
                }
            }
            let shared = self.group_given(td_nr, &field, &sinks.filled_collections);
            // `@FR-L-CapOwn` — a literal written into a place the program reads (`s.h = H { f: … }`)
            // replaces the closures that place held, as `s.h.f = …` does.
            let displaces = std::mem::replace(&mut self.fn_field_displaces, sinks.projection_place);
            let bulk = self.handle_field(
                td_nr,
                code,
                list,
                &field,
                &mut value,
                &exp_tp,
                (Some(&value_at), shared),
            );
            self.fn_field_displaces = displaces;
            if let Some(bulk) = bulk {
                sinks.group_fills.push(bulk);
            }
        }
        true
    }

    /// @PLN87 P2.1 — get-or-create the `__orig` witness for a rebindable heap
    /// parameter `param`.  The witness is a skip-free work-ref that will hold the
    /// param's caller-supplied DbRef (stashed at function entry in the parser
    /// preamble); `scopes::check` reads the recorded mapping to emit the
    /// function-exit `OpFreeRefIfDistinct(param, witness)`.  Idempotent — a param
    /// reassigned several times reuses one witness.  Final pass only.
    /// @PLN87 P2.1 — true if `v_nr` is a SYNTHETIC parameter: a `hidden`
    /// return-buffer the compiler promoted (e.g. an NRVO `result` out-param —
    /// user-named, so it is NOT `_`-prefixed, yet `hidden` in the attributes).
    /// Such a buffer MUST keep its in-place write — the caller receives the
    /// value through it — so it is never rebound.
    pub(crate) fn is_hidden_param(&self, v_nr: u16) -> bool {
        self.context != u32::MAX
            && self
                .data
                .def(self.context)
                .attributes()
                .iter()
                .any(|a| a.hidden && self.vars.var(a.var_name()) == v_nr)
    }

    pub(crate) fn ensure_rebind_witness(&mut self, param: u16) -> u16 {
        if let Some(orig) = self.vars.rebind_orig(param) {
            return orig;
        }
        let tp = self.vars.tp(param).clone();
        let orig = self.vars.work_refs(&tp, &mut self.lexer);
        // The witness only WITNESSES the caller's store (its store_nr is the
        // distinctness key) — it must never free it, so it is skip_free.  And it
        // never OWNS a store: mark it inline_ref so its entry null-init lowers to
        // `OpInitRefSentinel` (no allocation) rather than `OpInitRef` (which would
        // allocate a store the stash then orphans — a leak); the value is
        // supplied by the entry stash `Set(orig, param)` (a raw DbRef copy).
        self.vars.set_skip_free(orig);
        self.vars.mark_inline_ref(orig);
        self.vars.set_rebind_orig(param, orig);
        orig
    }

    /// @PLN165 D4 (@FR-G-Type) — the instance a literal of the generic struct `template` builds.  The
    /// `expected` instance (a binding's annotation, a parameter) where one applies, as `v:
    /// vector<integer> = []` takes its element type from the annotation — unless the literal
    /// is the RECEIVER of a postfix (`Pair { k: 1, v: "a" }.swap()`), whose expected type is
    /// the method's result: taken, it built `Pair<text, integer>` for that literal (loft#1304's
    /// postfix class, for the instance a literal builds).  Otherwise each variable binds to
    /// what the first field value whose declared type mentions it relates to —
    /// [`Parser::resolve_type_var`], the pairing a call's arguments bind through — so `Box {
    /// v: 1 }` builds `Box<integer>` as `id(1)` instantiates `id<integer>`.
    ///
    /// The values are read once to learn their types, and the token after the literal says
    /// whether it is a receiver: the end of a real read, never a walk past the body, which
    /// records tokens a parse would not read (a format string's holes) and leaves the caret
    /// where it stopped (`Parser::inplace_hint_declined`).  With an instance the lexer is put
    /// back and the literal built against it exactly as an annotated one is, and what its
    /// values report is reported by that second read.  `None` when a variable stays unbound
    /// or two fields bind it to two types: the first read was the literal's whole read, and
    /// on pass 2 the refusal names the variable and the annotation that cures it, unless a
    /// value already reported (the site is poisoned, not explained twice).
    ///
    /// The first read leaves no trace, because pass 2 may not repeat it: a bound variable's
    /// pass-1 type is the literal's expected instance there.  Whatever it numbers per pass
    /// would renumber what follows — a `_vec_N` temporary left standing took the name the
    /// next vector wanted (`_vec_1` met `vector<Mine>` under a `vector<text>`), and a lambda
    /// is a definition numbered per enclosing function by `lambda_counters`.  So the variable table is put back
    /// whole, and while [`Parser::discovering`] a lambda defines nothing: the long form
    /// answers the type its header spells, and a short one — whose parameter types come from
    /// the very type this read is after — answers nothing, and its field binds nothing.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn literal_instance(
        &mut self,
        fields_of: u32,
        template: u32,
        at: &Position,
        expected: u32,
    ) -> Option<u32> {
        let link = self.lexer.link();
        let table = self.vars.clone();
        let closure_work = self.last_closure_work_var;
        self.discovering += 1;
        let mark = self.lexer.diagnostics().mark();
        let errors = self.lexer.diagnostics().error_count();
        let mut values: Vec<(String, Type)> = Vec::new();
        // Fields whose value held a short lambda the read stepped over.
        let mut lambdas: Vec<String> = Vec::new();
        self.lexer.token("{");
        while !self.lexer.peek_token("}") {
            let field_link = self.lexer.link();
            let (field, is_ident) = if let Some(id) = self.lexer.has_identifier() {
                (id, true)
            } else if let Some(s) = self.lexer.has_cstring() {
                (s, false)
            } else {
                break;
            };
            if !self.lexer.has_token(":") {
                if is_ident && (self.lexer.peek_token(",") || self.lexer.peek_token("}")) {
                    self.lexer.revert(field_link);
                } else {
                    break;
                }
            }
            let outer = std::mem::replace(&mut self.expected, Type::Unknown(0));
            let skipped = std::mem::replace(&mut self.discovery_skipped_lambda, false);
            let mut value = Value::Null;
            let tp = self.expression(&mut value);
            self.expected = outer;
            let tp = if self.discovery_skipped_lambda {
                lambdas.push(field.clone());
                Type::Unknown(0)
            } else {
                tp
            };
            self.discovery_skipped_lambda = skipped;
            values.push((field, tp));
            if !self.lexer.has_token(",") {
                break;
            }
        }
        // An update's base is a record of the literal's own type (`@FR-B-Copy`), so its type
        // names the instance outright — `p = Pair { n: 9, ..p }` names no `T` through its
        // fields (@PLN236 P4-G2).  A `&` base by the record it links (`@FR-C-Ref`).
        let mut from_base = None;
        if self.lexer.has_token("..") {
            let outer = std::mem::replace(&mut self.expected, Type::Unknown(0));
            let mut value = Value::Null;
            let tp = self.expression(&mut value);
            self.expected = outer;
            self.lexer.has_token(",");
            from_base = match tp.peel_link().base() {
                Type::Reference(d, _) if self.data.def(*d).instance_of == template => Some(*d),
                Type::Reference(d, _)
                    if self.data.def_type(*d) == DefType::EnumValue
                        && self.data.def(self.data.def(*d).parent).instance_of == template =>
                {
                    Some(self.data.def(*d).parent)
                }
                Type::Enum(e, _, _) if self.data.def(*e).instance_of == template => Some(*e),
                _ => None,
            };
        }
        self.discovering -= 1;
        let reported = self.lexer.diagnostics().error_count() > errors;
        let closed = self.lexer.has_token("}");
        let receiver = closed && (self.lexer.peek_token(".") || self.lexer.peek_token("["));
        self.vars = table;
        self.last_closure_work_var = closure_work;
        if expected != u32::MAX && !receiver {
            self.lexer.revert(link);
            self.lexer.rewind_diagnostics(mark);
            return Some(expected);
        }
        if let Some(inst) = from_base {
            self.lexer.revert(link);
            self.lexer.rewind_diagnostics(mark);
            return Some(inst);
        }
        let name = self.data.def(fields_of).name().to_string();
        // (field, its declared type, its value's type) — an unknown field is the second
        // read's to report.
        let fields: Vec<(String, Type, Type)> = values
            .into_iter()
            .filter_map(|(f, value)| {
                let nr = self.data.attr(fields_of, &f);
                (nr != usize::MAX).then(|| {
                    let declared = self.data.attr_type(fields_of, nr);
                    (f, declared, value)
                })
            })
            .collect();
        let mut bindings: Vec<(u32, Type)> = Vec::new();
        let mut refusal = None;
        for v in self.data.def(template).type_params.clone() {
            let spelled = crate::data::Data::type_var_spelling(self.data.def(v).name()).to_string();
            let mut bound: Option<(String, Type)> = None;
            for (f, declared, value) in &fields {
                if !self.data.type_mentions(declared, v) {
                    continue;
                }
                // `null`, a call answering nothing and a value poisoned by its own report
                // name no type; they bind nothing.
                let got = Self::resolve_type_var(&self.data, declared, v, value);
                if got.is_unknown() || matches!(got.base(), Type::Null | Type::Void | Type::Never) {
                    continue;
                }
                match &bound {
                    None => bound = Some((f.clone(), got)),
                    Some((first, b)) => {
                        // Closed: `vector<Tree<T>>` at `T = integer` is `vector<Tree<integer>>`.
                        let expected = self.close_open(declared, &[(v, b.clone())]);
                        let mut trial = Value::Null;
                        if refusal.is_none()
                            && !self.convert_admitting(&mut trial, value, &expected)
                        {
                            refusal = Some(format!(
                                "`{name} {{ … }}` binds {spelled} to {} through `{first}` and to \
                                 {} through `{f}` — a type variable is one type in a literal; give \
                                 `{f}` a value of the same type, or give the two fields a variable \
                                 each",
                                b.source_name(&self.data),
                                got.source_name(&self.data),
                            ));
                        }
                    }
                }
            }
            if let Some((_, b)) = bound {
                bindings.push((v, b));
            } else if refusal.is_none() {
                // The binding's type is the TYPE the literal builds: a generic enum's variant
                // has none of its own (`P<integer>` names nothing), so the cure names its enum.
                let typed = if self.data.def_type(fields_of) == crate::data::DefType::EnumValue {
                    self.data
                        .def(self.data.def(fields_of).parent())
                        .name()
                        .to_string()
                } else {
                    name.clone()
                };
                let through_lambda = fields.iter().find(|(f, declared, _)| {
                    lambdas.contains(f) && self.data.type_mentions(declared, v)
                });
                refusal = Some(if let Some((f, _, _)) = through_lambda {
                    format!(
                        "`{name} {{ … }}` cannot tell what {spelled} is — the `|…|` lambda in \
                         `{f}` takes its types from the field; spell it `fn(…) -> <type> {{ … }}`, \
                         or give the binding its type, `x: {typed}<integer> = {name} {{ … }}`"
                    )
                } else {
                    format!(
                        "`{name} {{ … }}` cannot tell what {spelled} is — no field value names it; \
                         give the binding its type, `x: {typed}<integer> = {name} {{ … }}`"
                    )
                });
            }
        }
        if let Some(message) = refusal {
            if !closed {
                // A value the read could not finish: the rest of the body is stepped over.
                self.lexer.revert(link);
                self.skip_braced();
            }
            if !self.first_pass && !reported {
                self.lexer.rewind_diagnostics(mark);
                // At the literal's name: the read has run on to the token after it.
                diagnostic_at!(self.lexer, at, Level::Error, "{message}");
            }
            return None;
        }
        self.lexer.revert(link);
        self.lexer.rewind_diagnostics(mark);
        // `@FR-C-Var` — a field of type `T` is of the enum, as a field written out is.
        let args: Vec<Type> = bindings
            .into_iter()
            .map(|(_, b)| Self::whole_element(&self.data, b))
            .collect();
        let inst = self.instance_def(template, &args);
        (inst != u32::MAX).then_some(inst)
    }

    /// The context a place declared `tp` gives a generic literal standing there — a struct
    /// field's value, a vector element (loft#2731): the instance it builds when its field
    /// values name no type variable, as a binding's annotation gives it (`literal_instance`
    /// reads `expected`).  An instance of a generic struct or enum is its own context; a
    /// nullable one in either spelling (`τ?`, and `__nullable<τ>`, which a nullable record
    /// field is rewritten to before pass 2) is `τ?`, as a nullable local's annotation is.
    /// A type a template builds is its own context too, so a template in an arm of the place's
    /// value builds it (`@FR-F-Target-Pos`).  `None` for every other type.
    pub(crate) fn literal_context(&self, tp: &Type) -> Option<Type> {
        let generic = |d: u32| d != u32::MAX && self.data.def(d).instance_of != u32::MAX;
        match tp.base() {
            Type::Reference(d, _) | Type::Enum(d, _, _) if generic(*d) => Some(tp.clone()),
            _ if self.interpolation_target(tp) != u32::MAX => Some(tp.clone()),
            _ => self
                .data
                .nullable_struct_payload(tp)
                .filter(|&d| generic(d))
                .map(|d| Type::Optional(Box::new(Type::Reference(d, crate::data::Deps::none())))),
        }
    }

    /// A literal of the OPEN instance `open` (@PLN165 D5): its field values, parsed each
    /// against its declared field type, deferred as a [`Parser::TV_OBJECT`] each monomorph
    /// builds into a fresh record of the instance it names (`lower_open_object`).
    fn open_literal(&mut self, open: u32, code: &mut Value) -> Type {
        let mut fields = vec![Value::Int(open as i32)];
        let mut base = None;
        let facts_at_open = self.facts_snapshot();
        let open_at = *self.lexer.peek_pos();
        let ahead = (self.context, open_at.line, open_at.pos);
        if !self.first_pass {
            self.apply_writes_ahead(ahead);
        }
        self.lexer.token("{");
        while !self.lexer.peek_token("}") {
            if self.lexer.has_token("..") {
                // `(E-Record)` — the base is reduced before the field values written ahead of it.
                base = Some(self.parse_as_at(&facts_at_open, ahead, |p| p.open_update_base(open)));
                break;
            }
            let field_link = self.lexer.link();
            let (field, is_ident) = if let Some(id) = self.lexer.has_identifier() {
                (id, true)
            } else if let Some(s) = self.lexer.has_cstring() {
                (s, false)
            } else {
                break;
            };
            if !self.lexer.has_token(":") {
                if is_ident && (self.lexer.peek_token(",") || self.lexer.peek_token("}")) {
                    self.lexer.revert(field_link);
                } else {
                    self.lexer.token(":");
                }
            }
            let nr = self.data.attr(open, &field);
            if nr == usize::MAX && !self.first_pass {
                let shown = self.data.def(open).name().to_string();
                diagnostic!(self.lexer, Level::Error, "Unknown field {shown}.{field}");
            }
            let declared = if nr == usize::MAX {
                Type::Unknown(0)
            } else {
                self.data.attr_type(open, nr)
            };
            let outer = std::mem::replace(&mut self.expected, declared);
            let mut value = Value::Null;
            let mut tp = self.expression(&mut value);
            self.expected = outer;
            // `(Slice-Value)` — a slice as a field's value is the vector the field wants.
            if let Some(a_nr) = self
                .data
                .def(open)
                .attributes()
                .iter()
                .position(|a| a.name == field)
            {
                let declared = self.data.attr_type(open, a_nr);
                if let Some(vt) = self.iterator_as_vector(&mut value, &tp, &declared) {
                    tp = vt;
                }
                self.slice_as_cursor(&mut value, &tp, &declared);
            }
            fields.push(v_block(
                vec![Value::Text(field), value],
                tp,
                Self::TV_OBJECT_FIELD,
            ));
            if !self.lexer.has_token(",") {
                break;
            }
        }
        self.lexer.token("}");
        // Where the literal is — what its field checks report, as the twin's do
        // (`parse_object` reads the position here too) — the lowering runs at the call.
        let pos = *self.lexer.pos();
        fields.insert(1, self.site_file(pos.file.as_str()));
        fields.insert(2, Value::Int(pos.line as i32));
        let tp = self.literal_type(open);
        match base {
            Some(Some(b)) => fields.push(b),
            // A base the update refuses: reported, and the literal is no value.
            Some(None) => {
                *code = Value::Null;
                return Type::Never;
            }
            None => {}
        }
        *code = v_block(fields, tp.clone(), Self::TV_OBJECT);
        tp
    }

    /// The `..base` of an update of the OPEN instance `open` (`@FR-B-Copy`, @PLN236 P4-G2),
    /// the cursor past the `..`: the base judged as [`Parser::parse_object_update`] judges
    /// it — a `&` name by the record it links (`@FR-C-Ref`), an absent one refused, one of
    /// another type refused — and carried as a [`Parser::TV_OBJECT_BASE`] for each monomorph
    /// to copy.  `None` when it is refused (reported on pass 2); the base is the last entry.
    fn open_update_base(&mut self, open: u32) -> Option<Value> {
        let base_pos = *self.lexer.peek_pos();
        let mut base = Value::Null;
        if self.base_absent() {
            return None;
        }
        let own = self.literal_type(open);
        let outer = std::mem::replace(&mut self.expected, own);
        let base_tp = self.expression(&mut base);
        self.expected = outer;
        self.lexer.has_token(",");
        if !self.lexer.peek_token("}") {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`..base` is the last entry of the literal — write the named fields before it"
                );
            }
            self.skip_object_body();
            return None;
        }
        let base_tp = self.judge_update_base(open, base_tp, &base_pos)?;
        Some(v_block(vec![base], base_tp, Self::TV_OBJECT_BASE))
    }

    /// The open instance `d` is a variant of (@PLN165 D8), when it is one.
    fn open_variant_parent(&self, d: u32) -> Option<u32> {
        (self.data.def_type(d) == DefType::EnumValue && self.data.is_open_instance(d))
            .then(|| self.data.def(d).parent)
    }

    /// The type a literal of `d` has: a record's reference, or a variant's enum.
    pub(crate) fn literal_type(&self, d: u32) -> Type {
        if self.data.def_type(d) == DefType::EnumValue {
            self.data.def(d).returned().clone()
        } else {
            Type::Reference(d, crate::data::Deps::none())
        }
    }

    /// [`Data::open_instance_bindings`](crate::data::Data::open_instance_bindings), with each
    /// concrete instance it mints on pass 2 laid out as [`Parser::instance_def`] lays one out.
    pub(crate) fn open_instance_bindings(
        &mut self,
        bindings: &[(u32, Type)],
        template: u32,
    ) -> Vec<(u32, Type)> {
        let pairs = self
            .data
            .open_instance_bindings(&mut self.lexer, bindings, template);
        for (_, bound) in &pairs {
            if let Type::Reference(d, _) = bound.base() {
                self.lay_out_instance(*d);
            }
        }
        pairs
    }

    /// [`Data::close_open`](crate::data::Data::close_open), with each instance it names laid
    /// out as [`Parser::instance_def`] lays out one it mints on pass 2.
    pub(crate) fn close_open(&mut self, tp: &Type, bindings: &[(u32, Type)]) -> Type {
        let closed = self.data.close_open(&mut self.lexer, tp, bindings);
        let mut named: Vec<u32> = Vec::new();
        closed.any_node(&mut |t| {
            if let Type::Reference(d, _) | Type::Enum(d, _, _) = t.base() {
                named.push(*d);
            }
            false
        });
        for d in named {
            if self.data.def(d).instance_of != u32::MAX {
                self.lay_out_instance(d);
            }
        }
        closed
    }

    fn lay_out_instance(&mut self, inst: u32) {
        if !self.first_pass && inst != u32::MAX && self.data.def(inst).known_type() == u16::MAX {
            // A record that contains itself has no layout: the check `fill_all` makes at the end
            // of pass 1, made here for an instance first laid out on pass 2 (one whose field
            // named a generic struct declared below), and reported as its twin would be.
            let mut visiting = std::collections::HashSet::new();
            if !self.data.is_open_instance(inst) && self.data.has_value_cycle(inst, &mut visiting) {
                if self.cyclic_instances.insert(inst) {
                    let shown =
                        Type::Reference(inst, crate::data::Deps::none()).source_name(&self.data);
                    let at = *self.data.def(inst).position();
                    self.lexer.pos_diagnostic(
                        Level::Error,
                        &at,
                        &format!(
                            "Struct '{shown}' contains itself (directly or indirectly) — use \
                             reference<{shown}> to break the cycle"
                        ),
                    );
                }
                return;
            }
            // An ENUM instance is registered as an enum and laid out through its variants;
            // handed to `fill_database` it took a record's row, and the end of the pass then
            // stamped its variants onto a type that is no enum.
            if self.data.def_type(inst) == crate::data::DefType::Enum {
                crate::typedef::lay_out_late_enum(&mut self.data, &mut self.database, inst);
                return;
            }
            crate::typedef::fill_database(&mut self.data, &mut self.database, inst);
            self.database
                .lay_out_record(self.data.def(inst).known_type());
        }
    }

    /// [`Data::instance_def`](crate::data::Data::instance_def), and on pass 2 the layout an
    /// instance minted there has missed: the file's `fill_all` ran at the end of pass 1, so an
    /// instance whose argument was a forward reference then (`Box { v: later() }`, `x: Box<Q>`
    /// above `struct Q`) is registered and laid out here, before the code that reads its field
    /// positions — the closure record's on-demand registration.
    pub(crate) fn instance_def(&mut self, template: u32, args: &[Type]) -> u32 {
        let inst = self.data.instance_def(&mut self.lexer, template, args);
        self.lay_out_instance(inst);
        self.check_named_instance(inst);
        inst
    }

    /// Field `a` of `d` where it was declared: an instance's is its template's, by name — a
    /// template also holds its methods, and one may stand between two fields.
    fn declared_field(&self, d: u32, a: usize) -> (u32, usize) {
        let def = self.data.def(d);
        // A variant of a generic enum's instance: the variant of that name in the template.
        let template = if def.def_type() == DefType::EnumValue && def.parent != u32::MAX {
            self.data
                .variant_of(self.data.def(def.parent).instance_of, def.name())
        } else {
            def.instance_of
        };
        if template == u32::MAX {
            return (d, a);
        }
        match self
            .data
            .attr(template, &self.data.def(d).attributes()[a].name)
        {
            usize::MAX => (d, a),
            at => (template, at),
        }
    }

    /// The `assert(…)` on field `a` of `d`, bound to `d`.  An instance runs its TEMPLATE's:
    /// the copy `instance_def` took can predate the template's pass-2 parse, which is when a
    /// field check is stored.
    pub(crate) fn field_check(&mut self, d: u32, a: usize) -> Value {
        let (owner, a) = self.declared_field(d, a);
        let code = self.data.def(owner).attributes()[a].check.clone();
        self.bind_instance_code(code, d)
    }

    /// The stored default of field `a` of `d`, bound to `d`: an instance reads its TEMPLATE's, as
    /// [`Parser::field_check`] does, since what it calls may be declared below the struct.
    pub(crate) fn field_default_code(&mut self, d: u32, a: usize) -> Value {
        let (owner, a) = self.declared_field(d, a);
        let code = self.data.attr_value(owner, a);
        let code = self.bind_instance_code(code, d);
        let own = self.record_param_type(d);
        self.instance_default(code, &[own])
    }

    /// The message of that check, read where [`Parser::field_check`] reads the check.
    pub(crate) fn field_check_message(&self, d: u32, a: usize) -> Value {
        let (owner, a) = self.declared_field(d, a);
        self.data.def(owner).attributes()[a].check_message.clone()
    }

    /// Bind code a generic struct's declaration lowered — a field `assert`, a stored default
    /// that reads the record — to its instance `d` (@PLN165): each field read the template
    /// deferred (`Parser::TV_FIELD` naming the template, whose positions depend on the
    /// arguments) becomes the instance's own read, as its twin's declaration lowered it.
    /// Any other definition's code is returned as it is.
    pub(crate) fn bind_instance_code(&mut self, mut code: Value, d: u32) -> Value {
        let template = self.data.def(d).instance_of;
        if template == u32::MAX || code == Value::Null {
            return code;
        }
        code.map_nodes(&mut |v| {
            if let Value::Block(bl) = v.unspan()
                && bl.name == Self::TV_FIELD
                && let [Value::Int(open), Value::Int(f_nr), receiver] = &bl.operators[..]
                && *open as u32 == template
            {
                // (By name, as `declared_field`: the template's methods stand among its fields.)
                let name = self.data.attr_name(template, *f_nr as usize);
                let (f_nr, receiver) = (self.data.attr(d, &name), receiver.clone());
                *v = self.get_field(d, f_nr, receiver);
            }
        });
        code
    }

    /// Consume a `{ … }` body whole, nested braces included, stopping at the end of input —
    /// what a literal refused before its fields are typed leaves behind, so the parser stays
    /// aligned for the next statement.
    pub(crate) fn skip_braced(&mut self) {
        if self.lexer.has_token("{") {
            self.skip_to_close("{", "}");
        }
    }

    /// Consume the rest of a group whose `open` is already read, through its `close`, nested
    /// groups of the same kind included and stopping at the end of input.
    pub(crate) fn skip_to_close(&mut self, open: &'static str, close: &'static str) {
        let mut depth = 1u32;
        while depth > 0 {
            if self.lexer.has_token(open) {
                depth += 1;
            } else if self.lexer.has_token(close) {
                depth -= 1;
            } else if matches!(self.lexer.peek().has, crate::lexer::LexItem::None) {
                return;
            } else {
                self.lexer.cont();
            }
        }
    }

    /// Is `v_nr` an ELEMENT slot typed as the enum whose variant `td_nr` is?  The slot is a
    /// record of the enum `OpNewRecord` carved out, and a literal of the variant writes every
    /// field the variant has and its tag, so it is built there as a struct literal is — rather
    /// than in a work-ref copied in, which also costs the append its push header.
    fn variant_fills_element(&self, v_nr: u16, td_nr: u32) -> bool {
        self.vars.is_inline_ref(v_nr) && self.is_variant_of_local(v_nr, td_nr)
    }

    /// Is `td_nr` a variant of the struct-enum local `v_nr` holds?  `@FR-R-InPlaceLiteral`'s
    /// variant clause: a variant literal writes every field the variant has and its tag, so
    /// rebinding the whole local to it is built in the local's store as a struct literal is —
    /// `OpDatabase` with the variant's type re-inits that store — rather than on a work
    /// reference copied over — and so is a return buffer (a hidden parameter), as a struct
    /// literal returned is built there.  `LOFT_NO_VARIANT_INPLACE=1` keeps the work reference.
    fn variant_rebinds_local(&self, v_nr: u16, td_nr: u32) -> bool {
        crate::keys::variant_literal_in_place()
            && (!self.vars.is_argument(v_nr) || self.is_hidden_param(v_nr))
            && self.is_variant_of_local(v_nr, td_nr)
    }

    /// Watch `dest` while a member of a literal rebuilt into it is parsed: `dest` itself and
    /// every variable viewing its store — the set `reads_place` asks of a staged field, so the
    /// two roads agree on what reads the destination (`@FR-R-InPlaceLiteral`).  Answers the
    /// outer watch, which the caller puts back.
    fn arm_rebuild_watch(&mut self, dest: u16) -> (RebuildWatch, bool) {
        let mut vars: Vec<u16> = self.vars.store_viewers(dest).into_iter().collect();
        vars.push(dest);
        let watch = RebuildWatch {
            context: self.context,
            vars,
            captures_only: false,
        };
        (
            std::mem::replace(&mut self.rebuild_watch, watch),
            std::mem::replace(&mut self.rebuild_watch_hit, false),
        )
    }

    /// [`Self::arm_rebuild_watch`] for a member that only a lambda capturing `dest` declines.
    fn arm_capture_watch(&mut self, dest: u16) -> (RebuildWatch, bool) {
        let watch = RebuildWatch {
            context: self.context,
            vars: vec![dest],
            captures_only: true,
        };
        (
            std::mem::replace(&mut self.rebuild_watch, watch),
            std::mem::replace(&mut self.rebuild_watch_hit, false),
        )
    }

    fn is_variant_of_local(&self, v_nr: u16, td_nr: u32) -> bool {
        self.data.def_type(td_nr) == DefType::EnumValue
            && matches!(self.vars.tp(v_nr).base(), Type::Enum(d, true, _) if *d == self.data.def(td_nr).parent)
    }

    /// A struct or variant literal: one level of depth (`crate::limits`), since its field
    /// values are parsed without passing through `expression`, so a literal nested in a field
    /// counts here.
    ///
    /// `@FR-E-Record`: the field values are reduced in the order the literal WRITES them,
    /// each once — they are parsed and emitted in source order, whatever order the type
    /// declares its fields in.
    pub(crate) fn parse_object(&mut self, td_nr: u32, code: &mut Value) -> Type {
        self.state_route("parse_object");
        if !self.enter_depth() {
            return Type::Unknown(0);
        }
        let around = self.stands_in(IN_RECORD);
        let t = self.parse_object_inner(td_nr, code);
        self.stands_again(around);
        self.leave_depth();
        t
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn parse_object_inner(&mut self, td_nr: u32, code: &mut Value) -> Type {
        let built = if self.data.def_type(td_nr) == DefType::EnumValue {
            "variant"
        } else {
            "literal"
        };
        // `@FR-F-Visible` — an update is the copy and the field writes it stands for
        // (`@FR-B-Copy`), so it is admitted where they are: it builds nothing the base did not
        // hold, and each named field is checked as the write it is (`parse_object_update`).
        if !self.literal_is_update() {
            self.check_visibility(built, td_nr, usize::MAX);
            self.refuse_building_a_name_only_type(td_nr);
        }
        // @PLN25 single-payload: a `__nullable<S>::Some` variant's body uses S's field names,
        // which live in the inline `payload` field — not `Some`'s direct fields {enum, payload}.
        // Allocate the `Some` record, set the discriminant present, and parse the body as a
        // dense `S` directly into the inline `payload` sub-ref.  See single-payload-refactor.md.
        if self.data.def_type(td_nr) == DefType::EnumValue {
            let payload_attr = self.data.attr(td_nr, "payload");
            let parent = self.data.def(td_nr).parent;
            if payload_attr != usize::MAX
                && parent != u32::MAX
                && self.data.def(parent).name.starts_with("__nullable<")
                && let Type::Reference(struct_d, _) = self.data.attr_type(td_nr, payload_attr)
            {
                return self.parse_some_payload_object(parent, td_nr, struct_d, code);
            }
        }
        let link = self.lexer.link();
        if !self.lexer.has_token("{") {
            self.lexer.revert(link);
            return Type::Unknown(0);
        }
        // The omitted-field advice is only decidable once the whole body is read, and by then
        // the cursor sits past the closing `}` — on the next statement for a one-line literal.
        // Keep the opening brace's position to point the caret at the literal it names
        // (DIAGNOSTICS.md § Adding a code, step 4).
        let literal_pos = *self.lexer.pos();
        let lambdas_named = self.lambdas_named;
        // Asked before the staging of an in-place literal is set up: one built apart has none.
        let declined_place = std::mem::take(&mut self.inplace_place_declined)
            || (!self.first_pass && self.is_field(code) && self.covers_a_capture(td_nr, code));
        let fresh_enum_field = std::mem::take(&mut self.fresh_enum_field);
        let mut place_hint: Option<Value> = None;
        let mut list = Vec::new();
        let mut new_object = false;
        let mut in_place_var: Option<u16> = None;
        // The binding a literal rebinds through a construction temporary (`x = S { … }` on a
        // local that views, built into a `__ref_p2_N` and bound), and that temporary: after
        // the field loop, a literal that reads the binding takes `(O-Detach)`'s deferred
        // detach (see the splice before the block is built).
        let mut rebind_through: Option<(u16, u16)> = None;
        // @FR-R-InPlaceLiteral's staging clause — the variable a field initialiser must be
        // hoisted for, which is NOT `in_place_var`: that one also drives the retry below
        // (`*code = Value::Var(v_nr)`), which is only meaningful for a whole-variable
        // destination.  A literal written into a PROJECTION (`o.f = S { … }`, and the element
        // place C1 adds) writes straight into the place with no re-init, so it needs the
        // hoist and must not reach the retry.
        let mut self_read_root: Option<(u16, u32)> = None;
        let mut sinks = FieldSinks::default();
        // The reset of an embedded enum place a variant literal is written into (see
        // `variant_place_reset`), spliced after the hoisted reads and before the first write.
        let mut variant_reset: Vec<Value> = Vec::new();
        let work = self.vars.work_ref();
        // Both sequences: the construction arms below mint from the pass-2-only
        // `__ref_p2_N` one (loft#848), and an abandoned construction must clean
        // whichever it took.
        let work_p2 = self.vars.work_ref_p2();
        // `code` arriving as `Value::Var(dest)` is the assignment's destination HINT — build
        // here instead of into a temp.  It is valid for `m = S { … }`, where the literal IS the
        // whole right-hand side, and invalid the moment the parser descends into a
        // sub-expression: the hint is threaded down as one `&mut Value` and nothing clears it
        // on the way (loft#1304).
        //
        // A unary prefix operator is the descent this DOES cover — `Parser::prefix_operand` is
        // set across `-x` / `!x` / `~x`'s operand parse, so `m = -S { … }` no longer builds the
        // literal into the variable that receives the NEGATION's result.
        //
        // ⚠ The POSTFIX descent (`m = S { … }.f(…)`, `m = S { … } + S { … }`) is NOT covered
        // and stays open on loft#1304.  Two cures were built and measured, and both are
        // recorded on the issue: a look-ahead past the balanced body is NOT transparent —
        // `Lexer::revert` replays tokens but its closing `cont()` resets `prev_end` from
        // wherever the walk stopped, and three parse-error baselines moved a column even when
        // the answer was DISCARDED — and declining the hint outright loses the `&`-link
        // reshape refusal, which is derived from the in-place construction.
        let hint_is_the_whole_value = !self.prefix_operand && !self.inplace_hint_declined;
        // `@FR-B-Copy` — the destination a `S { f: e, ..base }` UPDATE binds (loft-lang/plans#202
        // P2): the user's own variable when the literal is its whole right-hand side, else none
        // and the update builds a temporary.  Taken here, before the roads below replace
        // `code` with a work reference of their own.
        let update_dest = match code {
            Value::Var(v)
                if hint_is_the_whole_value
                    && *v != u16::MAX
                    && !self.vars.is_compiler_generated(*v) =>
            {
                Some(*v)
            }
            _ => None,
        };
        // `@FR-B-Copy` — the PLACE an update is assigned to (`v[i] = U { …, ..v[i] }`), when
        // the literal is the assignment's whole value: an update whose base is that place is
        // written into it (`Parser::parse_object_update`).  Pass 2, as the literal's own
        // in-place road below.
        let update_place = (!self.first_pass
            && hint_is_the_whole_value
            && matches!(code.unspan(), Value::Call(..))
            && crate::use_analysis::projection_root_field_place(&self.data, code)
                .is_some_and(|place| !self.vars.is_compiler_generated(place.0)))
        .then(|| code.clone());
        // `@FR-B-Copy` — `E { ..base }` on a struct-enum is the whole-value copy, the update
        // road with no named fields (loft#2728).
        if self.data.def_type(td_nr) == DefType::Enum {
            self.lexer.revert(link);
            return self.parse_object_update(td_nr, code, update_dest, &literal_pos);
        }
        // Pass 1 met this literal's `..base` after its fields; pass 2 takes the update road
        // here, before the roads below mint a work reference for a record the update never
        // builds.
        if !self.first_pass
            && self
                .update_literals
                .contains(&(self.context, literal_pos.line, literal_pos.pos))
        {
            self.lexer.revert(link);
            self.update_place = update_place;
            return self.parse_object_update(td_nr, code, update_dest, &literal_pos);
        }
        // A literal written into a PROJECTION place (`o.f = S { … }`) builds THERE — the field
        // writes take the place as their receiver and there is no temporary — so its
        // initialisers need @FR-R-InPlaceLiteral's staging exactly as a whole-variable rebind's
        // do.  Read through the same walk every other reader of "which place is this?" uses, so
        // the two cannot disagree; a destination it cannot name yields no root and keeps
        // today's behaviour.  The offset is the root's own field (`g.h.c` is `off_h`), the one
        // `reads_place` matches against an `OpGetField` on the root.
        if !self.first_pass
            && !declined_place
            && !matches!(code, Value::Var(_))
            && let Some(place) = crate::use_analysis::projection_root_field_place(&self.data, code)
                .filter(|p| !self.vars.is_compiler_generated(p.0))
                .or_else(|| self.capture_slot_place(code))
        {
            self_read_root = Some(place);
            place_hint = Some(code.clone());
            sinks.projection_place = true;
        }
        if let Value::Var(v_nr) = code
            && hint_is_the_whole_value
        {
            let var_tp = self.vars.tp(*v_nr).clone();
            // `@FR-N-Road` — the destination's type is read through `base()`: `x: S? = S { … }`
            // builds in `x` as `x: S = S { … }` does, because @C90 makes the two the same slot.
            // `LOFT_NO_NULLABLE_INPLACE=1` keeps a nullable destination on a work reference.
            let dest_tp = if crate::keys::nullable_literal_in_place() {
                var_tp.base()
            } else {
                &var_tp
            };
            let type_matches =
                var_tp.is_unknown() || matches!(dest_tp, Type::Reference(d, _) if *d == td_nr);
            let type_matches = type_matches
                || self.variant_fills_element(*v_nr, td_nr)
                || self.variant_rebinds_local(*v_nr, td_nr);
            // loft#660 — a vector-literal ELEMENT alias is never an in-place
            // allocation target.  Its storage is the slot `OpNewRecord` already
            // carved out of the container, so re-allocating it here (`OpDatabase`)
            // hands the field initialisers a DIFFERENT record and leaves the slot
            // holding whatever the surrounding writes put there: `OpFinishRecord`
            // then commits the wrong record — the element vanishes (length 0), or
            // its payload lands on an outer struct's field, or the read walks a
            // bogus rec-id and SIGSEGVs.
            //
            // Ownership is the invariant, not the presence of a dep: an element
            // whose container is a field DbRef (a vector inside an enum payload) has
            // no container VARIABLE to depend on, so a dep-only test read it as
            // owning.  `owns_store` is the one predicate that answers it, shared with
            // the C backend so parser and codegen cannot drift (loft#664).
            // @FR-L-CapHeap (loft#1447) — in-place reuse of the slot's store is licensed
            // only while this local is the store's SOLE holder.  A closure record built
            // over it is a second holder, and `(L-CapHeap)` says that record answers the
            // value it was BUILT with — so re-minting the same store here would make it
            // answer the rebind.  Asked as its own predicate rather than by widening
            // `owns_store`, which answers the FREE question and is shared with
            // the C backend.  The `else if` below carries the same term, so a
            // captured local ROUTES to the fresh-buffer arm instead of falling between the
            // two — without it the field initialisers write into uninitialised storage,
            // which is the failure that branch's own comment describes.
            // `@FR-R-InPlaceLiteral` — and only a local no earlier bind left viewing another store
            // (`viewed_by_an_earlier_bind`): its type keeps the last bind's deps alone.
            let viewed_before = self.vars.viewed_by_an_earlier_bind(*v_nr);
            // `@FR-O-Borrow-Final` — and only a local no LATER bind makes a view either: `owns_store` reads
            // this pass's list, which has not met `r = b.tp` further down yet, so pass 1's
            // final list is the lookahead (`viewed_in_pass_one`).  A user local only, as the
            // fresh-buffer arm below takes user locals only.
            let viewed_later =
                self.vars.viewed_in_pass_one(*v_nr) && !self.vars.is_compiler_generated(*v_nr);
            if self.vars.owns_store(*v_nr)
                && type_matches
                && !self.vars.rebind_must_mint(*v_nr)
                && !viewed_before
                && !viewed_later
            {
                // #330: remember the in-place target — a field initialiser
                // that READS it must be hoisted ABOVE the OpDatabase re-init
                // (see the hoist in parse_object_field and the splice after
                // the field loop), because the re-init clears the record
                // before the initialisers run.
                if !self.first_pass && !self.vars.is_compiler_generated(*v_nr) {
                    in_place_var = Some(*v_nr);
                    // The whole variable is the place, so `ANY_FIELD`: every read of it reads
                    // what the re-init is about to clear.
                    self_read_root = Some((*v_nr, crate::use_analysis::ANY_FIELD));
                }
                self.data.set_referenced(td_nr, self.context, Value::Null);
                let tp = i32::from(self.data.def(td_nr).known_type());
                // A parameter is never the target of `=` (`@FR-F-ParamNoAssign`): here only a
                // local, or a compiler-generated argument, is rebound.
                if !self.vars.is_argument(*v_nr) {
                    // A non-arg local OWNS its store; the `Set(Null)` lets the
                    // allocator reuse-or-fresh it in place (pre-existing).  A
                    // compiler-generated arg (NRVO hidden return-buffer) keeps the
                    // bare in-place `OpDatabase` reuse — writing the caller's
                    // buffer IS its purpose.
                    list.push(v_set(*v_nr, Value::Null));
                }
                let alloc = self.cl("OpDatabase", &[Value::Var(*v_nr), Value::Int(tp)]);
                if !self.first_pass
                    && crate::keys::append_in_place_enabled()
                    && self.vars.is_argument(*v_nr)
                    && self.is_hidden_param(*v_nr)
                    && self.record_is_fully_written_by_a_literal(*v_nr)
                {
                    // @PLN157 § V-d — the promoted return buffer honours an OFFERED record
                    // the way Route R's literal does: `OpDatabase` clears the whole store it
                    // is handed, and a caller may now hand a vector ELEMENT's record (whose
                    // store is the vector's).  Both spellings of absent still allocate.
                    let is_null = self.cl("OpRefIsNull", &[Value::Var(*v_nr)]);
                    let has_rec = self.cl("OpConvBoolFromRef", &[Value::Var(*v_nr)]);
                    let offered = v_if(is_null, Value::Boolean(false), has_rec);
                    // loft#3076 — a later bind finds the value the earlier one left there.
                    let starts = self.vars.loop_depth() == 0
                        && self
                            .binding_starts
                            .iter()
                            .any(|(c, v, ended)| (*c, *v) == (self.context, *v_nr) && !ended);
                    if !starts && let Some(reset) = self.held_variant_reset(*v_nr, tp) {
                        list.push(v_if(offered.clone(), reset, Value::Null));
                    }
                    list.push(v_if(offered, Value::Null, alloc));
                } else {
                    list.push(alloc);
                }
            } else if (!type_matches
                || self.vars.rebind_must_mint(*v_nr)
                || viewed_before
                || viewed_later
                || (!self.vars.is_independent(*v_nr) && !self.vars.is_compiler_generated(*v_nr)))
                && !self.first_pass
            {
                // Two shapes route here:
                // - LHS variable already has an incompatible type (e.g. integer from a
                //   prior pass) — `!type_matches`.
                // - LHS variable is a user-declared local whose type was inferred
                //   as dependent on some other variable (e.g. `x` had `x = bs[i]` in a
                //   later statement, giving x type `Reference(T, [bs])`), so
                //   `is_independent` returns false even though `type_matches` is true
                //   for this struct-literal assignment.  That later statement is a
                //   LOOKAHEAD only pass 1 has: where pass 2 starts from clean lists
                //   (`@FR-O-Borrow-Final`), `viewed_in_pass_one` asks pass 1's.  Without this branch, the
                //   in-place `v_set(x, Null) + OpDatabase` init above was skipped,
                //   leaving only field-init calls that wrote into uninitialised storage
                //   — the subsequent codegen then asserted
                //   `Incorrect var x[N] versus M` when x's slot was read later.
                //
                // The `is_compiler_generated` guard excludes internal aliases like
                // `_elm_N` / `__ref_N` / `_vector_N` (created by parser helpers via
                // `Function::unique`) whose storage is already allocated by the
                // enclosing vector slot or struct field — they correctly receive
                // field-inits without v_set/OpDatabase, so routing them through
                // new_object would break the aliasing and create an orphan allocation.
                //
                // Falls through to new_object so the struct gets a fresh work ref and
                // the result is a proper Value::Block — not a Value::Insert — which can be
                // used safely as a method-call argument.
                new_object = true;
                self.data.set_referenced(td_nr, self.context, Value::Null);
                let ret = self.data.def(td_nr).returned();
                // This arm is PASS-2-ONLY (its own `!self.first_pass` guard) and it builds
                // a value bound to a NAMED LOCAL, which outlives the statement — so it
                // draws from the `__ref_p2_N` sequence rather than the shared one.  On the
                // shared counter its position shifted relative to pass 1 and it was handed
                // the name pass 1 left on the return buffer, so `v: E = EA { … }` built the
                // variant INTO the buffer the return re-mints, and the return copied from
                // the destroyed store: `null` (loft#848).  See `Vars::work_ref_p2`.
                let w = self.vars.work_refs_p2(ret, &mut self.lexer);
                let tp = i32::from(self.data.def(td_nr).known_type());
                list.push(v_set(w, Value::Null));
                list.push(self.cl("OpDatabase", &[Value::Var(w), Value::Int(tp)]));
                // @PLN87 P2.2 — `&`-param write-back (`o = Obj{..}` on a `&Obj`):
                // the new value `w` is TRANSFERRED to the caller through the
                // double-indirect `o` (codegen's RefVar-set lowering frees the
                // displaced caller store first), so the caller owns it and frees
                // it — `w` must NOT be freed here (skip_free), else the temp's
                // scope-exit free would orphan the caller's binding (a UAF) AND
                // leave the OLD caller store unfreed (the pre-P2.2 leak).
                // C18 step 4: a `&Rec` parameter's write copies the literal INTO the caller's
                // record (`param_written_into`), and `w` is this frame's to free.
                if matches!(self.vars.tp(*v_nr), Type::RefVar(_)) {
                    if !self.param_written_into(*v_nr) {
                        self.vars.set_skip_free(w);
                    }
                } else if !self.vars.is_compiler_generated(*v_nr) {
                    rebind_through = Some((*v_nr, w));
                }
                *code = Value::Var(w);
            }
        } else if !self.first_pass
            // The in-place road emits the place once per field write and once for a variant's
            // reset, so a place that runs code (`es[step(c)]`) is built apart and copied in:
            // `(E-Once)`, P5-D9 — the fields went to one element and the tag to the next.
            && (!self.is_field(code)
                || declined_place
                || !Self::reads_only_value(&self.data, code))
            && (!self.is_captured_dbref(code) || self.reads_a_pointer_field(code))
            && (declined_place || !self.builds_into_element(code, td_nr))
        {
            new_object = true;
            self.data.set_referenced(td_nr, self.context, Value::Null);
            let ret = self.data.def(td_nr).returned();
            // loft#1078 — the SECOND pass-2-only arm of this same function, and it kept the
            // shared counter after loft#848 moved its sibling above off it.  Same failure,
            // one arm over: `fn pick(c) -> S { w = S{a:7}; r = if c { S{a:9} } else { w }; r }`
            // mints nothing here on pass 1 (the view-return materialiser takes `__ref_1` and
            // `ref_return` renames it onto the return buffer), so on pass 2 this literal is
            // handed the name pass 1 left on that buffer — `return_buffer()` resolves the
            // buffer BY NAME, so the arm's record and the return destination became one
            // slot.  The return then re-mints it with `OpDatabase` before copying, and the
            // fresh arm answered `0` on BOTH backends while the borrow arm was correct.
            // A pass-2-only mint site draws from the pass-2 sequence — see
            // `Vars::work_ref_p2`.
            let w = if crate::keys::p2_object_workref_enabled() {
                self.vars.work_refs_p2(ret, &mut self.lexer)
            } else {
                self.vars.work_refs(ret, &mut self.lexer)
            };
            let tp = i32::from(self.data.def(td_nr).known_type());
            list.push(v_set(w, Value::Null));
            list.push(self.cl("OpDatabase", &[Value::Var(w), Value::Int(tp)]));
            *code = Value::Var(w);
        } else if !self.first_pass && in_place_var.is_none() {
            // A field, a captured collection or an admitted element: the literal is written
            // into the place it is assigned to (`@FR-R-InPlaceLiteral`).
            crate::rewrite_census::fired("R-InPlaceLiteral", 1);
            self.note_place_literal(td_nr, code);
            if self.data.def_type(td_nr) == DefType::EnumValue && !fresh_enum_field {
                variant_reset = self.variant_place_reset(td_nr, code);
            }
        }
        // @PLN93 (#511): a captured-collection append target (`h += K{…}` inside a closure,
        // where `code` is the `OpGetDbRef` of the closure-record field) is a DbRef lvalue like
        // a struct field — skip the fresh-`Object` allocation above so the field inits build a
        // `Value::Insert` targeting the captured DbRef.  `new_record` then allocates the element
        // INSIDE the shared store (`OpNewRecord`/`OpFinishRecord` against that DbRef) rather than
        // in a throwaway store that is immediately freed (the silent no-op this fixes).
        // `@FR-R-Demote` — a literal rebound into its own local `h` with `h` as the WHOLE value of
        // an out-of-line field, read nowhere else in the literal: the old record is moved into
        // that field inside `h`'s own store, and the literal's other fields are written into `h`'s
        // record, which keeps its number.  Pass 1 decides from the literal's field values; pass 2
        // replaces the prelude and the field parse leaves the field alone.
        if let Value::Var(v) = code
            && hint_is_the_whole_value
            && *v != u16::MAX
            && !self.vars.is_compiler_generated(*v)
        {
            sinks.demote_dest = Some(*v);
        }
        if !self.first_pass
            && crate::keys::demote_enabled()
            && let Some(h) = in_place_var
            && sinks.demote_dest == Some(h)
            && (!self.vars.is_argument(h) || self.is_hidden_param(h))
            && !self
                .demote_declined
                .contains(&(self.context, literal_pos.line, literal_pos.pos))
            && let Some(fname) = self
                .demote_literals
                .get(&(self.context, literal_pos.line, literal_pos.pos))
                .cloned()
            && let Some(prelude) = self.demote_prelude(td_nr, h, &fname, &list)
        {
            list = prelude;
            sinks.demote_field = Some(fname);
            crate::rewrite_census::fired("R-Demote", 1);
        }
        let mut found_fields = HashSet::new();
        // #437 — everything pushed so far is the record-creation prelude
        // (`Set(x, Null)` + `OpDatabase`).  Vector-field headers are zeroed as one
        // block right after it, before any field value; see the note in
        // `parse_object_field`.
        let prelude_len = list.len();
        // loft#924 — a LINKED COLLECTION GROUP's headers are zeroed as one block
        // here, whether or not the literal names the field, because every member
        // shares one record set: `OpFinishRecord` through the field the author
        // wrote indexes the record into the siblings too, so a sibling primed
        // afterwards drops the spine it was just handed.  Doing it per field made
        // the literal's field ORDER decide which member could find the records.
        let mut group_headers = Vec::new();
        if !self.first_pass {
            sinks.group_primed = self.linked_group_offsets(td_nr);
            let mut offsets: Vec<u16> = sinks.group_primed.iter().copied().collect();
            // A `HashSet` iterates in an unspecified order and these ops land in
            // the emitted stream, so sort them: identical source must compile to
            // identical bytecode.
            offsets.sort_unstable();
            for off in offsets {
                group_headers.push(self.cl(
                    "OpSetInt4",
                    &[code.clone(), Value::Int(i32::from(off)), Value::Int(0)],
                ));
            }
        }
        loop {
            if self.lexer.peek_token("}") {
                break;
            }
            // `@FR-B-Copy` — `S { f: e, ..base }` is an UPDATE: a copy of `base` with the named
            // fields written over it, `d = base; d.f = e;` in one expression (loft-lang/plans#202
            // P2).  The fields read so far were built as a fresh record's; the literal is parsed
            // again as the two statements it stands for, through the roads a retry takes.
            if self.lexer.peek_token("..") {
                self.update_literals
                    .insert((self.context, literal_pos.line, literal_pos.pos));
                self.lexer.revert(link);
                self.abandon_work_refs(work, work_p2);
                self.update_place = update_place;
                return self.parse_object_update(td_nr, code, update_dest, &literal_pos);
            }
            if !self.parse_object_field(
                td_nr,
                code,
                &mut list,
                &mut found_fields,
                self_read_root,
                &mut sinks,
            ) {
                self.lexer.revert(link);
                self.abandon_work_refs(work, work_p2);
                return Type::Unknown(0);
            }
            if !self.lexer.has_token(",") {
                break;
            }
        }
        self.lexer.token("}");
        // `@FR-R-Demote` — pass 1 records the one candidate field; a collection field's value is
        // not lowered yet there, so whether the literal reads its destination elsewhere is asked
        // on pass 2, where the in-place receiver is told apart from a read.  A read found then
        // undoes the move: the literal is parsed again with the rewrite declined.
        let demote_key = (self.context, literal_pos.line, literal_pos.pos);
        if self.first_pass && sinks.demote_candidates.len() == 1 {
            let fname = sinks.demote_candidates.remove(0);
            self.demote_literals.insert(demote_key, fname);
        }
        if !self.first_pass
            && sinks.demote_field.is_some()
            && (sinks.demote_other > 0 || sinks.demote_candidates.len() != 1)
        {
            self.demote_declined.insert(demote_key);
            self.lexer.revert(link);
            self.abandon_work_refs(work, work_p2);
            self.reread_literal(demote_key, lambdas_named);
            return self.parse_object(td_nr, code);
        }
        // Was the destination hint the right call?  Only now can it be asked: the hint is valid
        // for `m = S { … }`, where the literal IS the whole right-hand side, and a POSTFIX turns
        // it into a sub-expression — `m = S { … }.f(…)` built the receiver into the variable that
        // also receives the call's RESULT, so the return buffer overwrote the receiver's store
        // and the frame freed a reference that no longer described it (loft#1304).
        //
        // A single-token `peek_token` is transparent — it takes `&self` and reads the already
        // lexed token.  Walking PAST the body to ask the same question before the fact is not:
        // `Lexer::revert` restores `position` by replaying, but its closing `cont()` resets
        // `prev_end` from wherever the walk stopped, and three parse-error baselines moved a
        // column even with the answer discarded.
        //
        // So the answer arrives too late to have built differently, and the literal is parsed
        // AGAIN with the hint declined — through the same abandon path the field loop below
        // uses, which already reverts the lexer and returns the work-refs.  Declining outright
        // instead of retrying was measured and costs the `&`-link reshape refusal, which is
        // derived from the in-place construction.
        if let Some(v_nr) = in_place_var
            && !self.inplace_hint_declined
            && (sinks.build_apart
                || !(self.lexer.peek_token(";")
                    || self.lexer.peek_token("}")
                    || self.lexer.peek_token(",")
                    || self.lexer.peek_token(")")))
        {
            if self.state_trace_on() {
                self.state_route(&if sinks.build_apart {
                    format!(
                        "literal_into_place=apart(build_apart:{})",
                        sinks.apart_reason
                    )
                } else {
                    "literal_into_place=apart(postfix)".to_string()
                });
            }
            self.lexer.revert(link);
            self.abandon_work_refs(work, work_p2);
            self.reread_literal(demote_key, lambdas_named);
            *code = Value::Var(v_nr);
            let outer = std::mem::replace(&mut self.inplace_hint_declined, true);
            let tp = self.parse_object(td_nr, code);
            self.inplace_hint_declined = outer;
            return tp;
        }
        // `@FR-R-InPlaceLiteral` — a collection field built in place read the place it is written into, and
        // the in-place road zeroes that place's collection headers before any field value runs:
        // parse the literal again, built apart, so the assignment copies it in as `o.f = r`
        // copies a record — the element clause's decline, asked per literal.
        if sinks.decline_place
            && let Some(hint) = place_hint.take()
        {
            if self.state_trace_on() {
                self.state_route(&format!(
                    "literal_into_place=apart(decline_place:{})",
                    sinks.decline_reason
                ));
            }
            self.lexer.revert(link);
            self.abandon_work_refs(work, work_p2);
            self.reread_literal(demote_key, lambdas_named);
            *code = hint;
            self.inplace_place_declined = true;
            return self.parse_object(td_nr, code);
        }
        // @PLN91 — the literal stays in its destination: a projection place, or the whole local.
        if self.state_trace_on()
            && (place_hint.is_some() || (in_place_var.is_some() && !self.inplace_hint_declined))
        {
            let at = if place_hint.is_some() {
                "place"
            } else {
                "local"
            };
            let notes = if sinks.place_notes.is_empty() {
                String::new()
            } else {
                format!(";{}", sinks.place_notes.join(","))
            };
            self.state_route(&format!("literal_into_place=in_place({at}{notes})"));
        }
        // #437 splice: every vector-field header zeroed as one block, directly
        // after the prelude and before the first field's value.  loft#924's group
        // headers lead it — same position, same reason, and a member of a group is
        // primed only here.
        group_headers.append(&mut sinks.vector_headers);
        variant_reset.append(&mut group_headers);
        let group_headers = variant_reset;
        for (i, header) in group_headers.into_iter().enumerate() {
            list.insert(prelude_len + i, header);
        }
        // #330 splice: run the hoisted self-reading field values BEFORE the
        // in-place `Set(x, Null) + OpDatabase(x)` prelude clears the record.
        if !sinks.hoists.is_empty() {
            sinks.hoists.append(&mut list);
            list = std::mem::take(&mut sinks.hoists);
        }
        if !self.first_pass {
            self.warn_omitted_fields(td_nr, &found_fields, &literal_pos);
            self.advise_linked_group_fill(td_nr, &sinks.filled_collections, &literal_pos);
            let primed = std::mem::take(&mut sinks.group_primed);
            self.object_init(&mut list, td_nr, 0, code, &found_fields, &primed);
            let fills = std::mem::take(&mut sinks.group_fills);
            self.group_fills_owed(&mut list, code, td_nr, &fills, &sinks.filled_collections);
            // emit all field constraint checks after construction completes.
            let assert_dnr = self.data.def_nr("n_assert");
            for a_nr in 0..self.data.def(td_nr).attributes().len() {
                let check = self.field_check(td_nr, a_nr);
                if check != Value::Null {
                    let bound = Self::replace_record_ref(check, code);
                    let nm = self.data.attr_name(td_nr, a_nr);
                    let msg = match &self.field_check_message(td_nr, a_nr) {
                        Value::Text(s) => Value::Text(s.clone()),
                        _ => Value::Text(format!(
                            "field constraint failed on {}.{nm}",
                            self.data.def(td_nr).name()
                        )),
                    };
                    let pos = self.lexer.pos();
                    list.push(Value::Call(
                        assert_dnr,
                        vec![
                            bound,
                            msg,
                            self.site_file(pos.file.as_str()),
                            Value::Int(pos.line as i32),
                        ],
                    ));
                }
            }
        }
        // `@FR-O-Detach` — a literal rebinding `x` through its construction temporary `w`
        // re-inits `w` in place (`OpDatabase`'s reuse arm), which is the release of what `w`
        // held.  Once the statement has run, `x` names that record — on the next turn of a
        // loop it is the value `x` HOLDS — and an initialiser reading `x`, or a view of it,
        // must read it intact (`(B-Scope)`: a rebind of a live binding reads the value it
        // holds; loft#2667, `x = tests[2]!; while … { x = Pair { c: …, t: x } }`).  So the
        // detach is DEFERRED past the reads: `w` lets go of its record without releasing it,
        // builds into a fresh one, and the record it let go of is released once every
        // initialiser has run —
        // by store identity, so a `w` that held nothing, or whose record no turn has
        // displaced, releases nothing.  Every field kind alike: a scalar, a text, an
        // embedded or out-of-line record and a collection built in its field all read the
        // old record intact.  A literal that does not read `x` keeps the in-place reuse,
        // whose record nothing reads; so does one whose binding the innermost loop around it
        // made — every pass binds it afresh before the literal — and one outside every loop,
        // where the statement runs once per frame and `w` holds nothing yet.
        // `LOFT_NO_REBIND_DETACH=1` emits the in-place re-init again (the falsifier of the
        // guard and of the store records' re-mint clause).
        if !self.first_pass
            && new_object
            && self.vars.loop_depth() > 0
            && rebind_through.is_some_and(|(dest, _)| !self.vars.created_in_current_loop(dest))
            && !crate::env_once!(std::env::var_os("LOFT_NO_REBIND_DETACH").is_some())
            && let Some((dest, w)) = rebind_through
            && matches!(code, Value::Var(c) if *c == w)
            && list
                .iter()
                .any(|op| self.reads_place(op, dest, crate::use_analysis::ANY_FIELD))
        {
            let held = self
                .vars
                .work_refs_p2(&self.vars.tp(w).clone(), &mut self.lexer);
            self.vars.set_skip_free(held);
            self.vars.mark_inline_ref(held);
            let alias = self.cl("OpRefAlias", &[Value::Var(w)]);
            let let_go = self.cl("OpInitRefSentinel", &[Value::Var(w)]);
            list.insert(0, v_set(held, alias));
            list.insert(1, let_go);
            list.push(self.cl("OpFreeRefIfDistinct", &[Value::Var(held), Value::Var(w)]));
        }
        if new_object && let Value::Var(v) = code {
            list.push(Value::Var(*v));
            *code = v_block(
                list,
                Type::Reference(td_nr, crate::data::Deps::frame1(*v)),
                "Object",
            );
            Type::Reference(td_nr, crate::data::Deps::none())
        } else {
            // `@FR-O-Borrow-Final` — pass 1 has no place for a literal that is an answer: it
            // ends in no value, or its last field's value would be read as the answer.
            if self.first_pass && *code == Value::Null && crate::keys::late_borrows() {
                list.push(Value::Null);
            }
            *code = Value::Insert(list);
            Type::Rewritten(Box::new(Type::Reference(td_nr, crate::data::Deps::none())))
        }
    }

    /// `E {` followed by `..` (or a `field:`): the whole-value copy of a struct-enum (`@FR-B-Copy`,
    /// loft#2728).  Looked ahead so an `E {` that is not one — a block after a type name —
    /// parses as it did.
    fn is_whole_enum_copy(&mut self, d_nr: u32) -> bool {
        if self.data.def_type(d_nr) != DefType::Enum
            || !matches!(
                self.data.def(d_nr).returned().base(),
                Type::Enum(_, true, _)
            )
            || !self.lexer.peek_token("{")
        {
            return false;
        }
        // `E { ..base }`, or `E { f: …` — a field named where the copy names none, which the
        // update refuses with its cure.
        let link = self.lexer.link();
        self.lexer.cont();
        let copy = self.lexer.peek_token("..")
            || (self.lexer.has_identifier().is_some() && self.lexer.peek_token(":"));
        self.lexer.revert(link);
        copy
    }

    /// `@FR-B-Copy` — `S { f₁: e₁, …, ..base }`, the record UPDATE (loft-lang/plans#202 P2):
    /// the value is a COPY of `base` with the named fields written over it, and it lowers to
    /// the two statements it stands for — `dest = base;` then `dest.fᵢ = eᵢ;` for each named
    /// field, in order — through the assignment path those statements take, so a `text` or
    /// collection field releases what the copy brought (`OpSetTextReplace`, `OpClearVector`),
    /// a `const` field is refused, and the IR is the two statements' own.  `dest` is the
    /// variable the literal is bound to when it is the whole right-hand side (the update then
    /// IS the assignment: `Value::Insert`, `Type::Rewritten`), else a work reference the
    /// value is answered from.  `..base` is the last entry; the base is a `S`, not absent.
    /// A VARIANT literal updates the same way when the base's static type IS that variant
    /// (loft-lang/plans#202 P2b): the copy carries the tag, so no runtime check is made or
    /// wanted — a base typed as the ENUM is refused, naming the checked cast
    /// (`..(n as V)` inside `if n is V`) that names the variant statically.  A whole
    /// struct-enum `E { ..base }` is this road with no named fields (loft#2728).
    /// `@FR-B-Copy` — may evaluating `value` run a function value: call one, through a local or
    /// a field (`g()`, `h.f()`), or hand one on (`call(g)`)?  A function value writes what it
    /// captured, and `find_written_vars` reads only the `&` parameters of a call through one,
    /// so such a value may write a record no walk of it names
    /// (`g = fn() { u.name = "elf"; 1 }; u = U { hp: call(g), ..u }`).  A variable whose type
    /// pass 1 does not know yet answers no there; pass 2 asks again.
    fn runs_a_function_value(&self, value: &Value) -> bool {
        value.any_node(&mut |n| match n {
            Value::CallRef(..) | Value::FnRef(..) | Value::FnRefDnr(_) => true,
            Value::Var(v) => {
                *v < self.vars.count() && matches!(self.vars.tp(*v).base(), Type::Function(..))
            }
            _ => false,
        })
    }

    /// `@FR-B-Copy` — must a staged update keep the copy after all?  Yes where evaluating a value
    /// may WRITE one of `roots` (the destination, or every variable a place names) or a
    /// variable viewing its store: the copy reads the base before any
    /// value runs.  A value read from the base needs nothing here — its temporary is an
    /// author's bind (`Function::author_binds`), so where a field write would change what it
    /// views (an exchange of two children) the copy rule copies it, as it copies `s = u.j`.
    /// Each stage is walked whole, the bind of its temporary included: the temporaries
    /// (`temps`) are not watched, so their own writes answer nothing.  `find_written_vars`
    /// follows a call into its callee's writes of the parameter it is handed; a function value,
    /// called or handed on, counts as a write, since what it captured is out of that walk's
    /// sight: a copy is never wrong, only slower.
    fn stages_need_the_copy(&self, stages: &[Value], temps: &[u16], roots: &[u16]) -> bool {
        // A temporary bound to a read of the base views its store, so it is one of the base's
        // viewers; its own bind is no write of the base.
        let mut watched: Vec<u16> = roots.to_vec();
        for root in roots {
            watched.extend(
                self.vars
                    .store_viewers(*root)
                    .into_iter()
                    .filter(|v| !temps.contains(v)),
            );
        }
        let mut written = crate::fxhash::FxHashSet::default();
        let mut cache = crate::fxhash::FxHashMap::default();
        for stage in stages {
            if self.runs_a_function_value(stage) {
                return true;
            }
            crate::parser::find_written_vars(
                stage,
                &self.data,
                &self.vars,
                &mut written,
                &mut cache,
            );
        }
        watched.iter().any(|w| written.contains(w))
    }

    /// Is the literal at the lexer's `{` one pass 1 recorded as an update (`S { …, ..base }`)?
    /// Keyed as `parse_object_inner` keys it, by the position after the brace; looked at, not
    /// consumed.  Pass 1 answers no: it has not met the `..` yet.
    fn literal_is_update(&mut self) -> bool {
        // Answered without a link where it can be: a link records a token, and most literals
        // are no update.
        if self.first_pass || self.update_literals.is_empty() || !self.lexer.peek_token("{") {
            return false;
        }
        let link = self.lexer.link();
        let is_update = self.lexer.has_token("{") && {
            let pos = *self.lexer.pos();
            self.update_literals
                .contains(&(self.context, pos.line, pos.pos))
        };
        self.lexer.revert(link);
        is_update
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one road: the destination, the named fields as assignments, the base and its four refusals, the bind"
    )]
    fn parse_object_update(
        &mut self,
        td_nr: u32,
        code: &mut Value,
        dest: Option<u16>,
        literal_pos: &crate::lexer::Position,
    ) -> Type {
        // This parse stages its named fields (`update_staged_next`, set by the retry
        // below); taken at once, so an update nested in a field value parses as its own.
        let staged = std::mem::take(&mut self.update_staged_next);
        // The place this update is assigned to, if any (`update_place`): staged, its named
        // fields are written into it.
        let place = std::mem::take(&mut self.update_place);
        let place_root = place
            .as_ref()
            .and_then(|p| crate::use_analysis::projection_root_field_place(&self.data, p))
            .map(|p| p.0);
        let place_mode = staged && place_root.is_some();
        let link = self.lexer.link();
        // `@FR-N-Guard` — the facts where the literal starts: its base is reduced there, and a
        // parse begun again from `link` starts from them, not from what the first try wrote.
        let facts_at_open = self.facts_snapshot();
        let ahead = (self.context, literal_pos.line, literal_pos.pos);
        if !self.first_pass {
            self.apply_writes_ahead(ahead);
        }
        let work = self.vars.work_ref();
        let work_p2 = self.vars.work_ref_p2();
        self.lexer.token("{");
        let name = self.data.def(td_nr).name().to_string();
        let variant = self.data.def_type(td_nr) == DefType::EnumValue;
        // `E { ..base }`: a copy of a whole struct-enum, which names no fields — which variant
        // the base holds is a runtime fact, and the copy carries its tag (loft#2728).
        let whole_enum = self.data.def_type(td_nr) == DefType::Enum
            && matches!(
                self.data.def(td_nr).returned().base(),
                Type::Enum(_, true, _)
            );
        if !variant && !whole_enum && self.data.def_type(td_nr) != DefType::Struct {
            if !self.first_pass {
                self.lexer.pos_diagnostic(
                    Level::Error,
                    literal_pos,
                    &format!(
                        "`..base` completes a struct or variant literal, and `{name}` is neither"
                    ),
                );
            }
            self.skip_object_body();
            *code = Value::Null;
            return Type::Never;
        }
        // A variant's `returned()` is its ENUM; the update's value is the variant itself, as
        // the literal's is — the base must be one and the result is one.
        let ret = if variant {
            Type::Reference(td_nr, crate::data::Deps::none())
        } else {
            self.data.def(td_nr).returned().clone()
        };
        self.data.set_referenced(td_nr, self.context, Value::Null);
        // In place mode the destination is the place's root variable, and the fields are
        // written through the place itself (`receiver`).
        let (dest, fresh) = match (dest, place_root) {
            (Some(v), _) => (v, false),
            (None, Some(root)) if place_mode => (root, false),
            (None, _) => (self.vars.work_refs_p2(&ret, &mut self.lexer), true),
        };
        let receiver = match &place {
            Some(p) if place_mode => p.clone(),
            _ => Value::Var(dest),
        };
        // A whole-enum copy types its destination as the enum in both passes: a pass-1 bind
        // from a variant base would type it as the variant.
        if !place_mode && (!self.first_pass || whole_enum) && self.vars.tp(dest).is_unknown() {
            self.change_var_type(dest, &ret);
        }
        let parent_tp = Type::Reference(td_nr, crate::data::Deps::none()).depending(dest);
        // The named fields, each as the assignment `dest.f = e`; staged, each value bound first.
        let mut writes: Vec<Value> = Vec::new();
        let mut staged_values: Vec<Value> = Vec::new();
        let mut stage_temps: Vec<u16> = Vec::new();
        let mut reads_dest = false;
        let mut named: HashSet<String> = HashSet::new();
        loop {
            if self.lexer.peek_token("..") {
                break;
            }
            if whole_enum {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`{name} {{ ..base }}` copies a whole `{name}` and names no fields — to \
                         change a field, name the variant: `V {{ f: e, ..(base as V) }}` inside \
                         `if base is V`"
                    );
                }
                self.skip_object_body();
                *code = Value::Null;
                return Type::Never;
            }
            let field_link = self.lexer.link();
            let field_pos = self.lexer.peek().position;
            let (field, is_ident) = if let Some(id) = self.lexer.has_identifier() {
                (id, true)
            } else if let Some(s) = self.lexer.has_cstring() {
                (s, false)
            } else {
                if !self.first_pass {
                    diagnostic!(self.lexer, Level::Error, "Expect a field name or `..base`");
                }
                self.skip_object_body();
                *code = Value::Null;
                return Type::Never;
            };
            let shorthand = if self.lexer.has_token(":") {
                false
            } else if is_ident && (self.lexer.peek_token(",") || self.lexer.peek_token("}")) {
                true
            } else {
                self.lexer.token(":");
                false
            };
            self.refuse_field_given_twice(!named.insert(field.clone()), &field, &field_pos);
            let nr = self.data.attr(td_nr, &field);
            if nr == usize::MAX {
                if !self.first_pass {
                    if let Some(s) = self.suggest_field_name(td_nr, &field) {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Unknown field {name}.{field} — did you mean '{s}'?"
                        );
                    } else {
                        diagnostic!(self.lexer, Level::Error, "Unknown field {name}.{field}");
                    }
                }
                if !shorthand {
                    let mut discard = Value::Null;
                    self.expression(&mut discard);
                }
            } else if !self.data.def(td_nr).attributes()[nr].mutable {
                // `@FR-B-Copy` — an update is `d = base; d.f = e;`, so a key field named in it
                // is a key write; its cure is not the bare write's "create a record" (the
                // update IS one) but the literal that names every field.
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "an update keeps its base's key field {name}.{field} — to place a \
                         record under another key, name every field: `{name} {{ {field}: …, … }}`"
                    );
                }
                // The value is still read (a shorthand reads the local of the field's name).
                if shorthand {
                    self.lexer.revert(field_link);
                }
                let mut discard = Value::Null;
                self.expression(&mut discard);
            } else {
                if shorthand {
                    self.lexer.revert(field_link);
                }
                // The write `d.f = e` the update stands for (`@FR-F-Visible`).
                self.check_visibility("field", td_nr, nr);
                let f_type = self.data.attr_type(td_nr, nr);
                let to = self.get_field(td_nr, nr, receiver.clone());
                let mut target = to.clone();
                // A value that names the destination reads what it HELD (the field values are
                // computed before the update stores, `(E-Asgn)`), but in place the bind and
                // the earlier writes have already replaced it: watch for it, as a rebuilt
                // literal's collection member does (`Parser::rebuild_watch`).
                let outer_watch = (!fresh && !staged).then(|| self.arm_rebuild_watch(dest));
                if staged {
                    // Staged: the value is bound first, `s = e` — a bind copies (`(B-Copy)`),
                    // so it holds what the base held — and the field is written from it once
                    // every value is bound.  Named for its site, so pass 2 may stage a literal
                    // pass 1 did not (`Function::site_temp`).
                    let site = {
                        let p = self.lexer.peek_pos();
                        (p.line, p.pos)
                    };
                    let tmp = self.vars.site_temp(
                        ("upd_stage", "upd_stage_late"),
                        site,
                        self.first_pass,
                        &f_type,
                        &mut self.lexer,
                    );
                    self.vars.defined(tmp);
                    self.vars.author_binds.insert(tmp);
                    stage_temps.push(tmp);
                    let mut stage = Value::Var(tmp);
                    self.parse_assign_op(
                        &mut stage,
                        "=",
                        &f_type,
                        &Value::Var(tmp),
                        Type::Null,
                        tmp,
                        false,
                    );
                    staged_values.push(stage);
                    self.preset_rhs = Some((Value::Var(tmp), self.vars.tp(tmp).clone()));
                }
                self.parse_assign_op(
                    &mut target,
                    "=",
                    &f_type,
                    &to,
                    parent_tp.clone(),
                    u16::MAX,
                    false,
                );
                self.preset_rhs = None;
                // A value that runs a function value may write the base without naming it
                // (`hp: call(g)`, `g` writing its captured `u`): it is staged, and the stage
                // keeps the copy (`Parser::stages_need_the_copy`).
                reads_dest |= !fresh && !staged && self.runs_a_function_value(&target);
                if let Some((w, hit)) = outer_watch {
                    reads_dest |= self.rebuild_watch_hit;
                    self.rebuild_watch = w;
                    self.rebuild_watch_hit = hit;
                }
                writes.push(target);
            }
            if !self.lexer.has_token(",") {
                break;
            }
        }
        // The base, last.
        if !self.lexer.has_token("..") {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`..base` is the last entry of the literal — write the named fields before it"
                );
            }
            self.skip_object_body();
            *code = Value::Null;
            return Type::Never;
        }
        if self.base_absent() {
            *code = Value::Null;
            return Type::Never;
        }
        let base_pos = *self.lexer.peek_pos();
        let mut base = Value::Null;
        // `(E-Record)` — the base is reduced before the field values written ahead of it.
        let base_tp = self.parse_as_at(&facts_at_open, ahead, |p| p.expression(&mut base));
        self.lexer.has_token(",");
        if !self.lexer.peek_token("}") {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`..base` is the last entry of the literal — write the named fields before it"
                );
            }
            self.skip_object_body();
            *code = Value::Null;
            return Type::Never;
        }
        self.lexer.token("}");
        // Both passes judge the base; pass 2 says so.  A pass-1 bind of a base of another type
        // would type `dest` as that type, and pass 2 then reported the mismatch in the
        // assignment's words instead of these.  The bind would report the same mismatch
        // again, in its own words, so a refused base ends the literal.
        let Some(base_tp) = self.judge_update_base(td_nr, base_tp, &base_pos) else {
            *code = Value::Null;
            return Type::Never;
        };
        let through_link =
            !crate::env_once!(std::env::var_os("LOFT_NO_UPDATE_THROUGH_LINK").is_some());
        // A postfix on the literal (`m = S { … }.f(…)`) makes it a sub-expression, which the
        // user's variable is not the destination of (loft#1304): built again as a temporary.
        // So is an update whose field value reads the destination (`p = P { x: p.y, y: p.x,
        // ..p }`): each value reads what `p` held, never the half-written copy (`@FR-B-Copy`),
        // so the copy is built apart and then bound.
        let ends_here = self.lexer.peek_token(";")
            || self.lexer.peek_token("}")
            || self.lexer.peek_token(",")
            || self.lexer.peek_token(")");
        // `@FR-B-Copy`, `(E-Asgn)` — an update assigned to a place whose base is that same
        // place (`v[i] = U { hp: v[i].hp + 1, ..v[i] }`, `h.u = U { …, ..h.u }`) is written into
        // it, each value bound first, as a local's self-update is: the fields not named are the
        // place's already.  Built apart, it copied the place out and the result back.  The
        // place must be spelled with reads only (`fit::same_place`: locals, constants,
        // `OpGet…`), so writing through it again names the same record.
        if fresh
            && !staged
            && ends_here
            && let Some(p) = place.as_ref()
            && place_root.is_some()
            && crate::parser::fit::same_place(&self.data, &base, p)
            && !crate::env_once!(std::env::var_os("LOFT_NO_UPDATE_STAGE").is_some())
        {
            self.lexer.revert(link);
            self.restore_facts(facts_at_open.clone());
            self.abandon_work_refs(work, work_p2);
            self.update_staged_next = true;
            self.update_place = place;
            return self.parse_object_update(td_nr, code, None, literal_pos);
        }
        if place_mode {
            // Every variable the place names — the container, an index — must stay as it is
            // while the values run, or the writes would land elsewhere.
            let mut roots = Vec::new();
            if let Some(p) = place.as_ref() {
                p.walk(&mut |n| {
                    if let Value::Var(v) = n
                        && !roots.contains(v)
                    {
                        roots.push(*v);
                    }
                });
            }
            if !crate::parser::fit::same_place(&self.data, &base, &receiver)
                || self.stages_need_the_copy(&staged_values, &stage_temps, &roots)
            {
                self.lexer.revert(link);
                self.restore_facts(facts_at_open.clone());
                self.abandon_work_refs(work, work_p2);
                return self.parse_object_update(td_nr, code, None, literal_pos);
            }
            staged_values.append(&mut writes);
            *code = Value::Insert(staged_values);
            return Type::Rewritten(Box::new(Type::Reference(td_nr, crate::data::Deps::none())));
        }
        // A `&` PARAMETER writes its caller's record, and that write is a WHOLE write: built
        // apart, the bind copies into the place (`@FR-B-Ref-Write`, @C185), the spelling the
        // `slow-reference-parameter` advice and a forwarder's caller read as one.  Written
        // over in place, the update left only its field writes, and the advice said to drop
        // the `&` that makes it reach the caller (@PLN236 P4-G1).  Bound in place from another
        // record (`u = U { hp: 4, ..w }`), the bind took the literal's own type and so
        // re-pointed the parameter at `w` where `u = w` copies into the caller's record: `w`
        // took the named fields and its store was freed twice (P4-D6).
        let into_caller = through_link
            && self.vars.is_argument(dest)
            && matches!(self.vars.tp(dest).base(), Type::RefVar(_))
            && !self.is_hidden_param(dest);
        // `@FR-B-Copy`, `(E-Asgn)` — an update of a local from itself whose named fields read it
        // (`u = U { hp: u.hp + 1, ..u }`) is written in place when each value is bound first:
        // the fields not named are the base's already, and every value reads what the base
        // held.  Built apart instead, it paid a copy in and a copy back.  A value that may WRITE
        // the base (`hp: bump(u)`, a call handed it, a closure call) keeps the copy, which reads
        // the base before any value runs (`Parser::stages_need_the_copy`).
        // `LOFT_NO_UPDATE_STAGE=1` builds every such update apart.
        let self_update = matches!(base.unspan(), Value::Var(v) if *v == dest);
        if !fresh
            && !staged
            && reads_dest
            && ends_here
            && !into_caller
            && self_update
            && !crate::env_once!(std::env::var_os("LOFT_NO_UPDATE_STAGE").is_some())
        {
            self.lexer.revert(link);
            self.restore_facts(facts_at_open.clone());
            self.abandon_work_refs(work, work_p2);
            self.update_staged_next = true;
            return self.parse_object_update(td_nr, code, Some(dest), literal_pos);
        }
        if staged
            && !self.first_pass
            && self.stages_need_the_copy(&staged_values, &stage_temps, &[dest])
        {
            self.lexer.revert(link);
            self.restore_facts(facts_at_open.clone());
            self.abandon_work_refs(work, work_p2);
            return self.parse_object_update(td_nr, code, None, literal_pos);
        }
        if !fresh && (!ends_here || reads_dest || into_caller) {
            self.lexer.revert(link);
            self.restore_facts(facts_at_open.clone());
            self.abandon_work_refs(work, work_p2);
            return self.parse_object_update(td_nr, code, None, literal_pos);
        }
        // The bind `dest = base`, first — the copy the named fields are written over.  A base
        // that IS the destination (`d = S { f: e, ..d }`) binds nothing, as `d = d;` emits
        // nothing: the named fields are written over the record `d` already holds.
        let mut ops = Vec::new();
        // The copy OWNS (`(B-Copy)`), whatever shape the base has.  A bare variable binds
        // directly: a plain bind of a whole value copies.  A base that is a VIEW of some
        // place — a projection, a checked cast of one, a value branch over them; its type
        // carries the deps of the place it reads — is first bound to a work reference that
        // KEEPS those deps (a view, which the scope pass never frees), and the destination is
        // then bound from that variable: the bare-variable copy again.  Bound from the view
        // directly, the destination was typed as an owner over a value only some shapes of
        // which the bind lowering copies (a field read, an element read): a value branch or
        // a cast of a projection stayed the place itself, so the named fields wrote through
        // to the base and the scope's free of the "copy" freed the base's record.
        // A temporary copies a view base explicitly below, straight from the place it reads.
        let view_base = !matches!(base.unspan(), Value::Var(_)) && !base_tp.depend().is_empty();
        let (base, base_tp) = if !fresh && view_base {
            // A plain `Set`, not an assignment: the assignment path may itself copy a value
            // branch, and this local is to hold the place, not a record of its own.
            let view = self.vars.work_refs_p2(&base_tp, &mut self.lexer);
            self.vars.defined(view);
            // A projection (a field or element read) is the base's place on every backend,
            // so this local owes it no scope-exit free: one released the base's own store,
            // inside a loop every iteration (loft#2370).  A checked cast or a value branch
            // may answer a record of its own, which this local then owns and frees.  Pass
            // 2 only: the pass-2 sequence re-mints these names, and a pass-1 mark landed
            // on whichever temporary pass 2 gave the name to.
            let projection = matches!(base.unspan(), Value::Call(pd, _)
                    if matches!(self.data.def(*pd).name(),
                        "OpGetField" | "OpGetVector" | "OpVectorRef" | "OpGetDbRef"));
            if projection && !self.first_pass {
                self.vars.set_skip_free(view);
            }
            ops.push(v_set(view, base));
            (Value::Var(view), base_tp)
        } else {
            (base, base_tp)
        };
        // …and so is a WHOLE-variable base (`Unit { hp: …, ..u }`): a temporary named onto the
        // return buffer (`ref_return`) turned the bind into `__retbuf = u`, a reassignment of
        // the caller's buffer — freed unguarded, or, without the free, `u` itself, written
        // through.  `LOFT_NO_UPDATE_TEMP_COPY=1` copies only a view base this way.
        if fresh
            && (view_base
                || !crate::env_once!(std::env::var_os("LOFT_NO_UPDATE_TEMP_COPY").is_some()))
        {
            // A temporary is a work reference, and an assignment between two of those is a
            // plain `Set`: bound through the assignment path, the "copy" of a view base was
            // the base's own record, so the named fields wrote through to the base
            // (loft#2370).  The temporary is given a store of its own and the base copied
            // into it, as an escaping projection is materialised (`ParserMaterialise`).
            let kt = self.data.def(td_nr).known_type();
            ops.push(v_set(dest, Value::Null));
            ops.push(self.cl("OpDatabase", &[Value::Var(dest), Value::Int(i32::from(kt))]));
            ops.push(self.copy_ref(&Value::Var(dest), &base, &ret));
            if !self.first_pass {
                crate::copy_manifest::record(
                    &self.data,
                    self.context,
                    dest,
                    kt,
                    crate::copy_manifest::Origin::ParserMaterialise,
                );
            }
        } else if !matches!(base.unspan(), Value::Var(v) if *v == dest) {
            // The statement that holds this update records the write of `dest` (its own
            // `Set`); the bind inside it is that same write, not one before it, so the
            // dead-store lint's record of it is undone — left standing, the statement's
            // write read as overwriting it.
            let writes_before = self.vars.save_and_clear_write_state();
            // …and the bind's target was never parsed as an expression, so it has no counted
            // mention for the assignment path to take back: left as it does, the take-back
            // removed a REAL read of the destination before the statement (`w = U { … };
            // assert(w.hp …); w = U { hp: 5, ..u }` reported the first write dead).
            let mentions_before = self.vars.save_mentions(dest);
            // The statement reports a dead earlier write once; the bind asked the same
            // question first and reported it twice.  Nothing else is written inside the bind
            // (its value is already parsed), and the state is put back below.
            if !fresh {
                self.vars.clear_write_state();
            }
            let mut bind = Value::Var(dest);
            // The copy OWNS (`(B-Copy)`): the base's type as read carries the borrow of the
            // place it was read from, and a destination typed from that is a view the scope
            // pass never frees — a temporary built this way leaked its record.
            self.preset_rhs = Some((base, base_tp.without_deps()));
            // The bind is into the destination's OWN type: a variant update bound to a
            // destination declared as the enum (`m: Node = Bin { …, ..n }`) is the `(C-Var)`
            // widening `m = n` is, and the named fields are then written with the variant's
            // layout, which the copy made the destination hold.
            let bind_tp = match self.vars.tp(dest).base() {
                Type::Enum(..) if variant => self.vars.tp(dest).clone(),
                _ => ret.clone(),
            };
            self.parse_assign_op(
                &mut bind,
                "=",
                &bind_tp,
                &Value::Var(dest),
                Type::Null,
                dest,
                false,
            );
            self.preset_rhs = None;
            if !fresh {
                self.vars.restore_write_state(&writes_before);
                self.vars.restore_mentions(dest, mentions_before);
            }
            ops.push(bind);
        }
        ops.append(&mut staged_values);
        ops.append(&mut writes);
        // The literal's value is the record it names: a struct or a variant, or a whole enum.
        let value_tp = |deps| {
            if whole_enum {
                Type::Enum(td_nr, true, deps)
            } else {
                Type::Reference(td_nr, deps)
            }
        };
        if fresh {
            ops.push(Value::Var(dest));
            *code = v_block(ops, value_tp(crate::data::Deps::frame1(dest)), "Object");
            value_tp(crate::data::Deps::none())
        } else {
            *code = Value::Insert(ops);
            Type::Rewritten(Box::new(value_tp(crate::data::Deps::none())))
        }
    }

    /// The base of an update of `td_nr` (`@FR-B-Copy`, `@FR-E-Record`), judged once for the
    /// concrete update (`parse_object_update`) and the generic one (`open_update_base`): its
    /// type with a link peeled, or `None` when it is refused (reported on pass 2).
    ///
    /// `@FR-C-Ref`, `@FR-B-Ref-Uniform` — a `&τ` is accepted wherever a `τ` is, so a `&`
    /// parameter or a link is judged by the record it links (`peel_link`), and a link to a
    /// `τ?` is absent as a `τ?` is (@PLN236 P4-G1; `LOFT_NO_UPDATE_THROUGH_LINK` judges it as
    /// declared).  A base must be the literal's own type — for a whole-enum copy the enum or
    /// one of its variants (`(C-Var)`) — and present.  A variant over a base typed as its
    /// ENUM is refused with its cure: which variant the base holds is a runtime fact, and the
    /// update makes no runtime check (loft-lang/plans#202 P2b).  A base whose type is not
    /// known (`Never`, `Unknown`) is not judged: its own report stands.
    fn judge_update_base(
        &mut self,
        td_nr: u32,
        base_tp: Type,
        base_pos: &crate::lexer::Position,
    ) -> Option<Type> {
        let name = self.data.def(td_nr).name().to_string();
        let variant = self.data.def_type(td_nr) == DefType::EnumValue;
        let whole_enum = self.data.def_type(td_nr) == DefType::Enum
            && matches!(
                self.data.def(td_nr).returned().base(),
                Type::Enum(_, true, _)
            );
        // The type the literal names, as its author spelled it: an open instance's own name
        // carries the parser's numbering of its type variable (`Pair<T#4>`).
        let shown = if variant || whole_enum {
            name.clone()
        } else {
            Type::Reference(td_nr, crate::data::Deps::none()).source_name(&self.data)
        };
        let through_link =
            !crate::env_once!(std::env::var_os("LOFT_NO_UPDATE_THROUGH_LINK").is_some());
        // A `?` over the link (`@FR-N-Shape`) says what `link_nullable` says inside it: the
        // base may be absent.
        let base_tp = match base_tp.base() {
            Type::RefVar(_) if through_link => {
                let link = base_tp.base();
                let absent = matches!(base_tp, Type::Optional(_)) || link.link_nullable();
                let shape = link.peel_link().clone();
                if absent {
                    Type::Optional(Box::new(shape))
                } else {
                    shape
                }
            }
            _ => base_tp,
        };
        let is_same = if whole_enum {
            // The enum, or one of its variants (`(C-Var)`): either is a whole `E` to copy.
            match base_tp.base() {
                Type::Enum(e, true, _) => *e == td_nr,
                Type::Reference(v, _) => {
                    self.data.def_type(*v) == DefType::EnumValue
                        && self.data.def(*v).parent == td_nr
                }
                _ => false,
            }
        } else {
            matches!(base_tp.base(), Type::Reference(d, _) if *d == td_nr)
        };
        let absent = is_same && matches!(base_tp, Type::Optional(_));
        let enum_base = variant
            && matches!(base_tp.base(), Type::Enum(e, true, _) if *e == self.data.def(td_nr).parent());
        let judged = !matches!(base_tp.base(), Type::Never | Type::Unknown(_));
        if !judged || (is_same && !absent) {
            return Some(base_tp);
        }
        if self.first_pass {
            return None;
        }
        let message = if absent {
            format!(
                "the base after `..` may be absent ({}) — discharge it first, \
                 `..(base ?? …)` or `..base?`",
                base_tp.source_name(&self.data)
            )
        } else if enum_base {
            // The cure must compile where it is named (P8's lesson): a generic enum's variant
            // has no static type — `as V` resolves the bare name to the TEMPLATE's variant,
            // which no instance's value is — so there the cure is the `match`.  Erring toward
            // the `match` is safe: it compiles for every enum.
            let cure = if self.data.is_template_part(self.data.def_nr(&name)) {
                format!("`match` on it and build `{name}` from its fields")
            } else {
                format!("name the variant: `..(base as {name})` inside `if base is {name}`")
            };
            format!(
                "the base after `..` is a `{}`, which may hold any of its variants — {cure}",
                base_tp.source_name(&self.data)
            )
        } else {
            let kind = if variant {
                "variant"
            } else if whole_enum {
                "enum or one of its variants"
            } else {
                "type"
            };
            format!(
                "the base after `..` must be a `{shown}`, the literal's own {kind} — got {}",
                base_tp.source_name(&self.data)
            )
        };
        self.lexer.pos_diagnostic(Level::Error, base_pos, &message);
        None
    }

    /// `(E-Record)` — a `..` takes its fields from a record, and one is named: `S { x: 1, .. }`
    /// left the whole value null (loft#3449).  Refused, and the rest of the body read past.
    fn base_absent(&mut self) -> bool {
        if !self.operand_absent() {
            return false;
        }
        if !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Expected the record to copy from after `..` — write `..base`, or leave the `..` out"
            );
        }
        self.skip_object_body();
        true
    }

    /// Consume the rest of a `{ … }` body after an error inside it, so the parser continues at
    /// the token after the closing brace instead of cascading.
    pub(crate) fn skip_object_body(&mut self) {
        let mut depth = 1;
        while depth > 0 {
            if self.lexer.has_token("{") {
                depth += 1;
            } else if self.lexer.has_token("}") {
                depth -= 1;
            } else if self.lexer.peek().has == crate::lexer::LexItem::None {
                break;
            } else {
                self.lexer.cont();
            }
        }
    }

    /// @PLN25 single-payload — construct a `__nullable<S>::Some` value from an `S{…}` (or
    /// anonymous `{…}`) literal: allocate the `Some` record, set the discriminant present,
    /// then parse the body as a dense `S` directly into the inline `payload` sub-ref.  The
    /// sub-ref is an `OpGetField`, so `parse_object(struct_d, …)` writes the body fields in
    /// place (its `is_field` path) and defaults the rest — exactly the dense-`S` construction,
    /// landing verbatim in the payload region.
    fn parse_some_payload_object(
        &mut self,
        syn: u32,
        some_d: u32,
        struct_d: u32,
        code: &mut Value,
    ) -> Type {
        // Peek the literal body without consuming it — parse_object(struct_d) consumes `{…}`.
        let link = self.lexer.link();
        if !self.lexer.has_token("{") {
            self.lexer.revert(link);
            return Type::Unknown(0);
        }
        self.lexer.revert(link);
        let enum_tp = Type::Enum(syn, true, crate::data::Deps::none());
        if self.first_pass {
            // Type-only: consume the body so the parser stays aligned.
            let mut throwaway = Value::Null;
            self.parse_object(struct_d, &mut throwaway);
            // …and leave a NON-NULL placeholder behind.  Pass 1 builds no IR here, so `code`
            // would keep the `Value::Null` its caller initialised it with — and a caller that
            // asks "is this operand the `null` LITERAL?" cannot tell that apart from "not
            // built yet".  `??`'s `?? null` soundness check asks exactly that, so on pass 1 it
            // read `v[i] ?? S { … }` as a nullable fallback and typed the result `τ?`, which
            // pass 2 could not take back: `s.x` then resolved against `__nullable<S>` and the
            // program was refused with a synthetic type name the author never wrote.
            *code = Value::Insert(Vec::new());
            return enum_tp;
        }
        let some_kt = self.data.def(some_d).known_type();
        let struct_kt = self.data.def(struct_d).known_type();
        let disc_pos = self.database.position(some_kt, "enum");
        let payload_pos = self.database.position(some_kt, "payload");
        // Allocate the `Some` record in a work-ref + set the discriminant present.
        let ret = self.data.def(some_d).returned().clone();
        let w = self.vars.work_refs(&ret, &mut self.lexer);
        let mut list = vec![
            v_set(w, Value::Null),
            self.cl(
                "OpDatabase",
                &[Value::Var(w), Value::Int(i32::from(some_kt))],
            ),
            self.cl(
                "OpSetEnum",
                &[
                    Value::Var(w),
                    Value::Int(i32::from(disc_pos)),
                    Value::Enum(2, u16::MAX),
                ],
            ),
        ];
        // Parse the body as a dense `S` directly into the inline payload sub-ref.
        let mut payload_ref = self.cl(
            "OpGetField",
            &[
                Value::Var(w),
                Value::Int(i32::from(payload_pos)),
                Value::Int(i32::from(struct_kt)),
            ],
        );
        // `@FR-H-Removed` — a payload with a home of its own is a child record: claim it in
        // `w`'s store and build the body there, through a view of `w` named once.
        if self.data.payload_has_home(struct_d) {
            let child_tp = Type::Reference(struct_d, crate::data::Deps::frame1(w));
            let c = self.vars.work_refs(&child_tp, &mut self.lexer);
            self.vars.set_skip_free(c);
            let claim = self.cl(
                "OpChildRecInPlace",
                &[payload_ref, Value::Int(i32::from(struct_kt))],
            );
            list.push(v_set(c, claim));
            payload_ref = Value::Var(c);
        }
        // The literal around this one may be read a second time with its hint declined; the local here is
        // the place the payload stands in, not a hint, so the body is written into it either way.
        let declined = std::mem::replace(&mut self.inplace_hint_declined, false);
        self.parse_object(struct_d, &mut payload_ref);
        self.inplace_hint_declined = declined;
        list.push(payload_ref);
        list.push(Value::Var(w));
        *code = v_block(
            list,
            Type::Enum(syn, true, crate::data::Deps::frame1(w)),
            "NullableSome",
        );
        enum_tp
    }

    /// The work-ref a struct-enum VARIANT default builds in, when it builds in one of its own:
    /// `mode: Mode = Idle` (an `EnumUnitLit` block) and `hint: Ty = TyInt { n: 4 }` (an `Object`
    /// block of the variant) each close on the work-ref they fill.  `None` for every other
    /// default, an `Object` built in place through the record (`Var(0)`) included.
    ///
    /// The default is parsed once, in the struct, where each such default takes the NEXT
    /// work-ref of the struct's own table — the first `Var(0)`, the second `Var(1)` — so at a
    /// construction site that number names whatever local it is there.
    pub(crate) fn variant_default_ref(val: &Value) -> Option<u16> {
        let Value::Block(b) = val.unspan() else {
            return None;
        };
        let Some(Value::Var(w)) = b.operators.last().map(Value::unspan) else {
            return None;
        };
        match b.name {
            "EnumUnitLit" => Some(*w),
            "Object" if *w != 0 => Some(*w),
            _ => None,
        }
    }

    /// Re-home a variant default ([`Self::variant_default_ref`]) from its struct-table work-ref
    /// `own` to `fresh`, a work-ref of the construction site, and point a `$` read (`Var(0)`)
    /// at the `record`.  Re-homing only `Var(0)` left a second default building into local 1
    /// — in `fn new_v(name: text, file: text) -> V { V { name: name, file: file } }`, the
    /// parameter `file`: the interpreter crashed reading it after, the C refused the program
    /// and rustc did not compile it.  The work-ref's `Set` is re-homed with its reads; left
    /// alone it nulled local 2, the return buffer.
    pub(crate) fn rehome_variant_default(
        val: Value,
        own: u16,
        fresh: u16,
        record: &Value,
    ) -> Value {
        let mut val = val;
        val.map_nodes(&mut |n| match n {
            Value::Var(v) if *v == own => *n = Value::Var(fresh),
            Value::Set(v, _) if *v == own => *v = fresh,
            _ => {}
        });
        if own == 0 {
            val
        } else {
            Self::replace_record_ref(val, record)
        }
    }

    /// `@FR-F-Default-Field` — the record of type `d` that stands `pos` bytes into `code`: what `$`
    /// names in the defaults of a struct field that was itself left out.
    fn record_at(&mut self, d: u32, code: &Value, pos: u16) -> Value {
        if pos == 0 {
            return code.clone();
        }
        let kt = Value::Int(i32::from(self.data.def(d).known_type()));
        self.cl(
            "OpGetField",
            &[code.clone(), Value::Int(i32::from(pos)), kt],
        )
    }

    /// Recursively replace `Value::Var(0)` (the record placeholder used in field default
    /// expressions) with the actual record reference from the calling context.
    pub(crate) fn replace_record_ref(mut val: Value, record: &Value) -> Value {
        // What was put in is not walked again: `record` is an expression of the CALLER's frame,
        // where variable 0 is a variable of its own.
        fn put(n: &mut Value, record: &Value) {
            if matches!(n, Value::Var(0)) {
                *n = record.clone();
            } else {
                n.for_each_child_mut(&mut |c| put(c, record));
            }
        }
        put(&mut val, record);
        val
    }

    /// Advice: this literal leaves a field out, so that field takes its type's zero.
    ///
    /// Reports the omission, not a fault — the zero is what an omitted field is documented to
    /// get. What it points at is the spelling that makes the omission SAFE: a declared field
    /// default (`palette_pick: integer = -1`), which is additive and costs existing callers
    /// nothing. See `keys::omitted_field_lint_enabled` for why this advises rather than warns,
    /// and for the shapes deliberately left quiet.
    ///
    /// Called from the literal path only. The synthesised whole-record constructions
    /// (`default_object`, the nested-`Reference` recursion, enum-variant init) reach
    /// `object_init` with no `found_fields` at all and were never written by an author, so
    /// keying on a NON-empty `found_fields` keeps them out on the same test that exempts a
    /// bare `S {}`.
    /// The element type a collection field holds records of, or `None` for a field that is
    /// not a collection.
    ///
    /// This is the key a linked group is formed on, so it has to name types the way
    /// `Stores::finish_type` does: a keyed kind carries its element as a definition number
    /// already, while a `vector` carries a whole `Type` and only a record element (a struct,
    /// or the `__nullable<S>` enum a nullable vector holds) can be shared with a sibling.
    fn collection_element(tp: &Type) -> Option<u32> {
        // Peeled, because a member's own `?` is not part of what the group is: `Optional(τ)`
        // is τ's slot plus a compile-time bit (@FR-L-Null) and the group forms at runtime for
        // a nullable member exactly as for a dense one.  Its sibling test
        // `is_keyed_collection` peels through `is_keyed`, so a bare match here made the two
        // halves of one home disagree — a `hash<S[k]>?` was dropped before `keyed` was even
        // consulted, and both advices went silent on a group that really exists.
        match tp.base() {
            Type::Sorted(e, _, _)
            | Type::Index(e, _, _)
            | Type::Hash(e, _, _)
            | Type::Radix(e, _, _)
            | Type::Trie(e, _, _) => Some(*e),
            Type::Vector(inner, _) => match inner.as_ref() {
                Type::Reference(d, _) | Type::Enum(d, true, _) => Some(*d),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether this collection kind is KEYED, which is what makes a group form at all — a
    /// pair of plain `vector` fields over one element type stays two collections.
    fn is_keyed_collection(tp: &Type) -> bool {
        crate::parser::vectors::is_keyed(tp)
    }

    /// The linked collection GROUPS declared by struct/enum-value `td_nr` — every set of two
    /// or more collections over ONE element type of which at least one is keyed
    /// (@FR-Col-Group).  Members come back in DECLARATION order, each with the attribute
    /// index that fixes its place in the declaration.
    ///
    /// One home for "which fields are a group", so the two advices over that question — the
    /// literal that fills two members, and the declaration that spreads one out — cannot
    /// disagree about what a group is.  Pairs that are not a group (two plain vectors, two
    /// collections over different element types) never appear.
    pub(crate) fn collection_element_of(tp: &Type) -> Option<u32> {
        Self::collection_element(tp)
    }
    pub(crate) fn is_keyed_collection_of(tp: &Type) -> bool {
        Self::is_keyed_collection(tp)
    }

    pub(crate) fn collection_groups(&self, td_nr: u32) -> Vec<(u32, Vec<GroupMember>)> {
        let mut groups: Vec<(u32, Vec<GroupMember>)> = Vec::new();
        for a_nr in 0..self.data.attributes(td_nr) {
            let tp = self.data.attr_type(td_nr, a_nr);
            let Some(elem) = Self::collection_element(&tp) else {
                continue;
            };
            let entry = GroupMember {
                a_nr,
                name: self.data.attr_name(td_nr, a_nr),
                keyed: Self::is_keyed_collection(&tp),
            };
            match groups.iter_mut().find(|(e, _)| *e == elem) {
                Some((_, members)) => members.push(entry),
                None => groups.push((elem, vec![entry])),
            }
        }
        // A group needs a keyed member; two plain vectors over one element type are two
        // collections and always were.
        groups.retain(|(_, m)| m.len() >= 2 && m.iter().any(|x| x.keyed));
        groups
    }

    /// loft#1266 — the linked-group maintenance that a bulk vector fill skips, for a literal of `d`
    /// built at `code` whose body gave the fields `filled`; `fills` names the places filled in bulk.
    /// It runs once the whole body is read and after `object_init`, which is the last thing that
    /// can write a member's header.
    pub(super) fn group_fills_owed(
        &mut self,
        list: &mut Vec<Value>,
        code: &Value,
        d: u32,
        fills: &[Value],
        filled: &HashSet<String>,
    ) {
        self.group_keyed_member_writes(list, code, d);
        if fills.is_empty() {
            return;
        }
        let parent_ty = Type::Reference(d, crate::data::Deps::none());
        // A second member the literal gives records to has filed them in this one's views already:
        // those forget them, and the walk of the vector finds them all.
        let handed: HashSet<u16> = filled.iter().map(|f| self.field_position(d, f)).collect();
        for to in fills {
            let holders = self.group_holders(to, Some(&parent_ty));
            if self.group_filled_twice(&holders, &handed) || self.files_in_group(list, &holders) {
                list.extend(self.group_sibling_resets(&holders));
            }
            list.extend(self.group_sibling_fills(&holders));
        }
    }

    /// A whole KEYED value a literal (or a field default) writes into a member
    /// of a linked group reaches the group's other members (`@FR-Col-Group`): the member's
    /// `OpReplaceKeyed` becomes the group's fill ([`Parser::keyed_group_fill`]).
    ///
    /// A literal filling several members hands each its own records, and all of them are the
    /// group's (`linked-group-double-fill` advises on the shape).  Run once the body is read,
    /// ahead of the vector members' re-index, which walks what these filed.
    fn group_keyed_member_writes(&mut self, list: &mut [Value], code: &Value, td_nr: u32) {
        if self.first_pass {
            return;
        }
        let struct_tp = self.data.def(td_nr).known_type();
        let replace = self.data.def_nr("OpReplaceKeyed");
        let get_field = self.data.def_nr("OpGetField");
        let parent_ty = Type::Reference(td_nr, crate::data::Deps::none());
        for op in list.iter_mut() {
            let Value::Call(d, args) = op.unspan() else {
                continue;
            };
            if *d != replace || args.len() != 3 {
                continue;
            }
            let (Value::Call(g, fa), Value::Int(tp_val)) = (args[1].unspan(), args[2].unspan())
            else {
                continue;
            };
            if *g != get_field || fa.len() < 2 || *fa[0].unspan() != *code.unspan() {
                continue;
            }
            let Value::Int(off) = fa[1].unspan() else {
                continue;
            };
            let off = *off as u16;
            if self.database.keyed_group_members(struct_tp, off).is_empty() {
                continue;
            }
            let kt = (*tp_val & 0x7FFF) as u16;
            let (to, src, tp_val) = (args[1].clone(), args[0].clone(), *tp_val);
            if let Some(fill) = self.keyed_group_fill(&to, &parent_ty, kt, tp_val, &src) {
                *op = fill;
            }
        }
    }

    /// Advise when ONE literal fills two members of a linked collection group (loft#926).
    ///
    /// See [`crate::keys::linked_group_lint_enabled`] for why this fires at the literal
    /// rather than at the declaration, and why it advises rather than warns. The short of
    /// it: a declaration that forms a group is usually deliberate and fills one member, so
    /// speaking there would be noise on correct code; a literal handing each member its own
    /// records is the shape that only makes sense if the author thinks they are independent.
    ///
    /// That reasoning holds for a group written TOGETHER, which is the idiom. A group whose
    /// members are declared APART is the case it does not cover, and
    /// `Parser::advise_group_apart` speaks there — see
    /// [`crate::keys::group_apart_lint_enabled`].
    fn advise_linked_group_fill(
        &mut self,
        td_nr: u32,
        filled: &HashSet<String>,
        at: &crate::lexer::Position,
    ) {
        if self.default || filled.len() < 2 || !crate::keys::linked_group_lint_enabled() {
            return;
        }
        let groups = self.collection_groups(td_nr);
        for (_, members) in &groups {
            let given: Vec<&String> = members
                .iter()
                .map(|m| &m.name)
                .filter(|nm| filled.contains(*nm))
                .collect();
            let ([holder], rest) = given.split_at(1.min(given.len())) else {
                continue;
            };
            if rest.is_empty() {
                continue;
            }
            let others = rest
                .iter()
                .map(|nm| format!("`{nm}`"))
                .collect::<Vec<_>>()
                .join(", ");
            let (route, own, fills) = if rest.len() == 1 {
                ("is a second route", "a collection of its own", "both")
            } else {
                (
                    "are second routes",
                    "collections of their own",
                    "all of them",
                )
            };
            diagnostic_at!(
                self.lexer,
                at,
                Level::Warning,
                code = "linked-group-double-fill",
                "{others} {route} to `{holder}`'s records, not {own} — this literal fills \
                 {fills}, so one record set ends up holding everything they were given"
            );
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "give each field its own element type so they stay independent".to_string(),
                condition: Some("the fields were meant to be two separate collections".to_string()),
                edit: None,
                concept: "keyed collections",
                concept_ref: "@F7",
            });
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "fill the group once, through one member".to_string(),
                condition: Some(
                    "the fields were meant as two routes to one record set".to_string(),
                ),
                edit: None,
                concept: "keyed collections",
                concept_ref: "@F7",
            });
        }
    }

    fn warn_omitted_fields(
        &mut self,
        td_nr: u32,
        found_fields: &HashSet<String>,
        at: &crate::lexer::Position,
    ) {
        if self.default || found_fields.is_empty() || !crate::keys::omitted_field_lint_enabled() {
            return;
        }
        let mut omitted: Vec<String> = Vec::new();
        // What each omitted enum field holds.
        let mut variants: Vec<String> = Vec::new();
        // The fix spells a default for the first omitted field, in the program's own names.
        let mut example: Option<String> = None;
        for a_nr in 0..self.data.attributes(td_nr) {
            let nm = self.data.attr_name(td_nr, a_nr);
            if found_fields.contains(&nm) {
                continue;
            }
            let attr = &self.data.def(td_nr).attributes()[a_nr];
            // A computed / constant / compiler-injected field is not the author's to write,
            // and one carrying a declared default is the author saying the omission is fine.
            if attr.constant || attr.hidden || attr.value != Value::Null {
                continue;
            }
            let tp = self.data.attr_type(td_nr, a_nr);
            // A nullable field is exempt: absence is a value it can hold, and the author wrote
            // the `?` that says so. Both spellings reach here — the `Optional` marker, and the
            // synthetic `__nullable<S>` enum a nullable struct field is rewritten to.
            if matches!(tp, Type::Routine(_) | Type::Optional(_))
                || matches!(&tp, Type::Enum(e, true, _)
                    if self.data.def(*e).name.starts_with("__nullable<"))
            {
                continue;
            }
            // A POINTER field (`reference<T>`, the `u16::MAX` share marker) and a FN-REF field
            // are exempt for the same reason a nullable one is: their omitted default is a null
            // SENTINEL, not a zeroed record, so absence is what the declaration already promises
            // and a reader gets it — and for a fn-ref there is no other default to declare. An
            // INLINE `Reference` (a dense embedded struct) is a different thing and stays in
            // scope: omitting one does hand back a silently zeroed record.
            if matches!(&tp, Type::Reference(_, deps) if deps.contains(&u16::MAX))
                || matches!(tp, Type::Function(..))
            {
                continue;
            }
            // @FR-D-Enum — an omitted enum field takes a variant, which the advice names; one of
            // an enum without a default is refused below, and an advice about the value it takes
            // would say the opposite of what happens.
            if let Type::Enum(e, _, _) = tp.base()
                && !self.data.def(*e).name.starts_with("__")
            {
                let Some(v) = self.data.default_variant(*e) else {
                    continue;
                };
                variants.push(format!("`{nm}` is `{}`", self.data.attr_name(*e, v)));
            }
            // A collection or text field is exempt, and the reason is the FIX rather than the
            // hazard: their zero is the identity — empty — and the only default an author could
            // declare for one (`= []`, `= ""`) IS that zero, so the advice would resolve to a
            // no-op. A diagnostic whose cure changes nothing is worse than silence; it spends
            // the credibility that makes the other sites worth reading. The scalars kept below
            // are the ones where the zero is a real value of the domain and a different default
            // is expressible — `0` is a palette index, `false` is a choice.
            if matches!(
                tp.base(),
                Type::Vector(_, _)
                    | Type::Sorted(_, _, _)
                    | Type::Hash(_, _, _)
                    | Type::Index(_, _, _)
                    | Type::Radix(_, _, _)
                    | Type::Trie(_, _, _)
                    | Type::Text(_)
            ) {
                continue;
            }
            omitted.push(nm);
            if example.is_none() {
                example = Some(format!(
                    "{}: {} = …",
                    omitted[0],
                    tp.source_name(&self.data)
                ));
            }
        }
        if omitted.is_empty() {
            return;
        }
        let type_name = self.data.def(td_nr).name().to_string();
        let list = omitted.join("`, `");
        let plural = if omitted.len() == 1 { "" } else { "s" };
        let takes = if omitted.len() == 1 { "takes" } else { "take" };
        let value = if variants.is_empty() {
            "zero".to_string()
        } else {
            format!("default ({})", variants.join(", "))
        };
        diagnostic_at!(
            self.lexer,
            at,
            Level::Advice,
            code = "omitted-field-zero",
            "`{type_name}` literal omits the field{plural} `{list}`, which {takes} the type's \
             {value} — nothing in the declaration chose that value"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!(
                "declare the field's default on `{type_name}` (`{}`)",
                example.unwrap_or_default()
            ),
            condition: Some(
                "the zero is not what an omitting caller should get — adding a default is \
                 additive, so existing callers keep working"
                    .to_string(),
            ),
            edit: None,
            concept: "struct records",
            concept_ref: "@F12",
        });
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "write the field at this literal".to_string(),
            condition: Some("only this one site wants a value other than the zero".to_string()),
            edit: None,
            concept: "struct records",
            concept_ref: "@F12",
        });
    }

    // fill the not mentioned fields with their default value
    /// loft#924 — the byte offsets of every field of `td_nr` that is a member of a
    /// LINKED COLLECTION GROUP (`vector<E>` beside `hash<E[k]>`, or any two keyed
    /// collections over one element type — DATABASE.md § Clearing one member).
    ///
    /// Their headers cannot be zeroed field-by-field. A group is several routes to
    /// ONE record set, so `OpFinishRecord` on any member indexes the record into
    /// every other member; a member whose 4-byte header is zeroed AFTER that
    /// insert loses the spine it was just given, and the records stay reachable
    /// only through whichever member the literal happened to write first. The
    /// caller primes all of them together, ahead of any fill, and the two sites
    /// that would otherwise prime one at a time skip what is listed here.
    ///
    /// Empty for a struct with no group, which leaves every other literal emitting
    /// exactly the ops it did before.
    pub(crate) fn linked_group_offsets(&mut self, td_nr: u32) -> HashSet<u16> {
        let mut out = HashSet::new();
        let struct_tp = self.data.def(td_nr).known_type();
        if struct_tp == u16::MAX {
            return out;
        }
        for aid in 0..self.data.attributes(td_nr) {
            // A group member is a collection field, so ask the schema only about
            // those — an offset read for a computed or non-stored field could
            // collide with a real field's and prime the wrong header.
            let tp = self.data.attr_type(td_nr, aid);
            if !Self::is_collection_type(tp.base()) {
                continue;
            }
            let nm = self.data.attr_name(td_nr, aid);
            let off = self.database.position(struct_tp, &nm);
            if self.database.keyed_field_is_linked(struct_tp, off) {
                out.insert(off);
            }
        }
        out
    }

    /// Write the reserved ABSENT record id into a collection field's 4-byte slot — the one
    /// way a collection field says *absent* rather than *empty*.
    ///
    /// Zero is the EMPTY collection, so a slot left at its zero-init cannot mean absence;
    /// `DbRef::ABSENT_REC` is the id reserved for it (loft#917), read raw by
    /// `vectors::is_absent_collection` and mapped back to `0` by every other reader.  One
    /// home, because the two spellings that must agree — `H { xs: null }` and a field
    /// declared `xs: τ? = null` that the literal OMITS — are written in different
    /// functions, and a marker only one of them wrote is exactly how the omitted spelling
    /// came to read back present-and-empty.
    pub(crate) fn mark_collection_absent(&mut self, code: &Value, item_pos: i32) -> Value {
        #[allow(clippy::cast_possible_wrap)]
        let absent = Value::Int(crate::keys::DbRef::ABSENT_REC as i32);
        self.cl("OpSetInt4", &[code.clone(), Value::Int(item_pos), absent])
    }

    /// An OMITTED nullable USER struct-enum field (`H { n: 1 }` beside `s: Shape?`) is the
    /// literal `null` spelling `handle_field` answers: the slot is a four-byte
    /// record pointer and `0` is its absence (@FR-L-Null), so write that and say so.  Left to
    /// `to_default` it became the discriminant-shaped `Value::Enum(0, …)`, which
    /// `set_field_no_check` wrote as `OpCopyRecord(0u8, <field>)` — a record copy from a
    /// source that is no record: an out-of-range store index on `--interpret`, and a type
    /// error (`u8` where a `DbRef` is expected) on `--native`.
    fn omitted_struct_enum_is_absent(
        &mut self,
        list: &mut Vec<Value>,
        tp: &Type,
        code: &Value,
        at: u16,
        default: &Value,
    ) -> bool {
        if self.first_pass
            || !matches!(tp, Type::Optional(_))
            || !matches!(tp.base(), Type::Enum(e, true, _)
                if !self.data.def(*e).name.starts_with("__nullable<"))
            || *default != Value::Null
        {
            return false;
        }
        list.push(self.cl(
            "OpSetInt4",
            &[code.clone(), Value::Int(i32::from(at)), Value::Int(0)],
        ));
        true
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one pass over a struct literal's fields and the defaults of those it omits"
    )]
    pub(crate) fn object_init(
        &mut self,
        list: &mut Vec<Value>,
        td_nr: u32,
        pos: u16,
        code: &Value,
        found_fields: &HashSet<String>,
        group_primed: &HashSet<u16>,
    ) {
        // The headers of a linked group are zeroed before the first of its defaults is written,
        // which files its records in every member: a record that lies inside another, or a
        // literal that names no member, has no prelude that did it.
        let mut group_primed = group_primed.clone();
        let mut members: Vec<u16> = self.linked_group_offsets(td_nr).into_iter().collect();
        members.sort_unstable();
        for off in members {
            let at = pos.wrapping_add(off);
            if group_primed.insert(at) {
                let zero = [code.clone(), Value::Int(i32::from(at)), Value::Int(0)];
                list.push(self.cl("OpSetInt4", &zero));
            }
        }
        for aid in 0..self.data.attributes(td_nr) {
            let tp = self.data.attr_type(td_nr, aid);
            let nm = self.data.attr_name(td_nr, aid);
            let fld = self
                .database
                .position(self.data.def(td_nr).known_type(), &nm);
            // A template's record is not laid out: its fields have no place (`u16::MAX`), and the
            // code of its literal never runs.
            let at = pos.wrapping_add(fld);
            // Skip computed fields (not stored) and already-provided fields.
            if found_fields.contains(&nm)
                || matches!(tp, Type::Routine(_))
                || self.data.def(td_nr).attributes()[aid].constant
            {
                continue;
            }
            // @PLN25 E2a.4 — a synthetic nullable-struct enum field omitted from the
            // literal is left at its zero-init (discriminant 0 = null) by
            // OpDatabase/set_default_value.  The Reference-recursion / to_default paths
            // below would write inner-struct field defaults over the inline enum bytes
            // and corrupt the record; "absent" is exactly discriminant 0, so skip it.
            let mut default = self.field_default_code(td_nr, aid);
            let tagged = match tp.base() {
                Type::Enum(e, true, _) if self.data.def(*e).name.starts_with("__nullable<") => {
                    Some(*e)
                }
                _ => None,
            };
            if tagged.is_some() && (self.first_pass || matches!(default.unspan(), Value::Null)) {
                continue;
            }
            // #697 — a COLLECTION field MENTIONED in the literal is primed first: the
            // mentioned-field path emits `OpSetInt4(pos, 0)` to zero the 4-byte header
            // before anything writes through it (see `sinks.vector_headers`).  A field
            // left to its DEFAULT never reached that code, so its header kept whatever
            // the record's bytes happened to hold and every later read followed a garbage
            // rec number — `Bag { … }` omitting one `vector<integer> = []` panicked on the
            // FIRST access to an unrelated field, with an index that changed run to run.
            //
            // Prime it here too, and note this covers keyed collections as well: a
            // `hash<T[k]> = []` failed identically, and `text` never did because it is not
            // header-shaped.
            if crate::parser::vectors::is_collection(&tp) {
                // loft#924 — a group member's header was already zeroed with its
                // siblings', ahead of every fill. Writing it again here is what made
                // an OMITTED view field lose the records the primary already holds:
                // `object_init` runs after the whole literal body.
                if !group_primed.contains(&at) {
                    let prime = self.cl(
                        "OpSetInt4",
                        &[code.clone(), Value::Int(i32::from(at)), Value::Int(0)],
                    );
                    list.push(prime);
                }
                // An EMPTY collection default (`= []`) parses to `Insert([Null])`, and the
                // zeroed header above already IS the empty collection.  Letting it through
                // to `set_field_no_check` emitted `OpAppendVector(field, null)` — appending
                // the Null as an element, which is the garbage the reader then walked.
                if matches!(&default, Value::Insert(items)
                    if items.iter().all(|i| matches!(i, Value::Null)))
                {
                    continue;
                }
                // loft#924 — likewise for a group member with NO declared default:
                // the prelude's zeroing is its whole initialisation, and falling
                // through writes the zero a SECOND time (`set_field_no_check` stores
                // a keyed collection by writing its 4-byte header), now after the
                // siblings' records went in.  That is what left an OMITTED view
                // field empty while the primary held the records.
                if group_primed.contains(&at) && default == Value::Null {
                    continue;
                }
            }
            // loft#917's other half — an OMITTED nullable COLLECTION field.  The MENTIONED
            // spelling (`H { xs: null }`) writes the reserved absent id; omitting the field
            // fell through to the zero its type takes, and zero IS the empty collection —
            // the one value absence has to be distinguishable from.  So a field declared
            // `xs: vector<τ>? = null` read back present-and-empty and `xs == null` answered
            // false, with a `?? []` at every use site hiding it.
            //
            // @FR-L-Null: absence is a sentinel IN the field's bytes, so a nullable field's
            // zero is its null.  The synthetic `__nullable<S>` field is skipped further up
            // for the same rule with the opposite conclusion — ITS absence IS discriminant
            // zero, which the zero-init already writes.  Reads `tp.base()`, because the
            // shape that needs this is by definition the wrapped one.
            if !self.first_pass
                && matches!(&tp, Type::Optional(_))
                && crate::parser::vectors::is_collection(tp.base())
                && default == Value::Null
            {
                let mark = self.mark_collection_absent(code, i32::from(at));
                list.push(mark);
                continue;
            }
            if self.omitted_struct_enum_is_absent(list, &tp, code, at, &default) {
                continue;
            }
            // #328/#332: a POINTER field (`reference<T>`, the u16::MAX share
            // marker) is a 12-byte DbRef — its omitted default is the null
            // sentinel.  The inline recursion below would write the INNER
            // struct's field defaults over the DbRef bytes (it only looked
            // harmless while integer defaults were zeros).
            if let Type::Reference(_, deps) = &tp
                && deps.contains(&u16::MAX)
                && default == Value::Null
            {
                // `@FR-D-NoRef` — a bare pointer has no default: the null sentinel is the
                // default of `reference<T>?` only, and an omitted bare one read back null
                // with no diagnostic.  The `S{}` half of the rule `x?` enforces.
                if !self.first_pass {
                    let tn = format!("reference<{}>", tp.base().source_name(&self.data));
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "field `{nm}: {tn}` is a pointer with no default — set it in the \
                         constructor, or make it `{tn}?` (defaults null)"
                    );
                }
                let sentinel = self.cl("OpNullRefSentinel", &[]);
                list.push(self.set_field_no_check(td_nr, aid, pos, code.clone(), sentinel));
                continue;
            }
            if let Type::Reference(tp, _) = tp
                && default == Value::Null
            {
                // The prelude primed THIS struct's group fields; an inline nested
                // struct's own fields are none of them, and nothing has filled them
                // yet, so they prime here as they always did.
                self.object_init(list, tp, at, code, &HashSet::new(), &HashSet::new());
                continue;
            } else if default == Value::Null && crate::data::holds_bare_function(&tp) {
                // `@FR-D-Function` — a function type has no null (`@FR-N-Opt`) and no value of its
                // own: the literal names one, or the field declares one.
                if !self.first_pass {
                    let tn = tp.source_name(&self.data);
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "field `{nm}: {tn}` is a function with no default — specify it in the \
                         constructor, or give it `= <function>`"
                    );
                }
                default = to_default(&tp, &self.data);
            } else if default == Value::Null {
                // @FR-D-Enum — a BARE (non-`Optional`) enum field takes the variant its enum
                // defaults to, never its zero, which is its null (variants are 1-based).  Built
                // as the literal of that variant is: the discriminant, or a record of the
                // variant (`EnumUnitLit`) copied into the field.  An enum with no default
                // refuses the omission — the `S{}` half of the one `has_default` rule `x?`
                // enforces.  The synthetic `__nullable<…>` field was skipped above; a genuinely
                // `Optional` enum field is `Optional(Enum)` here (not `Enum`), so it null-fills
                // correctly through `to_default` below.
                if let Type::Enum(e, _, _) = &tp
                    && !self.data.def(*e).name.starts_with("__")
                {
                    let e = *e;
                    if let Some(v) = self.data.default_variant(e) {
                        let name = self.data.attr_name(e, v);
                        self.emit_variant_value(e, &name, &mut default);
                    } else if !self.first_pass {
                        let tn = tp.source_name(&self.data);
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "field `{nm}: {tn}` is an enum with no default — specify it in the \
                             constructor, give it `= <variant>`, or make it `{tn}?` (defaults null)"
                        );
                    }
                }
                // LOFT.md § constructors: an omitted field gets "the zero
                // value for its type" — numerics default to 0 (NOT null;
                // tests/scripts/06-structs.loft locks this).  Pointer
                // fields take the sentinel branch above: a pointer's zero
                // value IS null.
                if default == Value::Null {
                    default = to_default(&tp, &self.data);
                }
            } else if !self.first_pass
                && let Value::Enum(tag, _) = default
                && tag > 0
                && let Type::Enum(e, true, _) = tp.base()
            {
                // `@FR-F-Default-Field` — a struct enum's unit-variant default (`d: Node =
                // NdNull`) is stored as pass 1 parsed it, a bare `Enum`, until pass 2 re-parses
                // the struct; a construction pass 2 reaches FIRST (a function above the
                // struct, or in a module the struct's file imports) read that form and copied
                // an enum constant as a record — garbage on the interpreter, refused by the C
                // backend.  Built here as the literal `NdNull` written in the construction is.
                let e = *e;
                let name = self.data.attr_name(e, usize::from(tag) - 1);
                self.emit_variant_value(e, &name, &mut default);
            } else if let Some(own) = Self::variant_default_ref(&default) {
                // @PLN22 Phase 1 — a mixed struct-enum unit-variant default
                // (`mode: Mode = Idle`) is a SELF-CONTAINED allocation block whose
                // closing `Var(w)` is its OWN work-ref (`Var(0)` for the struct's first
                // such default only), not the record placeholder.  Re-home
                // it to a FRESH work-ref in THIS construction context: leaving
                // `Var(0)` for the `replace_record_ref(_, code)` below would rewrite
                // it to the struct's own ref, so the default's `OpDatabase`
                // re-allocates the struct variable and clobbers already-written
                // sibling fields (the `Widget { color: Red }` corruption).  The
                // record is deep-copied into the field (set_field_no_check emits an
                // OpCopyRecord), so the temp is a SEPARATE store — leave it to be
                // freed at scope end (NOT skip_free, unlike the `s = Idle`
                // assignment case where the LHS owns the store directly).
                let fresh = self.vars.work_refs(&tp, &mut self.lexer);
                let record = self.record_at(td_nr, code, pos);
                default = Self::rehome_variant_default(default, own, fresh, &record);
            } else {
                let record = self.record_at(td_nr, code, pos);
                default = Self::replace_record_ref(default, &record);
            }
            // loft#698 — a default that CALLS something (the function a default needing a
            // temporary is lowered into, or a plain `= mk()`) is stored with its user
            // arguments only.  A call returning a heap value also takes a caller-allocated
            // return buffer, and "caller" is THIS frame, not the struct the default was
            // written in — so the hidden slots are filled here, once per construction site,
            // exactly as `patch_tret_call` fills them for a promoted return.  Left unfilled
            // the call reached codegen a parameter short and tripped its arity assert.
            if let Value::Call(d, args) = &default
                && args.len() < self.data.attributes(*d)
            {
                let (d, mut actual) = (*d, args.clone());
                let mut types = vec![Type::Unknown(0); actual.len()];
                self.add_defaults(d, &mut actual, &mut types);
                default = Value::Call(d, actual);
            }
            // `@FR-L-Null-Tag` — a default in a nullable record field is the dense record, and is
            // written with its tag, as the value of a field the literal names is (`handle_field`).
            if let Some(syn) = tagged {
                let enum_kt = i32::from(self.data.def(syn).known_type());
                let slot = self.cl(
                    "OpGetField",
                    &[code.clone(), Value::Int(i32::from(at)), Value::Int(enum_kt)],
                );
                let write = self.emit_nullable_slot_write(syn, &slot, default, false);
                list.extend(write);
                continue;
            }
            let write = self.set_field_no_check(td_nr, aid, pos, code.clone(), default);
            list.extend(self.grouped_default(write, td_nr, aid, pos, code));
        }
    }

    /// The specific keyed-collection db type id (the id
    /// `OpReplaceKeyed` / `copy_claims` need) to deep-copy a `hash`/`sorted`/
    /// `index` field from an expression, else `None` (the caller keeps the
    /// bare-push).  `spatial` is excluded (`copy_claims` unimplemented).  Mirrors the
    /// keyed-LOCAL `keyed_kt` logic in `expressions.rs::parse_assign_op`.
    ///
    /// Asks through `.base()`, the reading [`crate::parser::vectors::is_keyed`] already
    /// takes: a `hash<E[k]>?` field is stored as the hash it names plus one reserved null,
    /// so which keyed store it is does not depend on the wrapper.  Matched unpeeled, every
    /// nullable keyed field fell to the `None` arm, and the two callers that gate a WRITE on
    /// it emitted no write at all — `h.c += rows` on a `hash<E[k]>?` field silently added
    /// nothing where the dense twin added two, for all five keyed kinds and every non-literal
    /// source (loft#1207).
    pub(crate) fn keyed_field_kt(&mut self, td: &Type) -> Option<u16> {
        match td.base() {
            Type::Hash(d, key, _) => {
                let c = self.data.def(*d).known_type();
                (c != u16::MAX).then(|| self.database.hash(c, key))
            }
            Type::Sorted(d, key, _) => {
                let c = self.data.def(*d).known_type();
                (c != u16::MAX).then(|| self.database.sorted(c, key))
            }
            Type::Index(d, key, _) => {
                let c = self.data.def(*d).known_type();
                (c != u16::MAX).then(|| self.database.index(c, key))
            }
            // @PLN48 — a `spatial` STRUCT FIELD is keyed like the others; without this
            // arm `keyed_field_kt` returned None and the field construction crashed
            // (`record_new` resolved the wrong field index).
            Type::Radix(d, key, _) => {
                let c = self.data.def(*d).known_type();
                (c != u16::MAX).then(|| self.database.spatial(c, key))
            }
            Type::Trie(d, key, _) => {
                let c = self.data.def(*d).known_type();
                (c != u16::MAX).then(|| self.database.trie(c, key))
            }
            _ => None,
        }
    }

    /// Does a value of type `value` go into the keyed `field` of a literal (loft#3150)?  What its
    /// assignment takes does, read through a link: the field's own type, or a vector of its
    /// element.  So do two that are placed record by record: a hash of the same element under
    /// another key, and a list of the enum whose variant the field holds, which is how a list of
    /// variants is typed.
    fn keyed_field_takes(&mut self, field: &Type, value: &Type) -> bool {
        let value = value.peel_link();
        let listed = if let Type::Vector(elem, _) = value
            && let Type::Enum(e, true, _) = elem.base()
        {
            let variant = self.data.type_def_nr(&field.base().content());
            variant != u32::MAX
                && self.data.def_type(variant) == DefType::EnumValue
                && self.data.def(variant).parent == *e
        } else {
            matches!((value, field.base()), (Type::Hash(v, ..), Type::Hash(f, ..)) if v == f)
        };
        listed || !self.field_store_mismatch("=", u16::MAX, field, value)
    }

    /// Does `built` build a closure, and does each capture a list or a scalar?  A captured record is
    /// released by its block unless its closure is seen to stay in a struct, and a copy that first
    /// releases what it replaces hides that struct (`capture_adoption::field_host_builds`).
    fn captures_only_lists(&self, built: &Value) -> bool {
        let set_dbref = self.data.def_nr("OpSetDbRef");
        built.any_node(&mut |n| matches!(n, Value::Block(b) if b.name == "fn_ref_field_set"))
            && !built.any_node(&mut |n| {
                matches!(n, Value::Call(d, args) if *d == set_dbref
                    && matches!(args.get(2).map(Value::unspan), Some(Value::Var(x))
                        if !Self::is_collection_type(self.vars.tp(*x).base())))
            })
    }

    // Eight with `self`, and the list is two groups that are already named: the FIELD being
    // handled (`td_nr` / `field` / `value` / `exp_tp`) and where its output goes (`code` /
    // `list` / `sinks`, of which `sinks` is itself the bundle for the literal-level
    // accumulators).  There is exactly ONE call site, so a further struct would be packed
    // once and unpacked once and name nothing that these parameters do not — the same trade
    // `btree::range_cursors` records for its own list.
    #[allow(clippy::too_many_arguments)]
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn handle_field(
        &mut self,
        td_nr: u32,
        code: &mut Value,
        list: &mut Vec<Value>,
        field: &str,
        value: &mut Value,
        exp_tp: &Type,
        (value_at, shared): (Option<&Position>, bool),
    ) -> Option<Value> {
        let nr = self.data.attr(td_nr, field);
        let td = self.data.attr_type(td_nr, nr);
        // @PLN25 — how a value REACHES the field (a deep copy for a collection, a plain
        // store otherwise) follows the field's storage, which `Optional(τ)` shares with τ.
        // The sibling classification in `parse_object_field` peels the same way; the
        // nullability checks at the bottom of this function keep `td` itself.
        let td_base = td.base().clone();
        if Self::is_untyped_empty_literal(value, exp_tp) && self.refuses_empty_vector(&td) {
            return None;
        }
        // @PLN25 — null-source convert: a nullable struct SOURCE (a call / variable
        // of type `Reference(S)`, possibly the null sentinel) assigned to a synthetic
        // `__nullable<S>` field.  Build the `Some` variant from the source when
        // present (discriminant 2 + per-field copy at the Some offsets); leave the
        // zero-init (discriminant 0 = null) when the source is null — NEVER
        // OpCopyRecord a null source (the crash the representation retires).  An
        // inline `S{…}` literal already took the Some-construction path in parse_var,
        // so this fires only for an expression source.
        // loft#896 — a LITERAL `null` in the constructor (`H { maybe: null }`).  The source is
        // null at COMPILE time, so there is nothing to test at runtime and no source record to
        // copy: write the absent discriminant directly, exactly as `obj.f = null` does.
        // Without this the field-store convert reached `Null` against `__nullable<S>` and
        // refused the one spelling the declaration exists to allow.  The value is in
        // `found_fields`, so `object_init` will not also default it.
        if !self.first_pass
            && matches!(value.unspan(), Value::Null)
            && let Type::Enum(syn, true, _) = &td
            && self.data.def(*syn).name.starts_with("__nullable<")
        {
            let syn = *syn;
            let enum_kt = i32::from(self.data.def(syn).known_type());
            let item_pos = i32::from(
                self.database
                    .position(self.data.def(td_nr).known_type(), field),
            );
            let field_ref = self.cl(
                "OpGetField",
                &[code.clone(), Value::Int(item_pos), Value::Int(enum_kt)],
            );
            let clear = self.build_nullable_set_null(syn, field_ref);
            list.push(clear);
            return None;
        }
        // `@FR-L-Null` — a literal `null` into a USER struct-enum field (`Box { s: null }`
        // where `s: Shape?`).  The sibling arm above answers it for the synthetic
        // `__nullable<S>`, whose absence is a discriminant; a user struct-enum has no
        // discriminant of its own in an inline slot — the slot IS a four-byte record
        // pointer, and `0` is what absent means there (it is what the field prime writes,
        // and what every keyed-collection and enum-big field starts as).
        //
        // Left to the generic path this emitted `OpCopyRecord(<the null>, <the field>)`:
        // a record COPY of the null's own record into the slot, which is not how absence
        // is spelled in four bytes.  Nothing observed it, because the null TEST for the
        // type was refused — so the write had never been right and could not be seen.
        // Write the pointer directly, the same shape and the same reason as the arm above.
        // A DENSE `JsonValue` field is the one exception: its null is `JNull` (`@FR-D-Json`), which
        // the store face builds.
        if !self.first_pass
            && self.is_null_source(value)
            && let Type::Enum(syn, true, _) = &td_base
            && !self.data.def(*syn).name.starts_with("__nullable<")
            && (self.data.def(*syn).name != "JsonValue" || td.is_optional())
        {
            let item_pos = i32::from(
                self.database
                    .position(self.data.def(td_nr).known_type(), field),
            );
            list.push(self.cl(
                "OpSetInt4",
                &[code.clone(), Value::Int(item_pos), Value::Int(0)],
            ));
            return None;
        }
        // The source's own spelling decides nothing here: `S?`, a bare `S` and a bare `null`
        // all name the same dense payload, and `needs_nullable_wrap` is the one place that
        // knows it.  Asking for `Reference(S)` by hand instead missed the `Optional(Reference)`
        // spelling entirely — every value a function RETURNS as `S?`, and every local declared
        // `S?` — so the dense record went in untagged: the first field became the
        // discriminant, `s.a` answered `s.b`, and a runtime null overwrote nothing at all.
        if !self.first_pass
            && let Type::Enum(syn, true, _) = td.base()
            && self.needs_nullable_wrap(*syn, exp_tp)
        {
            let syn = *syn;
            let enum_kt = i32::from(self.data.def(syn).known_type());
            let item_pos = i32::from(
                self.database
                    .position(self.data.def(td_nr).known_type(), field),
            );
            let field_ref = self.cl(
                "OpGetField",
                &[code.clone(), Value::Int(item_pos), Value::Int(enum_kt)],
            );
            let write = self.emit_nullable_slot_write(syn, &field_ref, value.clone(), false);
            list.extend(write);
            return None;
        }
        if crate::parser::vectors::is_collection(&td_base) {
            // loft#917 — `H { xs: null }` on a field declared `?`.  The header prime in
            // `parse_object` has already zeroed the slot, and zero is the EMPTY collection;
            // leaving it there is what made `xs: null` and `xs: []` byte-identical and
            // `xs == null` answer false forever.  Write the reserved absent id over it.
            //
            // The sibling of the `__nullable<S>` arm above, which does the same job for a
            // nullable STRUCT field (loft#896) — same question, different storage.  Gated on
            // the declared `?` for the reason given at `clear_vector_field_as`: without one,
            // the field's own type says it can never be absent.
            if !self.first_pass && matches!(td, Type::Optional(_)) && self.is_null_source(value) {
                let item_pos = i32::from(
                    self.database
                        .position(self.data.def(td_nr).known_type(), field),
                );
                let mark = self.mark_collection_absent(code, item_pos);
                list.push(mark);
                return None;
            }
            // Issue #120: for vector fields assigned from a bare variable
            // (e.g. `BigBox { data: d }`), parse_operators overwrites the
            // field ref with Var(d) — no copy operation is generated.
            // Emit OpAppendVector to deep-copy the source vector into the
            // struct's field so the data is independent of the source store.
            //
            // @FR-N-Store — this lowering never reaches `convert`, so it asks for itself:
            // `H { f: w[i] }` with `w[i]: vector<integer>?` was the one struct-field write
            // that said nothing.
            self.n_store_violation(exp_tp, &td, "the field", value_at);
            // Asked before the ways a value is lowered part: a record literal comes as an insert
            // list, as a list literal does.
            if !self.first_pass
                && crate::parser::vectors::is_keyed(&td_base)
                && !matches!(value, Value::Null)
                && !self.keyed_field_takes(&td, exp_tp)
            {
                self.field_store_refusal(exp_tp, &td, None);
            }
            // The same holds for any non-Insert vector-typed
            // expression (e.g. `C { v: build() }` where `build` returns a
            // vector).  Before this was a plain push, which left the field
            // uninitialised.
            if let Type::Vector(ref content, _) = td_base {
                if !self.first_pass && !matches!(value, Value::Insert(_) | Value::Null) {
                    // loft#1072 — the literal and the assignment accept the same values, so
                    // they refuse the same ones.  The bulk copy below strides by the FIELD's
                    // element, so a vector whose element storage differs — a range-typed
                    // comprehension's `vector<integer(-6, 6)>`, an integer vector into a
                    // `vector<float>` field — was copied at the wrong width and read back as
                    // garbage here, where `g.c = v` refuses it.
                    if self.field_store_mismatch("=", u16::MAX, &td, exp_tp) {
                        self.field_store_refusal(exp_tp, &td, None);
                    }
                    let pos = self
                        .database
                        .position(self.data.def(td_nr).known_type(), field);
                    // `vector_of` consults
                    // `Data::narrow_vector_content` and registers a
                    // narrow element type when the content is a narrow
                    // alias (i32, u8).  `elem_tp` is the narrow type
                    // (Parts::Byte / Parts::Int) when applicable.
                    let vec_tp = self.vector_of(content);
                    // #628 — `elem_tp` is the store type of ONE element: the stride
                    // `vector_add` copies by.  For a NESTED `vector<vector<T>>` field
                    // that element is the inner vector's own 4-byte handle row; for a
                    // scalar or narrow-scalar field it is that scalar's row.
                    // `append_elem_tp` derives both from the one shared resolver, the
                    // same id the `+=` append and the literal build pass to
                    // `record_new` — a separately re-derived id is how the copy came
                    // to stride 8 bytes over 4-byte handles, giving `Bag { a: v }` the
                    // right OUTER length with every inner row empty, and a SIGSEGV
                    // once the struct carried three such fields.
                    let elem_tp = self.append_elem_tp(content) as u16;
                    let field_ref = self.cl(
                        "OpGetField",
                        &[
                            code.clone(),
                            Value::Int(i32::from(pos)),
                            Value::Int(i32::from(vec_tp)),
                        ],
                    );
                    // A field declared `?` takes the whole-value REPLACE, which leaves it
                    // absent when the source is — `H { xs: w }` with `w` null read back `[]`
                    // (the `o.xs = w` assignment's twin in `expressions.rs`).
                    let whole = if matches!(td, Type::Optional(_)) {
                        "OpReplaceVector"
                    } else {
                        "OpAppendVector"
                    };
                    // `@FR-R-Place` — "the buffer IS the place": the literal's field exists (the
                    // header prime wrote its empty handle) and a call that fills its buffer is
                    // handed the field itself, so the result is built where it lives and the
                    // bulk copy, with the buffer's mint and free, is gone.  The assignment's
                    // twin is `buffer_is_the_place`; a `?` field keeps the replace, which is
                    // what leaves it absent.
                    // A callee one of whose exits answers a constant or a parameter is placed
                    // too, its answer copied in when it is not the field (`place_answer_copy`).
                    // A field that holds the records another member of its group was given
                    // (`shared`) is appended to: a callee starts its buffer empty.
                    if whole == "OpAppendVector"
                        && !shared
                        && let Some((vr, foreign)) = self.place_buffer_of(&field_ref, value)
                    {
                        self.vars.mark_inline_ref(vr);
                        self.vars.set_skip_free(vr);
                        list.push(v_set(vr, field_ref.clone()));
                        if foreign {
                            let elem = Value::Int(i32::from(elem_tp));
                            list.extend(self.place_answer_copy(&field_ref, value, vr, &elem));
                        } else {
                            list.push(value.clone());
                        }
                        return Some(field_ref);
                    }
                    list.push(self.cl(
                        whole,
                        &[
                            field_ref.clone(),
                            value.clone(),
                            Value::Int(i32::from(elem_tp)),
                        ],
                    ));
                    // loft#1266 — this bulk write owes its linked group the maintenance it
                    // skips.  A record joining a group one at a time reaches
                    // `Stores::record_finish`, which walks `other_indexes` and puts it in
                    // every member; `OpAppendVector` moves them in bulk and reaches none of
                    // it, so the keyed views stayed empty while the vector held everything —
                    // `len` answering `0` and a lookup answering `null`, both legal readings
                    // of a group that is simply empty.  The assignment and append spellings
                    // gained this in loft#1152; the constructor is their sibling.
                    //
                    // Recorded rather than emitted: a member later in the literal may add records
                    // to the vector, and one walk at the end indexes them all.
                    return Some(field_ref);
                }
                list.push(value.clone());
                // A literal or a `[for …]` built in the field: a part of it that came in bulk owes
                // the group the same (`@FR-Col-Group`).
                if !self.first_pass
                    && let Value::Insert(ops) = &*value
                {
                    let known = self.data.def(td_nr).known_type();
                    let pos = self.database.position(known, field);
                    if !self.database.keyed_group_members(known, pos).is_empty() {
                        let vec_tp = i32::from(self.vector_of(content));
                        let at = Value::Int(i32::from(pos));
                        let to = self.cl("OpGetField", &[code.clone(), at, Value::Int(vec_tp)]);
                        if ops.iter().any(|op| self.writes_in_bulk(op, &to)) {
                            return Some(to);
                        }
                    }
                }
            } else if let Some(kt) = self.keyed_field_kt(&td_base)
                && !self.first_pass
                && !matches!(value, Value::Insert(_) | Value::Null)
            {
                // A keyed-collection field (hash/sorted/index)
                // initialised from an EXPRESSION (`F{ h: build() }` /
                // `F{ h: c }`) must be DEEP-COPIED into the field, exactly
                // like the Vector branch above deep-copies via OpAppendVector.
                // Before this it fell to the bare `list.push(value)` below,
                // which left the field empty (the value's result was dropped)
                // and leaked a call source's store.  `OpReplaceKeyed(src,
                // field_ref, kt)` = remove_claims(field) (no-op on the
                // zero-inited field) + copy_claims(src, field) — the same
                // deep-copy that runs when a struct with a keyed field is
                // copied.  The `0x8000` bit frees a fresh-storage call source.
                // An empty/literal `[]` keeps the bare push (field stays
                // empty — correct).  Radix is excluded by `keyed_field_kt`
                // (copy_claims panics for it).
                let pos = self
                    .database
                    .position(self.data.def(td_nr).known_type(), field);
                let field_ref = self.cl(
                    "OpGetField",
                    &[
                        code.clone(),
                        Value::Int(i32::from(pos)),
                        Value::Int(i32::from(kt)),
                    ],
                );
                let tp_val = if self.call_gives_away_its_store(value) {
                    i32::from(kt) | 0x8000
                } else {
                    i32::from(kt)
                };
                // loft#1266 — ask what the SOURCE is, the same question the field
                // ASSIGNMENT and the two append sites ask (`is_keyed` in
                // `parse_assign_op_inner` / `parse_assign_op`).  This one did not, so a
                // plain `vector<E>` reached `OpReplaceKeyed`, which hands the source to
                // `copy_claims` under the DESTINATION's type and walks a vector's storage
                // as if it were a hash / index / trie: `hash` found nothing, `index` and
                // `trie` found one node, and only `sorted` came out right — because a
                // sorted's own storage IS a sequential vector.  `H { a: rows() }` and
                // `h.a = rows()` name the same records, so the constructor owes the same
                // answer the assignment gives, and `OpFillKeyed` is that answer: every
                // record placed by its own key through `record_finish`.
                //
                // No clear precedes it here, unlike the assignment site: the field's
                // header prime in `parse_object_field` has already zeroed the slot (and
                // `group_primed` zeroed the whole linked group's), so there is nothing in
                // the destination to replace.
                if crate::parser::vectors::is_keyed(exp_tp.peel_link()) {
                    // A member of a linked group is rewritten to the group's fill once the
                    // whole body is read (`group_keyed_member_writes`).
                    list.push(self.cl(
                        "OpReplaceKeyed",
                        &[value.clone(), field_ref, Value::Int(tp_val)],
                    ));
                } else {
                    let parent_ty = Type::Reference(td_nr, crate::data::Deps::none());
                    let fill = self.fill_keyed_op(&field_ref, &parent_ty, kt, tp_val, value, 0);
                    list.push(fill);
                }
            } else {
                list.push(value.clone());
            }
        } else if let Value::Insert(ops) = value {
            for o in ops {
                list.push(o.clone());
            }
        } else {
            // When pass-1 sees an Unknown value being assigned
            // to a typed field, suppress the diagnostic.  Unknown
            // values in pass-1 almost always come from a forward fn
            // ref whose return type hasn't been registered yet;
            // pass-2 re-runs this check with all defs visible and
            // fires the diagnostic for any GENUINE mismatch.  Mirrors
            // the pass-1 tolerance in `field()` / `parse_index()`
            // (same architectural fix:
            // pass-1 mustn't emit errors pass-2 will naturally
            // resolve).  `set_field_no_check` still runs so codegen
            // stays consistent with pass-2.
            //
            // loft#661 — the same tolerance is owed to the FIELD side.  A field
            // declared with a type defined LATER in the file holds a
            // `Type::Unknown(stub)` for all of pass 1: `parse_field` stores the
            // type on pass 1 only, and stubs are not bound to their real defs
            // until `actual_types_deferred` runs at the END of that pass.  So a
            // correct `S { f: t }` compared `ref(T)` against `unknown(N)` here,
            // errored, and that pass-1 error ABORTED the run before pass 2 —
            // which re-checks against the resolved type and passes.  Two
            // mutually-referential types cannot dodge this by reordering:
            // whichever is declared first names the other before it exists.
            // loft#944 — `is_unknown()` answers for a bare `Unknown` (and a vector of one),
            // not for an unresolved member nested inside a wrapper, so a tuple FIELD
            // (`struct W { t: (integer, Q) }` with `Q` below) slipped past this very guard
            // and aborted in pass 1 with `(integer, unknown(0))` vs `(integer, unknown(708))`
            // — one type printed twice, because both spellings render the unresolved member
            // the same way.  Ask the recursive question the guard always meant.
            if !self.first_pass
                || !(crate::data::Data::type_has_unresolved(exp_tp)
                    || crate::data::Data::type_has_unresolved(&td))
            {
                // A constant that lands on a nullable narrow field's null code is refused
                // by the store face (`nullable_narrow_constant_refusal`, loft#1796).
                if !self.convert_store(value, exp_tp, &td, "the field", value_at) {
                    // @FR-N-Store is asked inside the store face; this arm is the plain
                    // type mismatch.
                    // Plan-07 phase 6 (partial) — name the value side first
                    // ("cannot assign <got> to <expected>"), the field-type
                    // side last.  Old shape "Cannot write {field_type} on
                    // field {S}.{f}:{value_type}" used a colon that read
                    // as "field declared as <value_type>" — backwards.
                    // A function type is rendered as the author spells it (`fn(const T)`), since
                    // the `const` of a parameter can be the whole difference (loft#1540).
                    let named = format!("{}.{field}", self.data.def(td_nr).name());
                    self.field_store_refusal(exp_tp, &td, Some(&named));
                }
            }
            let mut write = self.set_field_no_check(td_nr, nr, 0, code.clone(), value.clone());
            // A struct built apart and copied over a member releases the closures of the one it
            // replaces.
            if self.fn_field_displaces
                && crate::keys::field_write_release()
                && self.captures_only_lists(value)
                && let copy = self.data.def_nr("OpCopyRecord")
                && let Value::Call(d, args) = write.unspan_mut()
                && *d == copy
                && let [_, place, _] = args.as_mut_slice()
            {
                *place = self.release_displaced_closures(place, exp_tp);
            }
            list.push(write);
        }
        None
    }

    pub(crate) fn parse_enum_field(
        &mut self,
        list: &mut Vec<Value>,
        into: Value,
        d_nr: u32,
        pos: u16,
        enum_nr: u8,
    ) {
        let e_nr = self
            .data
            .def_nr(&self.data.def(d_nr).attributes()[enum_nr as usize - 1].name);
        let tp = self.data.def(e_nr).returned().clone();
        let v = self.create_unique("enum", &tp);
        let mut cd = if pos != 0 {
            list.push(v_set(
                v,
                self.cl("OpGetField", &[into, Value::Int(i32::from(pos))]),
            ));
            Value::Var(v)
        } else {
            into.clone()
        };
        self.parse_object(e_nr, &mut cd);
        if let Value::Insert(ls) = &cd {
            for l in ls {
                list.push(l.clone());
            }
        }
    }
}

pub(crate) fn collection_groups_of(
    data: &crate::data::Data,
    td_nr: u32,
) -> Vec<(u32, Vec<GroupMember>)> {
    let mut groups: Vec<(u32, Vec<GroupMember>)> = Vec::new();
    for a_nr in 0..data.attributes(td_nr) {
        let tp = data.attr_type(td_nr, a_nr);
        let Some(elem) = Parser::collection_element_of(&tp) else {
            continue;
        };
        let entry = GroupMember {
            a_nr,
            name: data.attr_name(td_nr, a_nr),
            keyed: Parser::is_keyed_collection_of(&tp),
        };
        match groups.iter_mut().find(|(e, _)| *e == elem) {
            Some((_, members)) => members.push(entry),
            None => groups.push((elem, vec![entry])),
        }
    }
    groups.retain(|(_, m)| m.len() >= 2 && m.iter().any(|x| x.keyed));
    groups
}

/// `@FR-R-Demote` — the demote is the one op `OpDemoteRec`; `LOFT_NO_DIRECT_DEMOTE=1` keeps the
/// five-op form it replaces.
pub(crate) fn direct_demote() -> bool {
    !crate::env_once!(std::env::var("LOFT_NO_DIRECT_DEMOTE").is_ok_and(|v| v != "0"))
}

/// `@FR-N-Guard` — the type a read of a name proven present has: `τ?` reads as `τ`, and a `&`
/// parameter or link `&τ?` as `&τ` (the `&` records the route, the proof is about the value).
fn proven_present(t: &Type) -> Type {
    match t.base() {
        Type::RefVar(inner) => Type::RefVar(Box::new(inner.base().clone())),
        other => other.clone(),
    }
}
