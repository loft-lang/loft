// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

use super::variant_types::TypePlace;
use super::{
    Argument, DefType, FieldTable, Function, HashMap, HashSet, IntegerSpec, Level, Link, Parser,
    Position, ToString, Type, Value, complete_definition, diagnostic_format, is_camel, is_lower,
    is_op, is_upper, rename, v_block, v_if,
};
use crate::data::AliasFact;
use crate::data::STAND_IN;
use crate::variables::VarName;

/// What a synthesised dispatcher (@F20) hands to the arm it calls.
///
/// Two halves, because they reach different arms.  A VISIBLE parameter is one the author wrote
/// and every implementation shares — the refusal in `create_enum_dispatch_fn` guarantees that —
/// so every arm gets it.  A HIDDEN one is the compiler's own work buffer, given per
/// IMPLEMENTATION to a body that needs somewhere to build its result, so only an arm that
/// declares one may be handed it (loft#1430).
#[derive(Default)]
pub(crate) struct ForwardedArgs {
    visible: Vec<Value>,
    visible_types: Vec<Type>,
    hidden: Vec<Value>,
    hidden_types: Vec<Type>,
}

/// `@FR-F-Default-Field` — what fills a struct field at a construction that omits it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fill {
    /// Nothing: the construction writes it, or it holds its null.
    Written,
    /// Its `= e` or `init(e)`, in declaration order.
    Default,
    /// Not filled: its `computed(e)` is replayed at each read.
    Computed,
}

/// One field of a struct declaration, as `check_default_order` reads it.
struct FieldFill {
    name: String,
    at: Position,
    fill: Fill,
    /// The fields its expression reads through `$`.
    reads: Vec<String>,
    /// Whether its expression uses `$` whole (passed on, or a method's receiver).
    whole: bool,
}

/// `@FR-F-Default-Field` — the fields of one declaration, a struct's or a variant's, in order.
#[derive(Default)]
struct FieldFills {
    fills: Vec<FieldFill>,
}

/// `@FR-F-Default-Field` — a stored default that reads a field declared further down: read once
/// every field of the declaration is known.
pub(crate) struct LateDefault {
    field: String,
    a_type: Type,
    /// Its first token.
    value: crate::lexer::Link,
}

impl Parser {
    /// A keyed collection whose key field is the wrong TYPE for its kind is refused at
    /// DECLARATION, naming the kind that does key on it (`@FR-Col-Spatial`, `@FR-Col-Trie`).
    ///
    /// `spatial` interleaves its axes into a Morton code, which is a numeric
    /// operation; a `text` key produced a collection that compiled, counted right,
    /// and then answered NULL for a key just inserted — indistinguishable from
    /// "not found" at the call site, which is the shape that reaches production. A
    /// `trie` walks one key's BYTES, so a numeric key is the mirror of the same
    /// mistake.
    ///
    /// Pass 2 only: pass 1 has an incomplete definition table by construction, so a
    /// key whose element type is declared further down the file would read as
    /// unknown there (`@FR-F-Order`).
    fn check_key_is_text(&mut self, content: u32, field: &str, want_text: bool) {
        if self.first_pass {
            return;
        }
        let el = crate::typedef::key_bearing_def(&self.data, content);
        let a_nr = self.data.attr(el, field);
        if a_nr == usize::MAX {
            return; // an unknown field name is reported by the layout pass
        }
        let tp = self.data.attr_type(el, a_nr);
        // @FR-L-Null — the KIND question peels, because `text?` is a text in the same four
        // bytes.  Asked bare it read as "not a text", which let a `text?` take a `spatial`
        // AXIS' place: accepted, iterating its records, and answering null for a point just
        // inserted.
        let is_text = matches!(tp.base(), Type::Text(_));
        // @FR-Col-Spatial — nullability is its own answer for a spatial: it interleaves
        // integer-NOT-NULL coordinates, and an absent one has no position on the curve.  A trie
        // asks nothing here: it files an absent key in the slot ahead of its tree, first in a
        // walk and in no prefix slice (`@FR-Col-Trie`), as the VALUE-keyed kinds
        // hold one like any other value.
        if !want_text && matches!(tp, Type::Optional(_)) {
            let shown = tp.source_name(&self.data);
            diagnostic!(
                self.lexer,
                Level::Error,
                "a spatial index interleaves its axes into a Morton code, and the axis \
                 `{field}` is `{shown}` — an absent coordinate has no position on the \
                 curve; declare it `integer`, or key on the VALUE with `sorted` / `index`, \
                 which order an absent key before every present one"
            );
            return;
        }
        // @FR-Col-Spatial — an axis is an integer-not-null coordinate.  A float or single axis
        // was accepted and then encoded so that a point lookup missed the collection's own
        // records, and a float box query did not compile on `--native`.
        if !want_text && !is_text && !matches!(tp.base(), Type::Integer(_)) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "a spatial index interleaves integer coordinates into a Morton code, and the \
                 axis `{field}` is `{}` — store the coordinate as an integer in a unit fine \
                 enough for it (millimetres, not metres), or key on the VALUE with `sorted` / \
                 `index`",
                tp.source_name(&self.data)
            );
            return;
        }
        if is_text == want_text {
            return;
        }
        if want_text {
            // A TUPLE key gets its own advice: `sorted` / `index` / `hash` take one, so the
            // fix is the collection kind, not the field.  The generic line would send the
            // author to `spatial<…>` "for coordinates" or to "order on a number", neither of
            // which describes a `(text, text)`.
            if matches!(tp, Type::Tuple(_)) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a trie keys on the BYTES of ONE text field, and `{field}` is {} — a \
                     tuple key needs `sorted<…>` / `index<…>` (ordered lexicographically, \
                     element by element) or `hash<…>` (exact lookup)",
                    tp.source_name(&self.data)
                );
                return;
            }
            diagnostic!(
                self.lexer,
                Level::Error,
                "a trie keys on the BYTES of a text field, and `{field}` is {} — use \
                 `spatial<…>` for coordinates, or `sorted<…>` / `index<…>` to order on a \
                 number",
                tp.source_name(&self.data)
            );
        } else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "a spatial index interleaves its axes into a Morton code, which needs \
                 numbers, and `{field}` is text — use `trie<{}[{field}]>`, which keys on \
                 text and answers a prefix",
                self.data.def(content).name()
            );
        }
    }

    /// @FR-Col-Key — a key field of a `hash` / `sorted` / `index` has an
    /// immutable VALUE type, refused at the declaration otherwise: "structs are mutable and
    /// keys are not" (owner).  Pass 2 only, for `check_key_is_text`'s reason.
    fn check_key_is_value(&mut self, content: u32, field: &str, kind: &str) {
        if self.first_pass {
            return;
        }
        let el = crate::typedef::key_bearing_def(&self.data, content);
        let a_nr = self.data.attr(el, field);
        if a_nr == usize::MAX {
            return; // an unknown field name is reported by the layout pass
        }
        let tp = self.data.attr_type(el, a_nr);
        let Some(part) = self.mutable_key_part(&tp) else {
            return;
        };
        let shown = self.key_type_name(&tp);
        let whole = if part == shown {
            String::new()
        } else {
            format!(" (its `{part}` part)")
        };
        diagnostic!(
            self.lexer,
            Level::Error,
            "the key field `{field}` of `{kind}<{rec}[…]>` is `{shown}`{whole}, and a key must be \
             an immutable value — structs are mutable and keys are not.\n  fix: key on a scalar \
             field the record carries — `{kind}<{rec}[ms]>` looked up by `d.ms` rather than by \
             `d`; a key may be a scalar, a plain enum, a tuple of those, or `?` of one — and \
             `?` of a refused type is refused with it (`Dt?` is a struct)",
            rec = self.data.def(content).name()
        );
    }

    /// The part of a key type that is not an immutable value, or `None` when the whole of it
    /// is one: a scalar, a plain enum (a discriminant with no fields), a tuple whose members
    /// all are, or `?` of one.  Every other type — a struct or value struct, an enum variant
    /// with fields, a vector or another collection, a reference, a function — is a record or a
    /// container whose content can change under a key, so the fallback answers it; a type
    /// still `Unknown` in pass 2 has its own report and is not judged here.
    fn mutable_key_part(&self, tp: &Type) -> Option<String> {
        match tp {
            Type::Optional(inner) => self.mutable_key_part(inner),
            Type::Integer(_)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Text(_)
            | Type::Enum(_, false, _)
            | Type::Unknown(_) => None,
            Type::Tuple(members) => members.iter().find_map(|m| self.mutable_key_part(m)),
            other => Some(self.key_type_name(other)),
        }
    }

    /// A key type as the author wrote it: a nullable struct is `S?`, never the synthetic
    /// `__nullable<S>` the field rewrite stores it as.
    fn key_type_name(&self, tp: &Type) -> String {
        self.data.nullable_struct_payload(tp).map_or_else(
            || tp.source_name(&self.data),
            |d| format!("{}?", self.data.def(d).name()),
        )
    }

    /// Consume an optional `not null` annotation, warning that it is deprecated.
    /// Returns `true` when it was present.
    ///
    /// @PLN25 F2: a type is non-null by DEFAULT now (`τ?` is the nullable form),
    /// so `not null` carries nothing — it stays parseable as an accepted no-op for
    /// back-compat, but every use gets a deprecation warning. That drives the
    /// warning-gate attrition (packages fail CI on the warning unless they carry
    /// `.allow_warnings`) toward the eventual hard "retired" error, which stays
    /// blocked on the registry republish. Warns once
    /// (pass 2 only) so a definition parsed in both passes reports a single note.
    fn has_deprecated_not_null(&mut self) -> bool {
        // loft#1003 — the annotation's own span, which the emit site did not have.  `not` and
        // `null` are two tokens with arbitrary whitespace between them, so the extent is read
        // from the cursor AFTER `null` rather than assumed to be eight characters.  A span
        // that crosses a line is left alone: the edit model is one line, and a `not\nnull` is
        // rare enough that prose is the honest answer there.
        let start = *self.lexer.peek_pos();
        if self.lexer.has_keyword("not") {
            // The start of `null` — taken before it is consumed, because `pos()` afterwards is
            // the scan cursor at the end of the token AFTER it (already past the closing `}`),
            // and a span measured to there deletes the rest of the declaration.
            let at_null = *self.lexer.peek_pos();
            self.lexer.token("null");
            if !self.first_pass && !crate::keys::env_set("LOFT_NO_HINT_NOT_NULL") {
                diagnostic!(
                    self.lexer,
                    Level::Advice,
                    code = "not-null-deprecated",
                    "`not null` is deprecated and has no effect — a type is non-null by default now"
                );
                // `null` is four characters, so the annotation ends exactly there — no
                // dependence on what follows it, and no trailing whitespace swallowed.
                let edit = (at_null.line == start.line && at_null.pos >= start.pos).then(|| {
                    crate::diagnostics::Edit {
                        line: start.line,
                        col: start.pos,
                        len: at_null.pos + 4 - start.pos,
                        text: String::new(),
                    }
                });
                self.lexer.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Mechanical,
                    title: "delete `not null`".to_string(),
                    condition: None,
                    edit,
                    concept: "struct records",
                    concept_ref: "@F12",
                });
                self.lexer.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Conditional,
                    title: "write `T?` instead".to_string(),
                    condition: Some("the type SHOULD allow null — `not null` was hiding that it already did not".to_string()),
                    edit: None,
                    concept: "nullable values",
                    concept_ref: "@F1",
                });
            }
            true
        } else {
            false
        }
    }

    /// `Disp-Exhaustive` over @F20's synthesised dispatcher (@PLN162, D-disp-1).  A call that
    /// reaches the dispatcher holds its receiver at the ENUM, so it is the `match` the
    /// dispatcher stands for, and a variant with no implementation is that `match` missing an
    /// arm: refused here, at the call, in `M-Exhaust`'s shape.  It used to be a warning at the
    /// variant's declaration and, at run time, the return type's empty value.  A set nothing
    /// calls through the enum — a method only one variant has — dispatches nothing and is
    /// complete as written.  The same call is refused when the implementations return
    /// different types: the dispatcher is one function with one return type, and an arm
    /// answering `text` beside one answering `integer` was read through the integer's frame on
    /// the interpreter and did not compile on `--native`.
    pub(crate) fn refuse_uncovered_variants(&mut self, dispatcher: u32) {
        let Some(Type::Enum(e_nr, true, _)) = self
            .data
            .def(dispatcher)
            .attributes
            .first()
            .map(|a| a.typedef.peel_link().clone())
        else {
            return;
        };
        let name = self.data.def(dispatcher).original_name().clone();
        let enum_name = self.data.def(e_nr).name.clone();
        // @FR-F-Recv — which variant an implementation is FOR is `receiver_def_nr`'s answer,
        // so a `self: V?` receiver counts as an implementation of `V`.
        let impls: Vec<(u32, u32)> = self
            .data
            .definitions
            .iter()
            .enumerate()
            .filter(|(_, d)| {
                d.def_type == DefType::Function
                    && d.synthetic.is_none()
                    && d.original_name().as_str() == name
            })
            .map(|(nr, _)| (nr as u32, self.data.receiver_def_nr(nr as u32)))
            .filter(|(_, v)| {
                *v != u32::MAX
                    && self.data.def(*v).def_type == DefType::EnumValue
                    && self.data.def(*v).parent == e_nr
            })
            .collect();
        let ret_key = |data: &crate::data::Data, d: u32| {
            let def = data.def(d);
            let p = if def.returned_ref {
                if def.returned_ref_param == u16::MAX {
                    0
                } else {
                    def.returned_ref_param
                }
            } else {
                u16::MAX
            };
            (data.key_identity(def.returned()), def.returned_ref, p)
        };
        if let Some(((first, _), rest)) = impls.split_first()
            && let Some((other, _)) = rest
                .iter()
                .find(|(d, _)| ret_key(&self.data, *d) != ret_key(&self.data, *first))
        {
            let shown = |data: &crate::data::Data, d: u32| {
                let def = data.def(d);
                let amp = if def.returned_ref && !matches!(def.returned().base(), Type::RefVar(_)) {
                    "&"
                } else {
                    ""
                };
                format!(
                    "{} -> {amp}{}",
                    data.overload_signature(&name, d),
                    def.returned().source_name(data)
                )
            };
            let (a, b) = (shown(&self.data, *first), shown(&self.data, *other));
            diagnostic!(
                self.lexer,
                Level::Error,
                "call of `{name}` on `{enum_name}` is decided by the runtime variant, but its implementations return different types — {a} and {b}; give them one return type, or call it on a value held at the variant"
            );
        }
        let implemented: HashSet<u32> = impls.iter().map(|(_, v)| *v).collect();
        let missing: Vec<String> = self
            .data
            .definitions
            .iter()
            .enumerate()
            .filter(|(v_nr, v)| {
                v.def_type == DefType::EnumValue
                    && v.parent == e_nr
                    && !implemented.contains(&(*v_nr as u32))
            })
            .map(|(_, v)| v.name.clone())
            .collect();
        if missing.is_empty() {
            return;
        }
        diagnostic!(
            self.lexer,
            Level::Error,
            "call of `{name}` on `{enum_name}` is not exhaustive — missing: {}; add `fn {name}(self: …)` for each missing variant, or a fallback `fn {name}(self: {enum_name})` that every variant without one reaches",
            missing.join(", ")
        );
    }

    /// `Disp-Specific` / `Disp-Fallback` (@PLN162): the definitions of one name whose first
    /// parameter is an enum or one of its variants are ONE overload set, however each is
    /// spelled.  `kind(self: Fireball)` beside `kind(self: Entity)` — or beside a free
    /// `kind(e: Entity)` — live under different keys, so nothing made them one: no bare
    /// dispatcher existed, a receiver held at the enum reached the enum-level definition
    /// whatever its runtime variant, and @F20 yielded to that definition.  The canonical
    /// `match` (`Disp-Match-Equiv`) takes the variant's arm and leaves the enum-level body as
    /// its `_`.  Joined once the file's definitions are all known and before @F20 asks whether
    /// a set owns its dispatch, so selection ranks the variant above the enum and
    /// `Disp-Dynamic` builds that `match` for an enum-held position.  A group with no
    /// enum-level member stays @F20's, whose dispatcher already IS the set's `match`.  A name
    /// another source holds as a set is not joined, exactly as `add_fn` does not join one.
    fn join_enum_lattice_sets(&mut self) {
        let source = self.data.source;
        // (name, enum) → (has an enum-level member, has a variant member, members)
        let mut groups: std::collections::BTreeMap<(String, u32), (bool, bool, Vec<u32>)> =
            std::collections::BTreeMap::new();
        for (d_nr, d) in self.data.definitions.iter().enumerate() {
            if d.def_type != DefType::Function
                || d.source != source
                || d.synthetic.is_some()
                || crate::file_access::is_stdlib_source(d.position.file.as_str())
            {
                continue;
            }
            let Some(first) = d.attributes.iter().find(|a| !a.hidden) else {
                continue;
            };
            let recv_base = match first.typedef.base() {
                Type::RefVar(inner) => inner.base(),
                other => other,
            };
            let (e_nr, at_enum) = match recv_base {
                Type::Enum(e, true, _) => (*e, true),
                Type::Reference(v, _) if self.data.def(*v).def_type == DefType::EnumValue => {
                    (self.data.def(*v).parent, false)
                }
                _ => continue,
            };
            let group = groups.entry((d.original_name().clone(), e_nr)).or_default();
            if at_enum {
                group.0 = true;
            } else {
                group.1 = true;
            }
            group.2.push(d_nr as u32);
        }
        for ((name, e_nr), (at_enum, at_variant, members)) in groups {
            // A set that dispatches PAST its receiver is one set over the whole enum too: a
            // variant whose only definition collided with none (`hits(self: Rect, b: Circle)`
            // beside two on `Circle`) stayed a lone method outside it, so the set's
            // dispatcher named that variant's pairs uncovered and listed the rest as all
            // that was declared (`@FR-Disp-Dynamic`).
            let set = self.data.overload_routines(&name);
            if !(at_variant && (at_enum || self.data.dispatches_past_receiver(&set, e_nr))) {
                continue;
            }
            let main = self.data.def_nr(&name);
            if main != u32::MAX
                && (self.data.def(main).def_type != DefType::Dynamic
                    || self.data.def(main).source != source)
            {
                continue;
            }
            for member in members {
                self.data.admit_overload_set(&mut self.lexer, &name, member);
            }
        }
    }

    // @F20 — variant-based dynamic dispatch (synthesised enum dispatcher)
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn create_enum_dispatch_fn(&mut self, e_nr: u32, nrs: &[usize]) {
        let from_nr = nrs[0] as u32;
        let name = self.data.def(from_nr).original_name().clone();
        // The parameters the arms must SHARE are the ones a caller writes.  A hidden
        // attribute is the compiler's own — the `___acc_N` text accumulator a body that builds
        // its result in a branch is given, and the return buffer — and it is per
        // IMPLEMENTATION: an arm that needs one gets it from the call site like any other
        // callee.  Counted among the shared parameters, one implementation having an
        // accumulator its twin lacks drove `common` to 0 and the guard below then abandoned the
        // dispatcher with no diagnostic at all, so the call site failed as a FIELD read
        // (loft#1430).
        let visible = |data: &crate::data::Data, nr: u32| -> Vec<crate::data::Attribute> {
            data.def(nr)
                .attributes()
                .iter()
                .skip(1)
                .filter(|a| !a.hidden)
                .cloned()
                .collect()
        };
        let attrs = visible(&self.data, from_nr);
        let mut common = attrs.len();
        for nr in &nrs[1..] {
            let mut c = 0;
            for a in &visible(&self.data, *nr as u32) {
                for o in &attrs {
                    if a.name == o.name && a.typedef == o.typedef {
                        c += 1;
                    }
                }
            }
            if c < common {
                common = c;
            }
        }
        for nr in nrs {
            let extra = visible(&self.data, *nr as u32);
            if extra.len() > common {
                for a in &extra[common..] {
                    if a.value == Value::Null {
                        // An implementation with a REQUIRED parameter the others do not share:
                        // the dispatcher has nothing to pass for it, so there is no dispatcher
                        // to build.  Say so where the enum is declared rather than leaving the
                        // call site to fail as a field read (loft#1430).
                        let at = *self.data.def(*nr as u32).position();
                        diagnostic_at!(
                            self.lexer,
                            &at,
                            Level::Error,
                            "`{name}` cannot be dispatched on `{}`: this implementation takes \
                             `{}`, which the other variants' implementations do not, so a call \
                             through the enum has nothing to pass for it — give every \
                             implementation the same parameters, or a default",
                            self.data.def(e_nr).name(),
                            a.name
                        );
                        return;
                    }
                }
            }
        }
        let self_is_refvar = self
            .data
            .def(from_nr)
            .attributes()
            .first()
            .is_some_and(|a| matches!(a.typedef.base(), Type::RefVar(_)));
        let enum_tp = Type::Enum(e_nr, true, crate::data::Deps::none());
        // `@FR-Const-Value` (C124) — a dispatcher's parameter is `const` exactly when every
        // variant's implementation declares it so: the dispatcher hands what it is given to
        // one of them, so it may take a `const` value only where each of them may.
        let all_const = |data: &crate::data::Data, param: Option<&str>| {
            nrs.iter().all(|&nr| {
                let attrs = data.def(nr as u32).attributes();
                match param {
                    None => attrs.first().is_some_and(|a| a.value_const),
                    Some(n) => attrs
                        .iter()
                        .skip(1)
                        .any(|a| !a.hidden && a.name == n && a.value_const),
                }
            })
        };
        let mut args = Vec::new();
        args.push(Argument {
            name: "self".to_string(),
            typedef: if self_is_refvar {
                Type::RefVar(Box::new(enum_tp))
            } else {
                enum_tp
            },
            default: Value::Null,
            constant: all_const(&self.data, None),
            // Synthesized receiver — no `&` / `const` token in any source file to point at.
            ref_pos: (0, 0),
            const_pos: (0, 0),
            name_made: false,
        });
        for a in &attrs[..common] {
            args.push(Argument {
                name: a.name.clone(),
                typedef: a.typedef.clone(),
                default: a.value.clone(),
                constant: all_const(&self.data, Some(&a.name)),
                ref_pos: (0, 0),
                const_pos: (0, 0),
                name_made: a.name_made,
            });
        }
        // …and the HIDDEN attributes of whichever implementation has them.  The dispatcher
        // delivers the same return as its arms do, so it needs the same work buffers, and the
        // arms are called with the dispatcher's own — a variant call must write into the
        // buffer the caller allocated and not into a fresh work text with no stack slot.
        // Taken from the first implementation that carries any rather than from `nrs[0]`,
        // because a body that returns a LITERAL is given none while its branching twin is:
        // reading only the first left the arm that needed a destination without one, which
        // `--native` renders as `let _ret = ;` (loft#1430).
        // C23-R7 — the parameters from here on are the compiler's names.
        let first_hidden = args.len();
        if let Some(hidden) = nrs
            .iter()
            .map(|nr| {
                self.data
                    .def(*nr as u32)
                    .attributes()
                    .iter()
                    .skip(1)
                    .filter(|a| a.hidden)
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .find(|h| !h.is_empty())
        {
            for a in &hidden {
                // `@FR-F-Arity` — the dispatcher's own copy of a hidden buffer is a compiler
                // name (`__…`), which is how the forwarding below and the arity check read it
                // as the hidden slot.  An implementation's buffer can carry a USER name: a
                // returned text local promoted to the buffer keeps its own (`acc`), and
                // forwarded under it the buffer counted as one argument too many (loft#2780).
                let name = if a.label().starts_with("__") {
                    a.name.clone()
                } else {
                    format!("__{}", a.name)
                };
                args.push(Argument {
                    name,
                    typedef: a.typedef.clone(),
                    default: a.value.clone(),
                    constant: false,
                    ref_pos: (0, 0),
                    const_pos: (0, 0),
                    name_made: true,
                });
            }
        }
        let mut ret_ref = self.data.def(from_nr).returned_ref;
        let p_attr = if self.data.def(from_nr).returned_ref_param == u16::MAX {
            0
        } else {
            self.data.def(from_nr).returned_ref_param
        };
        let ret_mismatch = nrs.iter().skip(1).any(|&nr| {
            let def = self.data.def(nr as u32);
            let nr_p = if def.returned_ref_param == u16::MAX {
                0
            } else {
                def.returned_ref_param
            };
            self.data.key_identity(def.returned())
                != self.data.key_identity(self.data.def(from_nr).returned())
                || def.returned_ref != ret_ref
                || (ret_ref && nr_p != p_attr)
        });
        if ret_mismatch {
            ret_ref = false;
        }
        let ret_const = nrs
            .iter()
            .any(|&nr| self.data.def(nr as u32).returned_const);
        let fn_nr = self.data.add_fn(&mut self.lexer, &name, &args);
        // `add_fn` answers `u32::MAX` when it refused the definition, and it has already
        // said why. Indexing the definition table with that sentinel panicked the compiler
        // — an internal-compiler-error on a program whose only sin was a name two packages
        // share. The refusal itself is now unreachable from here, but a
        // sentinel is never an index: a synthesised function that was not created has
        // nothing left to fill in.
        if fn_nr == u32::MAX {
            return;
        }
        self.data.mark_synthetic(fn_nr, "enum_dispatcher");
        for attr in &mut self.data.definitions[fn_nr as usize].attributes[first_hidden..] {
            attr.name_made = true;
        }
        self.context = fn_nr;
        self.vars = Function::new(&name, self.data.def(from_nr).position().file.as_str());
        let mut returned = self.data.def(from_nr).returned().clone();
        if ret_ref && !matches!(returned.base(), Type::Tuple(_)) {
            returned = returned.rewrap_deps(&crate::data::Deps::attrs(vec![p_attr]));
        }
        // `@FR-O-Buffer` — the arms build their list in the buffer handed on to them, so the
        // answer is the caller's own buffer, as any function's that hands on such a call: read
        // as a store of the dispatcher's, the caller released the buffer and the answer
        // (`LOFT_NO_DISPATCH_DELIVERY=1`).
        if matches!(returned.base(), Type::Vector(..))
            && !crate::env_once!(std::env::var_os("LOFT_NO_DISPATCH_DELIVERY").is_some())
            && let Some(buffer) = args[first_hidden..]
                .iter()
                .position(|a| matches!(a.typedef.base(), Type::Vector(..)))
        {
            let at = (first_hidden + buffer) as u16;
            returned = returned.rewrap_deps(&crate::data::Deps::attrs(vec![at]));
        }
        self.data.set_returned(fn_nr, returned.clone());
        self.data.definitions[fn_nr as usize].returned_ref = ret_ref;
        self.data.definitions[fn_nr as usize].returned_const = ret_const;
        if ret_ref {
            self.data.definitions[fn_nr as usize].returned_ref_param = p_attr;
        }
        for (i, a) in args.iter().enumerate() {
            let kind = if i < first_hidden {
                crate::variables::NameKind::Written
            } else {
                crate::variables::NameKind::Made
            };
            let v_nr = self.create_var(crate::variables::VarName::new(&a.name, kind), &a.typedef);
            if v_nr != u16::MAX {
                self.vars.become_argument(v_nr);
            }
        }
        // Build forwarding args for extra (non-self) attributes (e.g. RefVar(Text) buffers).
        // Variant calls must write into the dispatcher's own text-buffer argument, not a
        // freshly-allocated work_text that has no stack slot yet.
        // Split, because the two halves are forwarded to DIFFERENT arms: a visible parameter
        // every implementation shares (the bail above guarantees it), a hidden buffer only to
        // the implementations that declare one.  Forwarded to all, an implementation whose body
        // returns a literal — and is therefore given no accumulator — is called with an
        // argument it does not have: *"Too many parameters for We.lab3"* (loft#1430).
        let mut forwarded = ForwardedArgs::default();
        for (i, a) in args.iter().enumerate().skip(1) {
            let kind = if i < first_hidden {
                crate::variables::NameKind::Written
            } else {
                crate::variables::NameKind::Made
            };
            let v = self.vars.var(crate::variables::VarName::new(&a.name, kind));
            if v == u16::MAX {
                continue;
            }
            if a.label().starts_with("__") {
                forwarded.hidden.push(Value::Var(v));
                forwarded.hidden_types.push(a.typedef.clone());
            } else {
                forwarded.visible.push(Value::Var(v));
                forwarded.visible_types.push(a.typedef.clone());
            }
        }
        let mut ls = Vec::new();
        if !ret_mismatch {
            let get_enum = self.cl("OpGetEnum", &[Value::Var(0), Value::Int(0)]);
            let get_int = self.cl("OpConvIntFromEnum", &[get_enum]);
            self.enum_numbers(nrs.to_vec(), &mut ls, &get_int, &forwarded);
        }
        // No-variant-matched fallback, which only an ABSENT receiver reaches: discriminant 0
        // is no variant, and an uncovered variant is refused (`Disp-Exhaustive`).  An explicit
        // `return`, not a bare tail — as the tail of a value-typed block a bare Null was
        // wrapped in `Str::new(<dispatch if>)` under --native.  And the returned
        // null is the TYPED one (`null_value`, what a user `return null` gets): the match
        // this dispatcher is answers null for an absent subject (@FR-M-Variant, the
        // nullable-subject paragraph), and an untyped `Value::Null` pushes nothing — the
        // interpreter returned stale eval-stack bytes and native `return 0`.
        let null = if ret_ref {
            let sentinel = self.cl("OpNullRefSentinel", &[]);
            if self.data.is_slot_place_return(self.context) {
                self.cl("OpSlotTag", &[sentinel])
            } else {
                sentinel
            }
        } else {
            self.null_value(&returned)
        };
        ls.push(Value::Return(Box::new(null)));
        self.data.bodies[fn_nr as usize].code = v_block(ls, returned, "dynamic_fn");
        self.data.set_body(self.context, self.vars.clone());
    }

    pub(crate) fn enum_fn(&mut self) {
        // A dispatcher takes the hidden buffers its arms' BODIES gave them, so it is built once
        // every body of the file is read: after the body sweep, never after the header sweep.
        if !self.first_pass || self.sweeping_headers() {
            return;
        }
        self.join_enum_lattice_sets();
        let mut todo = HashMap::new();
        let mut members: Vec<(u32, String)> = Vec::new();
        for (d_nr, d) in self.data.definitions.iter().enumerate() {
            // `@FR-F-Recv` — a function the program named: what the compiler made (a
            // lambda, the function of a default, the release of a variant that a placed
            // file's header brings) implements no method.
            if d.def_type != DefType::Function
                || d.attributes.is_empty()
                || d.made
                || d.is_compiler_written_fn()
                || self.data.is_synthesized_cascade(d_nr as u32)
            {
                continue;
            }
            // @FR-F-Recv — the receiver's base type names the variant, so both `self: V` and
            // `self: V?` are implementations of `V` and both belong in the dispatcher.
            let recv = self.data.receiver_def_nr(d_nr as u32);
            if recv != u32::MAX
                && matches!(self.data.def(recv).returned(), Type::Enum(_, true, _))
                && self
                    .data
                    .find_fn(u16::MAX, &d.original_name(), self.data.def(recv).returned())
                    == u32::MAX
                && let Type::Enum(e_nr, true, _) = self.data.def(recv).returned()
                // loft#850 — whether an enum already HAS this dispatcher is a fact about
                // the enum, so ask the enum. The `find_fn` test above searches the source
                // being parsed, while the scan it guards runs over EVERY definition in the
                // program: reaching a second package, it re-answered "no dispatcher" for
                // the first package's enum — whose dispatcher was filed under the first
                // package's source — and set out to synthesise a duplicate. `add_fn` then
                // refused it, correctly, and returned the sentinel that crashed the
                // compiler. A method lives in its type's own attribute table, which is
                // shared and source-independent, so it answers the same from anywhere.
                && self.data.attr(*e_nr, &d.original_name()) == usize::MAX
            {
                // @PLN162 — an overload set that receives the enum, or holds a FREE
                // definition, owns its dispatch: the enum-level definition is the author's
                // (`Disp-Fallback`), and a free overload is no method to hang a dispatcher on.
                // A `self` set that dispatches PAST its receiver owns it too, but it IS a
                // method, so the enum still carries its NAME — membership, which is what
                // brings `x.m(…)` to `select_method_def` and so to the set's own dispatcher
                // (@FR-F-Recv: both spellings resolve alike).
                // (The scan runs over every file's definitions: the set is the one `d`'s own file
                // names, as the enum's attribute above is asked of the enum.)
                let name = d.original_name().clone();
                let set = self.data.overload_routines_seen_by(d_nr as u32, &name);
                if self.data.overload_set_owns_dispatch(&set, *e_nr) {
                    if self.data.dispatches_past_receiver(&set, *e_nr)
                        && !set.iter().any(|r| self.data.def(*r).name.starts_with("f_"))
                        && !members.contains(&(*e_nr, name.clone()))
                    {
                        members.push((*e_nr, name));
                    }
                    continue;
                }
                // Keyed by the enum AND the method NAME: a dispatcher dispatches ONE method,
                // and `create_enum_dispatch_fn` names it after `nrs[0]`.  Keyed by the enum
                // alone, an enum with two methods per variant put both lists in one bucket, so
                // one method got a dispatcher named after whichever definition came first and
                // the other got none — its call site then failed as a FIELD read (*"field 'per'
                // of 'Ca' has no storage in that type's layout"*), and where the two lists'
                // attributes disagreed the shared bucket bailed and NEITHER was built
                // (`tests/scripts/05-enums.loft` had three `area` and three `describe`
                // implementations and no dispatcher for either).
                todo.entry((*e_nr, d.original_name().clone()))
                    .or_insert(vec![])
                    .push(d_nr);
            }
        }
        // Sorted, because a `HashMap`'s order is not stable across runs and the dispatchers are
        // emitted in the order they are created: an unsorted walk makes the generated Rust
        // differ between two builds of one program.
        let mut keys: Vec<(u32, String)> = todo.keys().cloned().collect();
        keys.sort();
        for key in keys {
            let nrs = self.one_implementation_per_variant(&todo[&key]);
            self.create_enum_dispatch_fn(key.0, &nrs);
        }
        // The slot carries the set's bare dispatcher, as a `both` name's does: the call
        // reaches it through `select_method_def`, which asks the set with the argument types.
        for (e_nr, name) in members {
            let main = self.data.def_nr(&name);
            if main == u32::MAX || self.data.attr(e_nr, &name) != usize::MAX {
                continue;
            }
            let a_nr = self
                .data
                .add_attribute(&mut self.lexer, e_nr, &name, Type::Routine(main));
            self.data.definitions[e_nr as usize].attributes[a_nr].mutable = false;
            self.data.definitions[e_nr as usize].attributes[a_nr].constant = true;
        }
    }

    /// One implementation per VARIANT, the way a direct call picks one.
    ///
    /// A variant may carry two overloads of a method — `self: V` and `self: V?` — and a call
    /// on a dense receiver takes the dense one (`find_fn`; the reverse declaration order is
    /// refused outright as a redefinition).  The dispatcher's arm must answer what that call
    /// answers, so the dense spelling wins here too, and the arm list keeps ONE def per
    /// discriminant rather than an unreachable second `if` on the same tag (@FR-F-Recv).
    fn one_implementation_per_variant(&self, nrs: &[usize]) -> Vec<usize> {
        let mut kept: Vec<usize> = Vec::with_capacity(nrs.len());
        for nr in nrs {
            let variant = self.data.receiver_def_nr(*nr as u32);
            let dense = !matches!(
                self.data.def(*nr as u32).attributes()[0].typedef,
                Type::Optional(_)
            );
            match kept
                .iter()
                .position(|k| self.data.receiver_def_nr(*k as u32) == variant)
            {
                Some(at) if dense => kept[at] = *nr,
                Some(_) => {}
                None => kept.push(*nr),
            }
        }
        kept
    }

    pub(crate) fn enum_numbers(
        &mut self,
        nrs: Vec<usize>,
        ls: &mut Vec<Value>,
        get_int: &Value,
        forwarded: &ForwardedArgs,
    ) {
        for nr in nrs {
            let d_nr = nr as u32;
            // @FR-F-Recv — the arm's discriminant comes from the variant the receiver names,
            // which a `self: V?` names exactly as `self: V` does.
            let a_nr = match self.data.receiver_def_nr(d_nr) {
                u32::MAX => 0,
                nr => nr,
            };
            let e_nr = if let Value::Enum(nr, _) = self.data.def(a_nr).attributes()[0].value {
                nr
            } else {
                0
            };
            let self_type = self.data.def(d_nr).attributes()[0].typedef.clone();
            let mut call_args = vec![Value::Var(0)];
            call_args.extend_from_slice(&forwarded.visible);
            let mut call_types = vec![self_type];
            call_types.extend_from_slice(&forwarded.visible_types);
            // The hidden buffers go only to an implementation that DECLARES them: a body
            // returning a literal has none, and handing it one is "Too many parameters".
            if self
                .data
                .def(d_nr)
                .attributes()
                .iter()
                .skip(1)
                .any(|a| a.hidden)
            {
                call_args.extend_from_slice(&forwarded.hidden);
                call_types.extend_from_slice(&forwarded.hidden_types);
            }
            let mut code = Value::Null;
            // `@FR-F-OneBody` — the arm calls the implementation it stands for.  Asked by name,
            // another package's variant of that name hid it, and the arm reached this
            // dispatcher itself (loft#3424).
            let call_tp = self.call_nr(&mut code, d_nr, &call_args, &call_types, true, &[], None);
            if self.data.def(self.context).returned_ref {
                let expected = self.data.def(self.context).returned().clone();
                let _ = self.prepare_place_return_expr(&mut code, &call_tp, &expected);
                if self.data.is_slot_place_return(self.context) {
                    self.lower_slot_return_leaf(&mut code, &expected);
                }
            }
            let ret_call = v_block(
                vec![Value::Return(Box::new(code.clone()))],
                Type::Void,
                "ret",
            );
            ls.push(v_if(
                self.cl("OpEqInt", &[get_int.clone(), Value::Int(i32::from(e_nr))]),
                ret_call,
                Value::Null,
            ));
        }
    }

    /// Parse the `{ Value { fields }, Value, ... }` body of an enum definition.
    /// Returns false if a fatal parse error occurred and parsing should stop.
    ///
    /// `@FR-F-Order` — an enum's variants are its first attributes, whatever the file declares
    /// above it: a variant's number is its place among them, and only a variant is retyped to
    /// the enum.  The header sweep reads a method's signature where it stands, so a method
    /// declared above its enum was registered on it first; it is set aside while the variants
    /// are declared and appended after them, where it lands when it is declared below.  The
    /// same holds for a variant's own fields, and a method on a variant declared above it.
    pub(crate) fn parse_enum_values(&mut self, d_nr: u32) -> bool {
        let mut aside = Vec::new();
        if self.first_pass {
            aside.push((d_nr, self.data.def(d_nr).attributes.clone()));
            self.data.clear_attributes(d_nr);
        }
        let ok = self.parse_enum_variants(d_nr, &mut aside);
        for (on, earlier) in aside {
            for a in earlier {
                let at = self
                    .data
                    .add_attribute(&mut self.lexer, on, &a.name, a.typedef.clone());
                self.data.definitions[on as usize].attributes[at] = a;
            }
        }
        ok
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn parse_enum_variants(
        &mut self,
        d_nr: u32,
        aside: &mut Vec<(u32, Vec<crate::data::Attribute>)>,
    ) -> bool {
        let mut nr: u8 = 0;
        loop {
            let Some(value_name) = self.lexer.has_identifier() else {
                diagnostic!(self.lexer, Level::Error, "Expect name in type definition");
                return false;
            };
            if !is_camel(&value_name) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Expect enum values to be in camel case style"
                );
            }
            // A positional payload (`Ok(a)`) is declined (@C89): a variant carries NAMED
            // fields, read as `e.field`.  Said by name, then the parenthesised list is skipped
            // so the rest of the enum still parses.
            if self.lexer.peek_token("(") {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a variant's payload is named fields — write `{value_name} {{ value: <type> }}` \
                     and read it as `e.value`; loft has no positional variants"
                );
                let mut depth = 0;
                loop {
                    if self.lexer.has_token("(") {
                        depth += 1;
                    } else if self.lexer.has_token(")") {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    } else if self.lexer.peek().has == crate::lexer::LexItem::None {
                        break;
                    } else {
                        self.lexer.cont();
                    }
                }
            }
            // `@FR-L-Enum` — a variant's name stands for one variant of its enum (loft#3447).
            if self.data.def(d_nr).attr_names.contains_key(&value_name) && self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Duplicate variant `{value_name}` in enum `{}`",
                    self.data.def(d_nr).name()
                );
                if self.lexer.has_token("{") {
                    self.skip_object_body();
                }
                if !self.lexer.has_token(",") || self.lexer.peek_token("}") {
                    break;
                }
                continue;
            }
            let v_nr = if self.first_pass {
                // A forward reference may already have left a stub under this name:
                // `Circle{ r: 2 }` written ABOVE `enum Shape { Circle { r: integer } }`
                // registers `Circle` speculatively (`objects.rs`, the `Name { … }` branch).
                // ADOPT that stub in place, exactly as `parse_struct` and the typedef path
                // do for a type name — adding a SECOND def under the same name leaves the
                // construction site still pointing at the stub, which pass 2 then reports
                // as `unknown type 'Circle'` even though the declaration is right there
                // (loft#1046).  A plain `struct` forward reference already worked for this
                // reason; the enum VARIANT was the one declaration kind that did not adopt.
                let mut existing = self.data.def_nr(&value_name);
                if self.release_unseen_stub(existing, &value_name) {
                    existing = u32::MAX;
                }
                let v = if existing != u32::MAX
                    && self.data.def_type(existing) == DefType::Unknown
                    && matches!(
                        self.data.definitions[existing as usize].returned,
                        Type::Unknown(_)
                    ) {
                    self.data.definitions[existing as usize].position = *self.lexer.pos();
                    self.data.definitions[existing as usize].def_type = DefType::EnumValue;
                    self.data.note_stub_adopted(existing);
                    aside.push((existing, self.data.def(existing).attributes.clone()));
                    self.data.clear_attributes(existing);
                    existing
                } else {
                    self.data
                        .add_def(&value_name, self.lexer.pos(), DefType::EnumValue)
                };
                self.data.set_parent(v, d_nr);
                v
            } else {
                // @PLN22 Phase 1 — the second-pass re-resolve goes through the
                // enum (d_nr) we are parsing via the variant_of chokepoint, not
                // the bare global def_nr.  Non-breaking while variants are still
                // globally keyed (the variant is a child of d_nr); required once
                // de-globalize lands (step 4), when def_nr no longer keys variants.
                self.data.variant_of(d_nr, &value_name)
            };
            if self.lexer.has_token("{") {
                if self.first_pass {
                    self.data.definitions[d_nr as usize].returned =
                        Type::Enum(d_nr, true, crate::data::Deps::none());
                    self.data
                        .set_returned(v_nr, Type::Enum(d_nr, true, crate::data::Deps::none()));
                    self.data.add_attribute(
                        &mut self.lexer,
                        d_nr,
                        &value_name,
                        Type::Enum(d_nr, true, crate::data::Deps::none()),
                    );
                    self.data.definitions[d_nr as usize].attributes[nr as usize].constant = true;
                    // Enum values start with 1 as 0 is de null/undefined value.
                    self.data
                        .set_attr_value(d_nr, nr as usize, Value::Enum(nr + 1, u16::MAX));
                    // Create an "enum" field inside the new structure
                    let e_attr = self.data.add_attribute(
                        &mut self.lexer,
                        v_nr,
                        "enum",
                        Type::Enum(
                            self.data.def_nr("enumerate"),
                            false,
                            crate::data::Deps::none(),
                        ),
                    );
                    // Enum values start with 1 as 0 is de null/undefined value.
                    self.data
                        .set_attr_value(v_nr, e_attr, Value::Enum(nr + 1, u16::MAX));
                }
                // Each variant field's NAME with its position, for a diagnostic about the
                // SHAPE of the declaration — see `advise_group_apart`.
                let mut field_at: Vec<(String, crate::lexer::Position)> = Vec::new();
                let mut fills = FieldFills::default();
                loop {
                    // @PLN35 — `#lexeme` marks the field carrying this token variant's surface
                    // text, so a bare literal in a slice pattern (`[ "fn", … ]`) matches against
                    // it.  It precedes the field name: `Keyword { #lexeme name: text }`.
                    let is_lexeme = self.lexer.has_token("#")
                        && match self.lexer.has_identifier().as_deref() {
                            Some("lexeme") => true,
                            other => {
                                if !self.first_pass {
                                    diagnostic!(
                                        self.lexer,
                                        Level::Error,
                                        "unknown field annotation `#{}` (expected `#lexeme`)",
                                        other.unwrap_or("")
                                    );
                                }
                                false
                            }
                        };
                    // @PLN187 (C140) — a variant field is private to its file, as a struct's is.
                    let is_pub = self.lexer.has_token("pub");
                    // @PLN40 — a variant field may also be `const` (write-once).
                    let is_const = self.has_const();
                    let field_pos = *self.lexer.peek_pos();
                    let Some(a_name) = self.lexer.has_identifier() else {
                        diagnostic!(self.lexer, Level::Error, "Expect attribute");
                        return true;
                    };
                    if self.first_pass && self.data.attr(v_nr, &a_name) != usize::MAX {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "field `{}` is already declared",
                            a_name
                        );
                    }
                    self.lexer.token(":");
                    field_at.push((a_name.clone(), field_pos));
                    self.parse_ordered_field(v_nr, &a_name, field_pos, &mut fills);
                    if is_lexeme {
                        let idx = self.data.attr(v_nr, &a_name);
                        if idx != usize::MAX {
                            self.data.definitions[v_nr as usize].attributes[idx].lexeme = true;
                        }
                    }
                    if is_pub {
                        self.mark_pub_field(v_nr, &a_name);
                    }
                    if is_const {
                        self.mark_const_field(v_nr, &a_name);
                    }
                    // accept trailing comma after the last field,
                    // matching struct parsing (line 1380).
                    if !self.lexer.has_token(",") || self.lexer.peek_token("}") {
                        break;
                    }
                }
                self.read_late_defaults(v_nr, &mut fills);
                self.lexer.token("}");
                // A struct-enum VARIANT holds fields like a struct, and `Stores::field` forms a
                // linked group inside one on the same terms (@FR-Col-Group).  Both halves of
                // that therefore belong here as well as in `parse_struct`: without the rewrite,
                // a keyed view beside a `vector<S?>` in a variant stayed dense and silently
                // built a second collection — all five kinds, the shape `parse_struct` was
                // fixed for one container kind over.
                self.link_shared_nullable_views(v_nr);
                self.advise_group_apart(v_nr, &field_at);
                self.advise_group_same_key(v_nr, &field_at);
                self.check_field_fills(&fills);
            } else if self.first_pass {
                self.data
                    .set_returned(v_nr, Type::Enum(d_nr, false, crate::data::Deps::none()));
                self.data.add_attribute(
                    &mut self.lexer,
                    d_nr,
                    &value_name,
                    Type::Enum(d_nr, false, crate::data::Deps::none()),
                );
                self.data.definitions[d_nr as usize].attributes[nr as usize].constant = true;
                // Enum values start with 1 as 0 is de null/undefined value.
                self.data
                    .set_attr_value(d_nr, nr as usize, Value::Enum(nr + 1, u16::MAX));
            } else if *self.data.def(d_nr).returned() != *self.data.def(v_nr).returned() {
                self.data.definitions[v_nr as usize].returned =
                    self.data.def(d_nr).returned().clone();
            }
            // accept trailing comma after the last variant,
            // matching the trailing-comma guard on the field-list loop above.
            if !self.lexer.has_token(",") || self.lexer.peek_token("}") {
                break;
            }
            // A plain enum is ONE BYTE and both ends of it are reserved: `0` is the
            // undefined value the variants are numbered away from (`nr + 1` below), and
            // `255` is the null sentinel every scalar type has
            // (`@FR-L-Enum`; `OpConvBoolFromEnum` = `@v1 != 255 && @v1
            // != 0`).  So the highest variant a program can READ BACK is `254`, and the
            // 254th variant is the last one.  The refusal has to come BEFORE the next
            // variant is numbered, because numbering it is what breaks: variant 255 takes
            // the null sentinel and answers `null` from a name that matched, and variant
            // 256 overflows the `u8` — an internal compiler error under debug assertions,
            // a wrap to the reserved `0` without them.
            if nr == 253 {
                // Reported at the 255th variant — the one refused — not after the comma that
                // closes the 254th.
                let at = *self.lexer.peek_pos();
                diagnostic_at!(
                    self.lexer,
                    &at,
                    Level::Error,
                    "Too many enum variants — an enum holds at most 254, because a variant is one byte and 0 and 255 are reserved"
                );
                // Skip the rest of the variant list rather than breaking out mid-name: the
                // caller's `token("}")` is standing at the next variant otherwise, and one
                // count mistake reported four diagnostics — the real one and three
                // `Expect token` cascades behind it.  The `}` is left for that caller.
                self.lexer.recover_to(&["}"]);
                break;
            }
            nr += 1;
        }
        // B2 fix: in a mixed-kind enum (some unit variants, some struct-
        // field variants), the unit variants processed *before* the
        // first struct variant got typed as Enum(d_nr, false, _) because
        // the parent enum had not yet been upgraded to struct-enum.
        // Sync both each variant's `returned` type and the parent's
        // per-variant attribute types to the final parent.returned so
        // pattern match / construction / return paths all see the same
        // struct-enum discriminator width.
        if self.first_pass {
            let parent_returned = self.data.def(d_nr).returned().clone();
            if matches!(parent_returned, Type::Enum(_, true, _)) {
                let num_variants = self.data.def(d_nr).attributes().len();
                for a_nr in 0..num_variants {
                    let v_name = self.data.def(d_nr).attributes()[a_nr].name.clone();
                    // This enum's own variant: the bare name is first-wins, and an earlier
                    // enum's variant of the same name (the stdlib's, in a REPL) is not ours.
                    let v_nr = self.data.variant_of(d_nr, &v_name);
                    if v_nr != u32::MAX {
                        self.data.definitions[v_nr as usize].returned = parent_returned.clone();
                        // `@FR-F-Order` — the tag is a variant's first attribute, so a variant
                        // without fields takes it here too: a method declared on it is an
                        // attribute as well, and every reader of the tag takes the first.
                        if self.data.attributes(v_nr) == 0 {
                            let e_attr = self.data.add_attribute(
                                &mut self.lexer,
                                v_nr,
                                "enum",
                                Type::Enum(
                                    self.data.def_nr("enumerate"),
                                    false,
                                    crate::data::Deps::none(),
                                ),
                            );
                            self.data.set_attr_value(
                                v_nr,
                                e_attr,
                                Value::Enum(a_nr as u8 + 1, u16::MAX),
                            );
                        }
                    }
                    self.data.definitions[d_nr as usize].attributes[a_nr].typedef =
                        parent_returned.clone();
                }
            }
        }
        true
    }

    /// @PLN22 Phase 2 — true if `name` resolves ONLY through the source-0 prelude
    /// fallback (a stdlib / wildcard-imported name) and is NOT present in the
    /// source being parsed — so a definition of it here SHADOWS the prelude one
    /// rather than being rejected as a redefinition; the shadowed one stays
    /// reachable via qualification (`std::E`).
    ///
    /// The membership test is by NAME against the current source's namespace
    /// (`source_nr(cur, name)`), NOT by the found def's physical `.source`: a
    /// cross-file forward-ref type (p173) lives physically in another file's
    /// source yet is imported INTO this source's namespace, so it must be filled,
    /// not shadowed.  Built-in type-keywords (`integer`, `vector`, … — the
    /// stdlib's `DefType::Type` at source 0) are NEVER shadowable (shadowing them
    /// would re-point the language's own types).  Every other prelude/import kind
    /// (const, struct, enum, library typedef) is shadowable.
    /// @C98 — `d_nr` is a forward-reference stub ANOTHER file left under `name`, bound here
    /// only because this file imports that one, while that file imports THIS one with a bare
    /// `use` — the qualifier alone — and no glob or by-name import that would carry `name`.
    /// Adopting it would resolve the other file's bare name to this declaration, which its
    /// own `use` says it does not import — and only when this file happens to load after it.
    /// Releases the imported binding so the declaration takes a definition of
    /// its own, and answers whether it did; the stub is then reported where it was written,
    /// with the import cure.
    ///
    /// A file with no `use` of this one at all keeps the adoption: that is a module naming
    /// a type its entry declares after pulling it in (loft#797, loft#801).
    fn release_unseen_stub(&mut self, d_nr: u32, name: &str) -> bool {
        if d_nr == u32::MAX || self.data.def_type(d_nr) != DefType::Unknown {
            return false;
        }
        let (here, there) = (self.data.source, self.data.def(d_nr).source);
        if there == here
            || self.data.bare_use_qualifier(there, here).is_none()
            || self.data.source_sees(there, here, name)
        {
            return false;
        }
        self.data.release_def_name(name, here);
        true
    }

    pub(crate) fn prelude_shadowed(&self, name: &str) -> bool {
        let cur = self.data.source;
        // the stdlib itself (source 0) never shadows; and a name already in THIS
        // source's namespace (a real def or a cross-file forward-ref imported
        // into it) is filled/conflicts, not shadowed.
        if cur == 0 || self.data.source_nr(cur, name) != u32::MAX {
            return false;
        }
        // resolvable only via the source-0 prelude fallback?
        let prelude = self.data.def_nr(name);
        prelude != u32::MAX
            && self.data.def_type(prelude) != DefType::Unknown
            // built-in type-keyword (stdlib typedef) — sacred.
            && !(self.data.def_type(prelude) == DefType::Type
                && self.data.def(prelude).source == crate::data::STD_SOURCE)
    }

    // <enum> ::= 'enum' <identifier> '{' <value> {, <value>} '}' [';']
    // @F13 — simple enums (ordered value types)
    // @F14 — polymorphic struct-enums (per-variant fields)
    // @F15 — enum-scoped variant names + context inference
    pub(crate) fn parse_enum(&mut self) -> bool {
        // `D-Scope` — the previous function's header does not reach this declaration.
        self.cur_type_vars.clear();
        self.refused_header_vars.clear();
        if !self.lexer.has_token("enum") {
            return false;
        }
        let Some(type_name) = self.lexer.has_identifier() else {
            diagnostic!(self.lexer, Level::Error, "Expect name in type definition");
            return false;
        };
        if !is_camel(&type_name) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Expect enum definitions to be in camel case style"
            );
        }
        // @PLN165 D8 — an enum may declare type variables, as a struct may (D2).
        let header = if self.lexer.peek_token("<") && crate::keys::generic_types_enabled() {
            self.parse_type_var_header()
        } else {
            self.refuse_type_var_header("an enum", &type_name);
            Vec::new()
        };
        let mut d_nr = self.data.def_nr(&type_name);
        // @PLN22 Phase 2 — shadow a prelude/import name of the same key.
        if self.prelude_shadowed(&type_name)
            || (self.first_pass && self.release_unseen_stub(d_nr, &type_name))
        {
            d_nr = u32::MAX;
        }
        let mut conflict = false;
        if d_nr == u32::MAX {
            let pos = self.lexer.pos();
            d_nr = self.data.add_def(&type_name, pos, DefType::Enum);
        } else if self.first_pass && self.data.def_type(d_nr) == DefType::Unknown {
            self.data.definitions[d_nr as usize].def_type = DefType::Enum;
            self.data.note_kind(d_nr);
            self.data.definitions[d_nr as usize].position = *self.lexer.pos();
            self.data.note_stub_adopted(d_nr);
        } else if self.first_pass {
            // a name that already exists must not be reused — that
            // would overwrite the existing definition's type and crash in
            // `set_returned` below.  Emit a clear diagnostic naming the
            // existing definition's location.
            let prev_pos = *self.data.def(d_nr).position();
            let prev_kind = self.data.def(d_nr).def_type().described();
            diagnostic!(
                self.lexer,
                Level::Error,
                "enum '{type_name}' conflicts with {prev_kind} of the same name \
                 already defined at {prev_pos} — pick a different name"
            );
            conflict = true;
        }
        if self.first_pass && !conflict {
            self.data
                .set_returned(d_nr, Type::Enum(d_nr, false, crate::data::Deps::none()));
        }
        // `D-Template` — an enum with a header is a template: its instances are the enums
        // (`Shape<integer>`, variants and all); the template itself is laid out nowhere.
        self.context_type_template = d_nr;
        if !header.is_empty() && !conflict {
            self.bind_type_header(&header);
            self.data.definitions[d_nr as usize].def_type = DefType::TypeTemplate;
            self.note_walk_type(d_nr);
        }
        if !self.lexer.token("{") {
            return false;
        }
        if !self.parse_enum_values(d_nr) {
            return false;
        }
        // `@FR-G-Regular` — an enum template names itself only regularly, as a struct does, and
        // an instance its own variants minted gets the fields parsed after that mention, as a
        // struct's does (@PLN165 D7, loft#2171).
        if !conflict
            && self.data.def_type(d_nr) == DefType::TypeTemplate
            && self.template_is_regular(d_nr, &[])
        {
            self.data.refresh_instances(&mut self.lexer, d_nr);
        }
        // Skip type-completion when this enum conflicts with a builtin of the
        // same name (e.g. `enum hash`): `d_nr` is then the existing builtin, and
        // `complete_definition` would re-`set_returned` an already-typed def and
        // panic.  The conflict diagnostic above is the user-facing result.
        if self.first_pass && !conflict {
            complete_definition(&mut self.lexer, &mut self.data, d_nr);
        }
        self.lexer.token("}");
        self.lexer.has_token(";");
        true
    }

    // <typedef> ::= 'type' <identifier> '=' <type_def> [ 'size' '(' <integer> ')' ] ';'
    // @F46 — type aliases (type X = …)
    pub(crate) fn parse_typedef(&mut self) -> bool {
        // `D-Scope` — the previous function's header does not reach this declaration.
        self.cur_type_vars.clear();
        self.refused_header_vars.clear();
        if !self.lexer.has_token("type") {
            return false;
        }
        let Some(type_name) = self.lexer.has_identifier() else {
            diagnostic!(self.lexer, Level::Error, "Expect name in type definition");
            return false;
        };
        if !self.default && !is_camel(&type_name) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Expect type definitions to be in camel case style"
            );
        }
        // detect a name collision before calling `add_def`, which
        // would otherwise panic with `Dual definition of <name>`.  Emit a
        // clear diagnostic citing the prior definition's location.
        let mut conflict = false;
        // A forward-reference placeholder left by a file that named this type before it
        // was declared.  `parse_struct` and `parse_enum` both ADOPT such a stub in place —
        // that adoption is what makes a cross-module forward reference resolve at all, so
        // a typedef that reported it as a name clash was the one declaration kind a module
        // could not forward-reference (loft#801).  A stub is `DefType::Unknown` with an
        // `Unknown` returned type; a reserved builtin type-keyword (`type iterator;`) is
        // `DefType::Type` with an Unknown returned type and must NOT be adopted, or a
        // user typedef would silently shadow the builtin.
        let mut adopted = u32::MAX;
        if self.first_pass {
            let mut existing = self.data.def_nr(&type_name);
            // @PLN22 Phase 2 — shadow a prelude/import name (but not a built-in
            // type-keyword, which prelude_shadowed excludes).
            if self.prelude_shadowed(&type_name) || self.release_unseen_stub(existing, &type_name) {
                existing = u32::MAX;
            }
            if existing != u32::MAX
                && self.data.def_type(existing) == DefType::Unknown
                && matches!(
                    self.data.definitions[existing as usize].returned,
                    Type::Unknown(_)
                )
            {
                self.data.definitions[existing as usize].position = *self.lexer.pos();
                self.data.definitions[existing as usize].def_type = DefType::Type;
                self.data.note_stub_adopted(existing);
                adopted = existing;
            } else if existing != u32::MAX {
                let prev_pos = *self.data.def(existing).position();
                let prev_kind = self.data.def(existing).def_type().described();
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "type '{type_name}' conflicts with {prev_kind} of the same name \
                     already defined at {prev_pos} — pick a different name"
                );
                conflict = true;
            }
        }
        let d_nr = if adopted != u32::MAX {
            adopted
        } else if self.first_pass && !conflict {
            self.data
                .add_def(&type_name, self.lexer.pos(), DefType::Type)
        } else {
            self.data.def_nr(&type_name)
        };
        self.limit_refused = false;
        if self.lexer.has_token("=") {
            self.type_fact = AliasFact::Plain;
            // @PLN217 — a standard-library type definition names a machine width (`i32`,
            // `f64`, `word`), so the 32-bit regime does not read its right-hand side.
            self.machine_types = self.default;
            self.type_place = TypePlace::Alias;
            let parsed = self.parse_type_full(d_nr, false);
            self.machine_types = false;
            if let Some(tp) = parsed {
                if self.first_pass && !conflict && d_nr != u32::MAX {
                    self.data.set_returned(d_nr, tp);
                }
                // @PLN187 — where the right-hand side names another alias: a `pub type`
                // stays transparent, and what it names keeps its own abstraction.
                if !conflict && d_nr != u32::MAX {
                    self.data.definitions[d_nr as usize].returned_fact =
                        std::mem::take(&mut self.type_fact);
                }
            } else if !self.first_pass {
                diagnostic!(self.lexer, Level::Error, "Expected a type after =");
            }
        }
        if self.lexer.has_keyword("size") {
            self.lexer.token("(");
            // Read as a LONG.  The lexer switches token kind at `i32::MAX`, so matching only
            // `LexItem::Integer` left `size(9999999999)` unconsumed and the reader got
            // `Expect token )` — a punctuation error about a width they wrote deliberately.
            let width = self.lexer.has_long();
            if self.first_pass && d_nr != u32::MAX && !self.limit_refused {
                self.check_declared_size(d_nr, width);
            }
            // Only 1/2/4/8 are storage widths.  A non-integer type keeps the old silence —
            // `size(12)` on the built-in `reference` alias is deliberate, and `forced_size`
            // is only consulted for integer types — which is what `check_declared_size`
            // decides before this runs.
            if let Some(n) = width
                && matches!(n, 1 | 2 | 4 | 8)
                && self.first_pass
                && d_nr != u32::MAX
            {
                self.data.definitions[d_nr as usize].forced_size = Some(n as u8);
            }
            self.lexer.token(")");
        }
        // Same guard as `parse_enum`: a conflicting `type hash = …` leaves `d_nr`
        // pointing at the existing builtin, so re-completing it would panic.
        if self.first_pass && !conflict {
            complete_definition(&mut self.lexer, &mut self.data, d_nr);
        }
        self.lexer.token(";");
        true
    }

    /// Fold a TEXT constant's initialiser to a single literal, or `None` when it is not
    /// all-literal.
    ///
    /// A `"x" + "y"` initialiser parses to `{ OpClearText(w); OpAppendText(w, "x");
    /// OpAppendText(w, "y"); w }` — a block that builds its value in a WORK BUFFER.  A
    /// constant is pasted verbatim at each use, work-var numbers included, so inside a
    /// formatted string the pasted block clears and appends the very buffer the format
    /// is being built into: `"[{B}]"` printed `xyxy]`, having wiped the `[` and then
    /// appended the buffer to itself.  Folding removes the buffer, so there is nothing
    /// left to alias.
    ///
    /// Vector constants avoid the same trap by living in the const store and being
    /// referenced (`OpConstRef`) rather than pasted; text has no such store, and a
    /// literal fold makes one unnecessary.
    ///
    /// The fold itself is [`crate::const_eval::fold_text_block`] — a constant-store
    /// ELEMENT needs the same answer (loft#1090), and one home keeps the two from
    /// disagreeing about which initialisers are all-literal.
    fn fold_text_constant(&self, val: &Value) -> Option<String> {
        crate::const_eval::fold_text_block(val, &self.data)
    }

    /// Whether a text constant's block can be re-pointed at a buffer owned by the
    /// function that pastes it (see [`crate::parser::Parser::rebind_constant_buffer`]).
    ///
    /// True when the block builds in exactly ONE variable and hands that variable back
    /// as its result — the shape every text initialiser has.  Checked here, at the
    /// declaration, so a constant that can never be pasted safely is reported where the
    /// reader can act on it rather than at each use.
    fn constant_block_is_rebindable(val: &Value) -> bool {
        let Value::Block(bl) = val.unspan() else {
            return false;
        };
        let mut seen = std::collections::BTreeSet::new();
        let mut probe = val.clone();
        if !visit_constant_vars(&mut probe, &mut |v| {
            seen.insert(*v);
        }) {
            return false;
        }
        seen.len() == 1
            && matches!(bl.operators.last().map(Value::unspan),
                Some(Value::Var(v)) if seen.contains(v))
    }

    /// `@FR-R-Const` — a zero-parameter function whose whole body is ONE vector literal over
    /// literals is a CONSTANT: give it a synthetic `DefType::Constant` twin holding the
    /// literal, pre-built once in `CONST_STORE` like a top-level `NAMES = [ … ]`, and link
    /// the function to it (`Definition::literal_const`) for `const_fn::rewrite`, which
    /// answers a call whose result is only read with a view of it.
    ///
    /// The twin is added on pass 1 and its literal RE-STORED on pass 2, as `parse_constant`
    /// does, because pass 2's literal carries the settled types and field offsets.  A body
    /// pass 2 no longer reads as one literal unlinks the function (the twin then stays
    /// unused).  Declined, keeping every call: a parameter that is not the hidden return
    /// buffer, a method, a generic instance, a synthetic function, a result that is not a
    /// plain vector, an element type the constant store cannot hold
    /// ([`Self::const_elem_unsupported`]) and a literal it cannot pre-build
    /// (`compile::const_vector_blocker` — an element known only at run time).
    fn literal_body_constant(&mut self) {
        if !crate::keys::const_view_enabled() || self.context == u32::MAX {
            return;
        }
        let d_nr = self.context;
        let linked = self.data.def(d_nr).literal_const;
        let admitted = {
            let def = self.data.def(d_nr);
            def.def_type() == DefType::Function
                && def.instance_of == u32::MAX
                && def.synthetic.is_none()
                && def.attributes().iter().all(|a| a.hidden)
                && def.hidden_return_buffer_attr().is_some()
        };
        let tp = self.data.def(d_nr).returned().clone();
        // A nullable result (`-> vector<T>?`) is not the constant's shape: its use sites
        // discharge a null the constant never is.
        let (base, nullable) = tp.peel_optional();
        let mut blocked: Option<String> = None;
        let literal = if admitted
            && !nullable
            && let Type::Vector(elem, _) = base
            && self.const_elem_unsupported(elem).is_none()
        {
            Self::sole_vector_literal(self.data.body(d_nr).code(), &self.data).filter(|lit| {
                blocked = crate::const_literal::const_vector_blocker(lit, &self.data);
                blocked.is_none()
            })
        } else {
            None
        };
        let Some(literal) = literal else {
            // Pass 1 linked a twin that pass 2 cannot fill: unlink, so no call is rewritten.
            if linked != u32::MAX {
                self.data.definitions[d_nr as usize].literal_const = u32::MAX;
            }
            if crate::keys::trace_const() && !self.first_pass && admitted {
                let def = self.data.def(d_nr);
                let def_body = self.data.body(d_nr);
                if let Some(why) = &blocked {
                    eprintln!(
                        "[const] fn={} is NOT a constant: its literal is built from {why}",
                        def.name()
                    );
                } else {
                    let kind = |v: &Value| -> String {
                        let s = format!("{:?}", v.unspan());
                        s.chars().take(120).collect()
                    };
                    let shape: Vec<String> = match def_body.code().unspan() {
                        Value::Block(bl) => bl
                            .operators
                            .iter()
                            .map(|op| match op.unspan() {
                                Value::Set(v, rhs) => format!("Set({v}, {})", kind(rhs)),
                                Value::Return(inner) => format!("Return({})", kind(inner)),
                                Value::Block(b) => format!("Block#{}", b.name),
                                other => kind(other),
                            })
                            .collect(),
                        other => vec![kind(other)],
                    };
                    eprintln!(
                        "[const] fn={} is NOT a constant: returned {}, body [{}]",
                        def.name(),
                        tp.source_name(&self.data),
                        shape.join(", ")
                    );
                }
            }
            return;
        };
        if self.first_pass {
            if linked != u32::MAX {
                return;
            }
            let name = format!("__const_{}", self.data.def(d_nr).name());
            let pos = *self.data.def(d_nr).position();
            let c_nr = self.data.add_made_def(&name, &pos, DefType::Constant);
            self.data.set_returned(c_nr, tp);
            self.data.bodies[c_nr as usize].code = literal;
            self.data.definitions[c_nr as usize].synthetic = Some("literal_const");
            self.data.definitions[d_nr as usize].literal_const = c_nr;
        } else if linked != u32::MAX {
            // Written straight into the slot: `set_returned` is set-once and pass 1's
            // answer is still there — this is the replacement pass 2 owes.
            self.data.definitions[linked as usize].returned = tp;
            self.data.bodies[linked as usize].code = literal;
            crate::rewrite_census::fired("R-Const/fn", 1);
            if crate::keys::trace_const() {
                eprintln!(
                    "[const] fn={} is a constant: its body is one vector literal",
                    self.data.def(d_nr).name()
                );
            }
        }
    }

    /// `@FR-R-Escape` — the two API designs whose per-call work the compiler can never share,
    /// because the contract crosses a library boundary and every call a consumer makes pays it
    /// again.  Both are `advice` (a copy is never a wrong result) and reach only the
    /// library's author, since the cure is theirs.
    ///
    /// * `api-copies-collection`: a `pub` function taking a record by value answers a
    ///   collection of it (`pub fn pieces(d: Doc) -> vector<Piece> { d.pieces }`).  A caller
    ///   cannot borrow across an API, so each call copies every element, and a caller that
    ///   reads it per element copies it per element.
    /// * `api-redoes-per-field`: a `pub` function builds a heap-owning intermediate from its
    ///   parameter with a library call and answers ONE scalar or text of it (`return
    ///   pa_text(pa_decode(frame), "op")`): a caller that needs three values decodes three
    ///   times — measured 11–55× against the twin on the pluginabi accessors.
    ///
    /// Not flagged, on purpose: an edit answered as a fresh record (`-> Doc { buf: d.buf, … }`)
    /// is the functional-update idiom `(R-Rebind)` serves for the `x = f(x, …)` caller and a
    /// needed copy for the caller that keeps both; a no-heap intermediate is carried in
    /// registers `(R-ValueRecord)`; a stdlib producer (`split`) is idiomatic and cheap; a
    /// function that is not `pub` has no unseen callers; a producer answering a view of its
    /// parameter builds nothing; an intermediate built from a local differs per build; a
    /// function answering nothing answers no value of it.  The fallback is silence: a shape
    /// the two walks below do not name is one whose cost a rewrite may still reach.
    fn warn_api_per_call_work(&mut self) {
        if !crate::keys::api_advice_enabled() || self.context == u32::MAX {
            return;
        }
        let d_nr = self.context;
        {
            let def = self.data.def(d_nr);
            if !def.pub_visible
                || def.def_type() != DefType::Function
                || def.synthetic.is_some()
                || def.instance_of != u32::MAX
            {
                return;
            }
        }
        // By-value heap-owning parameters, by slot: the ones a caller's data reaches through.
        let params: Vec<(u16, String)> = self
            .data
            .def(d_nr)
            .attributes()
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                !a.hidden
                    && !matches!(a.typedef.base(), Type::RefVar(_))
                    && self.type_owns_heap(&a.typedef)
            })
            .map(|(i, a)| (i as u16, a.name.clone()))
            .collect();
        if params.is_empty() {
            return;
        }
        let returned = self.data.def(d_nr).returned().clone();
        let code = self.data.body(d_nr).code().clone();
        let pos = *self.data.def(d_nr).position();
        // The name as a reader writes it: `Doc.buffer` for the method, `pieces` for the global.
        let shown = crate::api_surface::classify(&self.data, d_nr)
            .map_or_else(|| self.data.def(d_nr).name().to_string(), |(_, name)| name);
        if crate::parser::vectors::is_collection(returned.base()) {
            let Some(retbuf) = self.data.def(d_nr).hidden_return_buffer_attr() else {
                return;
            };
            if let Some((p, field)) =
                Self::answered_copy_of_collection(&code, retbuf as u16, &params, &self.data)
            {
                let field = self
                    .field_name_at(&self.data.def(d_nr).attributes()[p as usize].typedef, field);
                diagnostic_at!(
                    self.lexer,
                    &pos,
                    Level::Advice,
                    code = "api-copies-collection",
                    "`{shown}` answers a COPY of `{}.{field}` at every call — a caller cannot \
                     borrow across an API, so each call copies every element, and a caller \
                     that reads it per element copies it per element",
                    params
                        .iter()
                        .find(|(i, _)| *i == p)
                        .map_or("?", |(_, n)| n.as_str()),
                );
                self.lexer.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Conditional,
                    title:
                        "expose the field, or answer an index and read the elements where they live"
                            .to_string(),
                    condition: Some("callers only READ what is answered".to_string()),
                    edit: None,
                    concept: "copy",
                    concept_ref: "@F106",
                });
            }
            return;
        }
        // A function that answers nothing answers no value of the intermediate either.
        if matches!(returned.base(), Type::Void)
            || (self.type_owns_heap(&returned) && !matches!(returned.base(), Type::Text(_)))
        {
            return;
        }
        if let Some((g, p)) = self.intermediate_rebuilt_per_call(&code, &params) {
            let g_shown = crate::api_surface::classify(&self.data, g)
                .map_or_else(|| self.data.def(g).name().to_string(), |(_, name)| name);
            let built = self.data.def(g).returned().base().source_name(&self.data);
            diagnostic_at!(
                self.lexer,
                &pos,
                Level::Advice,
                code = "api-redoes-per-field",
                "`{shown}` builds a `{built}` from `{}` with `{g_shown}` and answers one value \
                 of it — a caller that needs three values builds it three times",
                params
                    .iter()
                    .find(|(i, _)| *i == p)
                    .map_or("?", |(_, n)| n.as_str()),
            );
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "answer the built record once, and let the caller read its fields where it needs them".to_string(),
                condition: Some("the record is what a caller keeps between reads".to_string()),
                edit: None,
                concept: "copy",
                concept_ref: "@F106",
            });
        }
    }

    /// Does a value of this type own heap — a collection, or a record with a collection or
    /// text inside?  A text alone is a value the ABI carries, not a store.
    fn type_owns_heap(&self, tp: &Type) -> bool {
        let base = tp.base();
        if crate::parser::vectors::is_collection(base) {
            return true;
        }
        match base.heap_def_nr() {
            Some(d) => {
                let kt = self.data.def(d).known_type();
                kt != u16::MAX && self.database.owns_heap(kt)
            }
            None => false,
        }
    }

    /// The name of the field of record type `tp` at byte offset `off`, or the offset spelled.
    fn field_name_at(&self, tp: &Type, off: i32) -> String {
        if let Some(d) = tp.base().heap_def_nr() {
            let kt = self.data.def(d).known_type();
            if kt != u16::MAX {
                for (i, a) in self.data.def(d).attributes().iter().enumerate() {
                    if i32::from(self.database.field_position(kt, i as u16)) == off {
                        return a.name.clone();
                    }
                }
            }
        }
        format!("+{off}")
    }

    /// `api-copies-collection`'s shape on the lowered body: the hidden return buffer filled
    /// from a projection of a by-value parameter — `OpAppendVector(retbuf, OpGetField(p, off, _))`
    /// or its replace form.  Answers `(parameter slot, field offset)`.
    fn answered_copy_of_collection(
        code: &Value,
        retbuf: u16,
        params: &[(u16, String)],
        data: &crate::data::Data,
    ) -> Option<(u16, i32)> {
        let append = data.def_nr("OpAppendVector");
        let replace = data.def_nr("OpReplaceVector");
        let get_field = data.def_nr("OpGetField");
        fn names_retbuf(v: &Value, retbuf: u16, get_field: u32) -> bool {
            match v.unspan() {
                Value::Var(x) => *x == retbuf,
                Value::Call(d, args) if *d == get_field => args
                    .first()
                    .is_some_and(|a| names_retbuf(a, retbuf, get_field)),
                _ => false,
            }
        }
        let mut found: Option<(u16, i32)> = None;
        code.walk(&mut |n| {
            if found.is_some() {
                return;
            }
            if let Value::Call(d, args) = n
                && (*d == append || *d == replace)
                && args.len() >= 2
                && names_retbuf(&args[0], retbuf, get_field)
                && let Value::Call(g, src) = args[1].unspan()
                && *g == get_field
                && src.len() == 3
                && let Value::Var(p) = src[0].unspan()
                && let Value::Int(off) = src[1].unspan()
                && params.iter().any(|(i, _)| i == p)
            {
                found = Some((*p, *off));
            }
        });
        found
    }

    /// `api-redoes-per-field`'s shape: a call `g(… p …)` of a LIBRARY function answering a
    /// heap-owning value, whose result is consumed by one reader — a projection, a scalar
    /// getter, or one argument of a call answering a scalar or text — and never bound,
    /// stored or answered.  Answers `(g, parameter slot)`.
    fn intermediate_rebuilt_per_call(
        &self,
        code: &Value,
        params: &[(u16, String)],
    ) -> Option<(u32, u16)> {
        let data = &self.data;
        let mentions_param = |v: &Value| -> Option<u16> {
            let mut hit: Option<u16> = None;
            v.walk(&mut |n| {
                if let Value::Var(x) = n
                    && hit.is_none()
                    && params.iter().any(|(i, _)| i == x)
                {
                    hit = Some(*x);
                }
            });
            hit
        };
        // A producer whose result depends on one of its own parameters answers a VIEW of it
        // (`fn item(b: Bag, i: integer) -> Item { b.items[i]! }`): it builds nothing, and the
        // copy a call of it may cost is the call's, paid however the caller
        // reads the result — answering the record once does not remove it.
        let library_producer = |g: u32| -> bool {
            let def = data.def(g);
            let name = def.name();
            (name.starts_with("n_") || name.starts_with("t_"))
                && data.loft_defined(g)
                && def.rust().is_empty()
                && !def.position().file.contains("default/")
                && self.type_owns_heap(def.returned())
                && !def.returns_borrowed_view()
        };
        // The intermediate is the SAME for every call with the same arguments only when the
        // producer reads nothing but the parameters: one built from a local (a loop variable
        // walking the parameter, `row(b, tp)`) is a different intermediate each time, so a
        // caller asking for three values would not build one thing three times.
        let reads_only_parameters = |g_args: &[Value]| -> bool {
            let mut only = true;
            for a in g_args {
                a.walk(&mut |n| {
                    if let Value::Var(x) = n
                        && !self.vars.is_argument(*x)
                        && !self.vars.is_compiler_generated(*x)
                    {
                        only = false;
                    }
                });
            }
            only
        };
        let scalar_or_text =
            |tp: &Type| -> bool { !self.type_owns_heap(tp) && !matches!(tp.base(), Type::Void) };
        // Per callee, which parameters its body WRITES (`callee_param_writes`, field writes and
        // forwarded writes included): a call that writes any of its arguments is no reader of
        // the intermediate.  `work_ref(v, tp(v, p))` adds a variable to `v` on every call, so
        // answering `tp(v, p)` once would not turn three calls into one; and a call writing
        // the intermediate itself (`classify(fresh(ops), d)`, a memo it fills) is given a
        // workspace, whose fields are no value a caller would keep between reads.
        let mut writes_cache = crate::fxhash::FxHashMap::default();
        let mut found: Option<(u32, u16)> = None;
        let mut visit = |n: &Value| {
            if found.is_some() {
                return;
            }
            let Value::Call(op, args) = n else { return };
            let name = data.def(*op).name();
            // A reader of the intermediate: the intermediate sits at arg 0 of a getter or a
            // projection, or is any argument of a library call answering a scalar or text.
            let projection =
                name.starts_with("OpGet") || name == "OpLengthVector" || name == "t_6vector_len";
            let scalar_call = (name.starts_with("n_") || name.starts_with("t_"))
                && data.loft_defined(*op)
                && scalar_or_text(data.def(*op).returned());
            // A hidden parameter is the compiler's (a text result's buffer), not the author's.
            if scalar_call {
                let attrs = data.def(*op).attributes();
                if super::closures::callee_param_writes(*op, data, &mut writes_cache)
                    .iter()
                    .enumerate()
                    .any(|(j, w)| *w && attrs.get(j).is_some_and(|at| !at.hidden))
                {
                    return;
                }
            }
            for (i, a) in args.iter().enumerate() {
                if !((projection && i == 0) || scalar_call) {
                    continue;
                }
                if let Value::Call(g, g_args) = a.unspan()
                    && library_producer(*g)
                    && reads_only_parameters(g_args)
                    && let Some(p) = g_args.iter().find_map(&mentions_param)
                {
                    found = Some((*g, p));
                    return;
                }
            }
        };
        // Only what the function ANSWERS: a reader in a condition, or in a statement whose
        // value is dropped, is not "one value of it" handed to the caller.
        for answer in Self::answered_values(code) {
            answer.walk(&mut visit);
        }
        found
    }

    /// The expressions a body answers: its tail and each `return`'s value — through an `if`
    /// only its arms, since a condition picks the answer and is not one, and through a tail
    /// variable each value assigned to it (`___tret_1 = …; ___tret_1`).
    fn answered_values(code: &Value) -> Vec<&Value> {
        fn tails<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
            match v {
                Value::Span(b) => tails(&b.1, out),
                Value::Block(bl) => {
                    if let Some(last) = bl.operators.last() {
                        tails(last, out);
                    }
                }
                Value::If(_, t, f) => {
                    tails(t, out);
                    tails(f, out);
                }
                Value::Return(x) => tails(x, out),
                _ => out.push(v),
            }
        }
        let mut out = Vec::new();
        tails(code, &mut out);
        code.walk(&mut |n| {
            if let Value::Return(x) = n {
                tails(x, &mut out);
            }
        });
        let vars: Vec<u16> = out
            .iter()
            .filter_map(|v| {
                if let Value::Var(x) = v {
                    Some(*x)
                } else {
                    None
                }
            })
            .collect();
        if !vars.is_empty() {
            code.walk(&mut |n| {
                if let Value::Set(x, val) = n
                    && vars.contains(x)
                {
                    tails(val, &mut out);
                }
            });
        }
        out
    }

    /// The one vector literal a body consists of, or `None`: every other statement of the
    /// body is entry bookkeeping — a work-ref or work-text null init, the return buffer's
    /// clear, its witness alias, in a list of their own or not — and the one remaining
    /// statement is the literal block (`v_block(…, "Vector")`), bare or under `return`.  A
    /// body with any other statement is a function that DOES something, and stays one: a
    /// call of anything that is not an `Op…` over variables and literals, or an `Op…` given
    /// an expression, is such a statement.
    fn sole_vector_literal(body: &Value, data: &crate::data::Data) -> Option<Value> {
        fn plain_operand(v: &Value) -> bool {
            matches!(
                v.unspan(),
                Value::Var(_) | Value::Int(_) | Value::Null | Value::Text(_)
            )
        }
        fn op_call(v: &Value, data: &crate::data::Data) -> bool {
            matches!(v.unspan(), Value::Call(d, args)
                if data.def(*d).name().starts_with("Op") && args.iter().all(plain_operand))
        }
        fn bookkeeping(v: &Value, data: &crate::data::Data) -> bool {
            match v.unspan() {
                Value::Set(_, rhs) => plain_operand(rhs) || op_call(rhs, data),
                Value::Insert(ls) => ls.iter().all(|op| bookkeeping(op, data)),
                Value::Line(_) | Value::Null => true,
                other => op_call(other, data),
            }
        }
        let Value::Block(bl) = body.unspan() else {
            return None;
        };
        let mut found: Option<Value> = None;
        for op in &bl.operators {
            let candidate = match op.unspan() {
                Value::Return(inner) => inner.unspan(),
                other => other,
            };
            if let Value::Block(inner) = candidate
                && inner.name == "Vector"
            {
                if found.is_some() {
                    return None;
                }
                found = Some(candidate.clone());
            } else if !bookkeeping(op, data) {
                return None;
            }
        }
        found
    }

    /// What about this vector-constant ELEMENT type the constant store cannot
    /// pre-build, or `None` when the element is flat enough to hold.
    ///
    /// Flat means scalars and text: exactly what the initialiser's literal field writes
    /// describe, which is all the pre-builder has to work from.  Anything holding a
    /// record of its own — an inner collection, a struct or enum field — has data those
    /// writes never mention, so it would be built empty.  Returns the phrase naming the
    /// offending part, for the diagnostic to place in a sentence.
    /// `@FR-H-ConstRecord` — a struct construction's block (`Set(r, Null)`, `OpDatabase(r, T)`,
    /// the field writes, `r`) as a one-element vector literal's (`OpDatabase(r, main_vector<T>)`,
    /// `OpNewRecord`, the same writes, `OpFinishRecord`), the shape the constant-store builders
    /// read — so a struct constant is pre-built the way a vector constant's element is.  `None`
    /// for an initialiser that is not that block, or that does anything but write a field of
    /// the record it builds: nothing else is a field the element could hold.
    fn struct_constant_as_vector(&mut self, val: &Value, elem: &Type) -> Option<Value> {
        let vec_def = self.data.vector_def(&mut self.lexer, elem);
        let Value::Block(bl) = val.unspan() else {
            return None;
        };
        let db_nr = self.data.def_nr("OpDatabase");
        let mut rec = None;
        let mut writes = Vec::new();
        for op in &bl.operators {
            match op.unspan() {
                Value::Set(_, inner) if matches!(inner.unspan(), Value::Null) => {}
                Value::Call(d, args) if *d == db_nr => {
                    let Some(Value::Var(r)) = args.first().map(Value::unspan) else {
                        return None;
                    };
                    rec = Some(*r);
                }
                Value::Call(d, args)
                    if self.data.def(*d).name().starts_with("OpSet")
                        && rec.is_some()
                        && matches!(args.first().map(Value::unspan), Some(Value::Var(r)) if Some(*r) == rec) =>
                {
                    writes.push(op.clone());
                }
                Value::Var(r) if Some(*r) == rec => {}
                _ => return None,
            }
        }
        let r = rec?;
        let wrapper = i32::from(self.data.def(vec_def).known_type);
        let vec_kt = i32::from(self.vector_of(elem));
        let mut ops = vec![
            self.cl("OpDatabase", &[Value::Var(r), Value::Int(wrapper)]),
            Value::Set(
                r,
                Box::new(self.cl(
                    "OpNewRecord",
                    &[Value::Var(r), Value::Int(vec_kt), Value::Int(65535)],
                )),
            ),
        ];
        ops.extend(writes);
        ops.push(self.cl(
            "OpFinishRecord",
            &[
                Value::Var(r),
                Value::Var(r),
                Value::Int(vec_kt),
                Value::Int(65535),
            ],
        ));
        ops.push(Value::Var(r));
        let vec_tp = Type::Vector(Box::new(elem.clone()), crate::data::Deps::none());
        Some(v_block(ops, vec_tp, "Vector"))
    }

    fn const_elem_unsupported(&self, elem: &Type) -> Option<String> {
        if crate::parser::vectors::is_collection(elem.base()) {
            return Some("a collection as its element".to_string());
        }
        // A TUPLE element holds its members in the element record, and a member that is a
        // collection or a record is written by a copy the field writes never mention — so
        // it read back empty (a struct member's fields as 0, a vector member as `[]`), on
        // both backends with no diagnostic.  Asked member by member, as a struct's fields are.
        if let Type::Tuple(members) = elem.base() {
            let nested = members.iter().position(|m| {
                crate::parser::vectors::is_collection(m.base())
                    || matches!(m.base(), Type::Reference(_, _) | Type::Enum(_, _, _))
            });
            return nested.map(|i| format!("a nested record in tuple member {i}"));
        }
        let (Type::Reference(s_nr, _) | Type::Enum(s_nr, _, _)) = elem.base() else {
            return None;
        };
        let def = self.data.def(*s_nr);
        for a in def.attributes() {
            let nested = crate::parser::vectors::is_collection(a.typedef.base())
                || matches!(
                    a.typedef.base(),
                    Type::Reference(_, _) | Type::Enum(_, _, _)
                );
            if nested {
                let sn = def.name().to_string();
                let fname = a.name.clone();
                return Some(format!("a nested record in `{sn}.{fname}`"));
            }
        }
        None
    }

    /// The name of a call in a constant's initialiser that makes re-evaluation COST
    /// something, or `None` when the initialiser is free to inline.
    ///
    /// Costly = a user-defined function (any source but the stdlib — its body is
    /// arbitrary and unannotated), or a stdlib function marked `#impure(category)`.
    /// Everything else — arithmetic, a pure stdlib call, a literal — re-evaluates for
    /// free, which is the whole point of inlining a constant, so it stays silent.
    fn const_initialiser_cost(&self, val: &Value) -> Option<String> {
        match val.unspan() {
            Value::Call(d_nr, args) => {
                let def = self.data.def(*d_nr);
                // Only NAMED functions (`n_`-prefixed).  The internal operator
                // vocabulary — `OpNewRecord` for a vector literal, `OpAddInt` for
                // arithmetic — is what a constant is MADE of; warning on it would fire
                // on `NUMS = [1, 2, 3];`, which re-evaluates for free and is exactly
                // the case inlining exists for.
                let raw = def.name();
                let named_fn = def.def_type == DefType::Function && raw.starts_with("n_");
                let costly = def.source != crate::data::STD_SOURCE
                    || matches!(def.purity, crate::data::Purity::Impure(_));
                if named_fn && costly {
                    return Some(format!("{}()", raw.trim_start_matches("n_")));
                }
                args.iter().find_map(|a| self.const_initialiser_cost(a))
            }
            Value::Block(bl) => bl
                .operators
                .iter()
                .find_map(|o| self.const_initialiser_cost(o)),
            Value::Insert(ops) => ops.iter().find_map(|o| self.const_initialiser_cost(o)),
            Value::Set(_, inner) | Value::Return(inner) | Value::Drop(inner) => {
                self.const_initialiser_cost(inner)
            }
            _ => None,
        }
    }

    /// `@FR-N-Decl` for a file-scope constant `ID: want = value`: the value converted into
    /// the declared type, with the questions a declared local's initialising store asks —
    /// a value of another collection type is refused, an integer that does not provably fit
    /// a narrower declared width is refused — and the declared type answered, so every use
    /// sees it.  Diagnostics on the second pass only, as at the assignment seam.
    fn constant_into_declared(&mut self, id: &str, val: &mut Value, tp: &Type, want: Type) -> Type {
        if !self.first_pass && self.field_store_mismatch("=", u16::MAX, &want, tp) {
            let got = tp.source_name(&self.data);
            let decl = self.data.written_type_name(&want);
            diagnostic!(
                self.lexer,
                Level::Error,
                "constant '{id}' is declared {decl} but its value is {got} — write the value at \
                 the declared type, or change the declaration"
            );
            return want;
        }
        // The narrowing a declared local's store refuses is refused once: a refusal here
        // leaves the value unconverted, as the assignment seam leaves it (the second report
        // from `convert` failed the release corpus's one-error-per-expectation check).
        let errors = self.lexer.diagnostics().error_count();
        if !self.narrow_store_checks(val, &want, tp)
            && self.lexer.diagnostics().error_count() == errors
        {
            self.convert(val, tp, &want);
        }
        want
    }

    // <constant>
    // Accepts either `NAME = expr;` or `NAME: type = expr;`.  An annotation is the
    // constant's declared type (`constant_into_declared`); without one the initialiser's
    // type is the constant's.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_constant(&mut self) -> bool {
        // P246 — accept the optional `const` keyword at file scope as
        // a synonym for the bare-name form (`const PI = 3.14;` ===
        // `PI = 3.14;`).  Pre-fix the leading `const` swallowed
        // identifiable name, the parser fell through to
        // `expression()`, and `change_var_type` panicked on an empty
        // file-scope variable table.  The two forms are identical at
        // every level — same definition kind, same UPPER_CASE check,
        // same code path — so the keyword is purely an explicitness
        // signal at the declaration site (matches the in-fn `const`
        // syntax and lib/hex_world/src/wall.loft's existing usage).
        let _explicit_const = self.lexer.has_keyword("const");
        if let Some(id) = self.lexer.has_identifier() {
            // Optional `: type` annotation between the identifier and `=`.  `@FR-N-Decl` — a
            // declared slot is a commitment, and a constant is one: the value is built at the
            // declared type and converted into it, and refused where a typed local refuses it.
            // Discarded, the literal's own type stood (`CV: vector<u8> = [1, 2]` was a
            // `vector<integer>`, and a copy of it took a `300` a `vector<u8>` refuses).
            let declared = if self.lexer.has_token(":") {
                self.parse_type_full(u32::MAX, false)
            } else {
                None
            };
            self.lexer.token("=");
            if !is_upper(&id) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Expect constants to be in upper case style"
                );
            }
            let mut val = Value::Null;
            // The initialiser's temporaries live in a frame of their own, numbered from zero
            // as a function's locals are, so the declaration does not depend on what was
            // parsed before it: a header written alone and one from a whole build agree.  A
            // use reads the prebuilt value or re-points the buffer it pastes, never these
            // numbers.
            let outer_vars = std::mem::replace(
                &mut self.vars,
                Function::new(&id, self.lexer.pos().file.as_str()),
            );
            // The declared type is the initialiser's expected type, as an assignment's
            // destination is: a literal is built at it (`[1, 2]` as `u8` elements).
            let saved_expected = declared
                .as_ref()
                .map(|want| std::mem::replace(&mut self.expected, want.clone()));
            // `@FR-N-Decl` — a constant is its value, so `const A = ;` declares nothing (loft#3448).
            if self.first_pass && self.operand_absent() {
                diagnostic!(self.lexer, Level::Error, "Expected a value after `=`");
            }
            let mut tp = self.expression(&mut val);
            if let Some(saved) = saved_expected {
                self.expected = saved;
            }
            if let Some(want) = declared {
                tp = self.constant_into_declared(&id, &mut val, &tp, want);
            }
            // `@FR-H-ConstRecord` — a struct-valued constant (`ORIGIN = V2 { x: 0, y: 0 }`, a
            // `value struct` alike) is pre-built in the constant store as the ONE element of a
            // constant vector, and each use reads that element (`OpConstRef(k)[0]`, the use
            // site in `objects.rs`).  So it is a constant's element everywhere after: a bind
            // or a writing parameter copies it (`@FR-B-View-Base`, `@FR-H-WriteLocked-Static`)
            // and a read reads it in place.  Its initialiser's field writes become the
            // element's, so it holds what a vector constant's element can, and is refused where
            // one is (`refused_as_unbuildable`, below).
            let mut struct_unbuildable: Option<String> = None;
            // (Pass 1 types a construction `Rewritten`: peeled, so the wrapper is registered on
            // both passes and the type pass lays it out.)
            if let Type::Reference(a_nr, _) = tp.peel_rewritten().base()
                && self.data.def(*a_nr).def_type() == DefType::Struct
            {
                let elem = tp.peel_rewritten().base().without_deps();
                let built = self.struct_constant_as_vector(&val, &elem);
                if !self.first_pass {
                    struct_unbuildable = self
                        .const_elem_unsupported(&elem)
                        .map(|what| format!("has {what}, which a constant cannot hold"))
                        .or_else(|| match &built {
                            None => Some("is not built from its fields".to_string()),
                            Some(v) => crate::const_literal::const_vector_blocker(v, &self.data)
                                .map(|what| format!("is built from {what}")),
                        });
                }
                if let Some(v) = built {
                    val = v;
                }
            }
            // `@FR-H-ConstRecord` — the const store pre-builds a vector ELEMENT from the literal
            // field writes its initialiser emits, so it can hold only what those writes
            // describe: scalars and text, laid out flat.  A nested record — an inner
            // vector, a keyed collection, a struct field — lives in a store of its own
            // that no field write names, so it was pre-built EMPTY and read back empty
            // (`NEST = [[7], [8]]` gave two rows of nothing; a `vector<integer>` field
            // read length 0).  Say so here, where the reader can act on it, instead of at
            // whichever use first trusts the value.
            let mut refused_as_unbuildable = false;
            if let Some(what) = struct_unbuildable {
                refused_as_unbuildable = true;
                let fn_name = id.to_lowercase();
                let tn = tp.base().source_name(&self.data);
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "constant '{id}' {what} — a struct constant is pre-built in the constant \
                     store from its literal fields, and anything they do not describe reads \
                     back empty.  Use a zero-argument function instead: \
                     `fn {fn_name}() -> {tn} {{ … }}`, then call `{fn_name}()`"
                );
            }
            if !self.first_pass
                && let Type::Vector(elem, _) = tp.base()
            {
                // The element TYPE first, because when it is the problem that message
                // names the limitation better; then the initialiser, which is the only
                // thing that can answer for a type the store could otherwise hold.
                //
                // loft#1090 — a constant that cannot be pre-built has no fallback: the
                // use site emits `OpConstRef`, so an unbuilt constant reads `null` at
                // every reference with no error and no warning.  `Row { r_id: BASE + 1 }`
                // was enough, and the vector it was in reported length 0 — a `for` over
                // the table ran zero times and every lookup fell through to a default,
                // far away from the declaration.  Ask the pre-builder itself, so the
                // refusal and the build can never disagree about what is buildable.
                let unsupported = self
                    .const_elem_unsupported(elem)
                    .map(|what| format!("has {what}, which a constant cannot hold"))
                    .or_else(|| {
                        crate::const_literal::const_vector_blocker(&val, &self.data)
                            .map(|what| format!("is built from {what}"))
                    });
                if let Some(what) = unsupported {
                    refused_as_unbuildable = true;
                    let fn_name = id.to_lowercase();
                    let tn = tp.base().source_name(&self.data);
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "constant '{id}' {what} — its elements are pre-built in the \
                         constant store from their literal fields, and anything they do \
                         not describe reads back empty.  Use a zero-argument function \
                         instead: `fn {fn_name}() -> {tn} {{ … }}`, then call \
                         `{fn_name}()`"
                    );
                }
            }
            // A constant is INLINED at each reference, so an initialiser that calls
            // something pays that cost per use.  Name it, because the word "constant"
            // promises the opposite and the failure is invisible until the one target
            // with bounded memory: a consumer's `FNT = load_bundled();` re-parsed a
            // 760 KB font once per word per frame and trapped the browser wasm.
            // A text initialiser builds its value in a work buffer, and a constant is
            // PASTED at each use — buffer number included.  Two ways to make that safe,
            // in order of preference: fold an all-literal initialiser to a single
            // literal (no buffer survives, and the value stops being rebuilt per use),
            // or leave the block for `rebind_constant_buffer` to re-point onto a buffer
            // the pasting function owns.  Anything neither can handle is refused here,
            // at the declaration, rather than pasted as numbering that means something
            // else wherever it lands.
            if matches!(tp.base(), Type::Text(_)) && matches!(val.unspan(), Value::Block(_)) {
                if let Some(folded) = self.fold_text_constant(&val) {
                    val = Value::Text(folded);
                    // The block's TYPE named that buffer too (`text["b"]`).  A literal
                    // depends on nothing, and a dep left pointing at the declaration's
                    // numbering makes the text-return path promote a variable the using
                    // function does not have.
                    tp = Type::Text(crate::data::Deps::none());
                } else if !Self::constant_block_is_rebindable(&val) && !self.first_pass {
                    let fn_name = id.to_lowercase();
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "text constant '{id}' is assembled in a way that cannot be pasted at a use site — a constant is inlined at every reference, and this initialiser builds its value across more than one buffer.  Use a zero-argument function instead: `fn {fn_name}() -> text {{ … }}`, then call `{fn_name}()`"
                    );
                }
            }
            // loft#744 — the same policy, for the carrier the text case does not
            // cover. A constant is pasted at each use, so ANY frame slot its
            // initialiser carries is numbering that means something else wherever
            // it lands. Text has two ways out above (fold, or rebind); a value that
            // needs a TEMPORARY has neither — `const R = item_at(0).s_r;` holds a
            // work-ref for the struct the call returns, and pasting that number
            // into `main` named a slot that was not there. It SIGSEGV'd at the
            // REFERENCE, after the program had run, so it read as a crash in
            // whatever was executing rather than as a bad constant.
            //
            // Refused HERE, at the declaration, for the reason the text case gives
            // — and because that is the line worth naming. The report that found
            // this had no file, no line and no mention of the constant.
            //
            // `visit_constant_vars` is exhaustive, so a new IR variant that carries
            // a variable arrives here rather than silently pasting. A scalar call
            // (`const N = count();`) carries no slot and is unaffected, which is
            // the shape the reporter actually wanted.
            // Text and Vector have their own answers above; a Reference (a
            // struct-VALUED constant, `POINT_NONE = Point { x: 1 }`) has its own
            // refusal too, and that message names the limitation better than this
            // one would. This covers what is left: a constant whose VALUE is a
            // scalar but whose initialiser needs a temporary to compute it.
            // A variant with fields (`A { n: 3 }`) is a Reference too, and no struct: nothing
            // above answers for it, and pasted it read `null` at every use.
            let answered_above = match tp.base() {
                Type::Text(_) | Type::Vector(_, _) => true,
                Type::Reference(d, _) => self.data.def(*d).def_type() == DefType::Struct,
                _ => false,
            };
            if !self.first_pass && !answered_above {
                let mut carries_a_slot = false;
                let mut probe = val.clone();
                let accounted = visit_constant_vars(&mut probe, &mut |_| carries_a_slot = true);
                if carries_a_slot || !accounted {
                    let fn_name = id.to_lowercase();
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "constant '{id}' has an initialiser that needs a temporary, and a \
                         constant is inlined at every reference — the slot it names belongs \
                         to this declaration, not to the function it is pasted into.  A call \
                         returning a struct is the usual cause.  Use a zero-argument function \
                         instead: `fn {fn_name}() -> … {{ … }}`, then call `{fn_name}()`"
                    );
                }
            }
            // Not when the constant has already been refused: the error prescribes the
            // same function, and a second line saying the initialiser is re-evaluated
            // describes a constant that will not compile at all.
            if !self.first_pass
                && !refused_as_unbuildable
                && crate::keys::const_effect_lint_enabled()
                && let Some(callee) = self.const_initialiser_cost(&val)
            {
                {
                    let fn_name = id.to_lowercase();
                    diagnostic!(
                        self.lexer,
                        Level::Advice,
                        code = "const-reevaluated",
                        "constant '{id}' is re-evaluated at EVERY reference — a file-scope \
                         constant is an inlined expression, not a once-computed value, so \
                         `{callee}` runs again for each use"
                    );
                    self.lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Conditional,
                        title: format!("compute it once in a function that caches: `fn {fn_name}() -> … {{ … }}`"),
                        condition: Some("the initialiser is expensive or has an effect you want to happen once".to_string()),
                        edit: None,
                        concept: "const",
                        concept_ref: "@F18",
                    });
                }
            }
            // A declared type says nothing of the value: `const K: fn(integer) -> integer = f;`
            // above `fn f` has its type and no value yet.
            self.untyped_constant = self.sweeping_headers()
                && (tp.has_unknown() || Self::constant_carries_no_slot(&mut val));
            if self.first_pass && !self.sweeping_bodies() {
                // detect a name collision before calling `add_def`,
                // which would otherwise panic with `Dual definition of <name>`.
                let mut existing = self.data.def_nr(&id);
                // @PLN22 Phase 2 — shadow a prelude/import name of the same key.
                if self.prelude_shadowed(&id) {
                    existing = u32::MAX;
                }
                if self.release_unseen_stub(existing, &id) {
                    existing = u32::MAX;
                }
                if existing == u32::MAX {
                    let c_nr = self.data.add_def(&id, self.lexer.pos(), DefType::Constant);
                    self.data.set_returned(c_nr, tp);
                    self.data.bodies[c_nr as usize].code = val;
                } else if self.data.def_type(existing) == DefType::Unknown
                    && matches!(
                        self.data.definitions[existing as usize].returned,
                        Type::Unknown(_)
                    )
                {
                    // `@FR-F-Order` — a read above the declaration (`P.x`, a struct constant's field) left a
                    // stub for the name: the constant ADOPTS it, as `parse_struct` and an enum
                    // variant do (loft#801, loft#1046), and pass 2 reads the use against it.
                    let c = existing as usize;
                    self.data.definitions[c].position = *self.lexer.pos();
                    self.data.definitions[c].def_type = DefType::Constant;
                    self.data.note_stub_adopted(existing);
                    self.data.definitions[c].returned = tp;
                    self.data.bodies[c].code = val;
                } else {
                    let prev_pos = *self.data.def(existing).position();
                    let prev_kind = self.data.def(existing).def_type().described();
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "constant '{id}' conflicts with {prev_kind} of the same name \
                         already defined at {prev_pos} — pick a different name"
                    );
                }
            } else {
                // The SECOND pass's initialiser is the one that gets pasted — for every
                // kind of constant, not just the vector one.
                //
                // A constant is stored as IR and inlined at each reference, so whatever
                // the declaration resolved to is what every use gets.  Pass 1 resolves it
                // against an INCOMPLETE definition table by construction: a name declared
                // later in the file, or in a sibling module the aggregator has not
                // finished exporting, is not there yet.  `create_var` answers `u16::MAX`
                // at file scope (no frame to allocate in), so the unresolved name froze
                // into the stored IR as `Var(u16::MAX)` and the type froze as `Unknown`.
                // Pass 2 derived the right value and threw it away.
                //
                // What that cost, all from one mechanism (`@FR-F-Order`): an integer or single
                // constant panicked the variable allocator at `index 65535`, a text or
                // boolean one printed EMPTY, and one initialised from a function declared
                // below it printed `null` — no diagnostic on any of the silent three.
                //
                // The vector kind needs it for the same reason in a different costume (pass-1
                // field offsets are placeholders).  One rule for one fact:
                // pass 2 sees every declaration, so pass 2's answer wins.  The type is
                // re-stored with it — `const N = later() * 2;` picks its operator from the
                // callee's return type, which pass 1 does not have.
                //
                // The struct-valued kind too (`@FR-H-ConstRecord`): its body is the constant
                // store's literal, built from pass 2's field offsets.
                //
                // The body sweep's answer stands the same way for a constant the header sweep
                // could not type (`read_forward_constant`): pass 2 then reads a use above the
                // declaration at its type.
                let c_nr = self.data.def_nr(&id);
                if c_nr != u32::MAX && self.data.def(c_nr).def_type() == DefType::Constant {
                    // Written straight into the slot rather than through `set_returned`,
                    // which is set-once: `data.reset()` between passes keeps definitions,
                    // so pass 1's answer is still sitting there and this is a REPLACEMENT.
                    self.data.definitions[c_nr as usize].returned = tp;
                    self.data.bodies[c_nr as usize].code = val;
                }
            }
            self.vars = outer_vars;
            self.lexer.token(";");
            true
        } else {
            false
        }
    }

    /// Read the function name after `fn`.  In user code only identifiers are accepted.
    /// In the default library, `assert` and `panic` are also allowed even though they are
    /// keywords — they remain real functions with call-site file/line injection.
    /// `@FR-Op-Def` (@PLN182) — an `operator` definition is checked where it is written, so
    /// one that compiles backs its form: its name is a form the language offers today, its
    /// first parameter is `self` of a type declared in the same source (`@FR-Op-Home`), and
    /// its shape is the form's (`@FR-Op-Shape`).  The forms not built yet are refused here by
    /// name, with what each will back.
    #[expect(
        clippy::too_many_lines,
        reason = "one check per operator form, each refusal beside the form it guards"
    )]
    fn check_operator_definition(
        &mut self,
        fn_name: &str,
        arguments: &[crate::data::Argument],
        result: &Type,
    ) {
        if self.refuse_operator_name(fn_name) {
            return;
        }
        // `@FR-Op-Hook` — a hook's shape is checked where the compiler reaches it
        // (`check_drop_signature`, the format target's `lit` and `hole_<kind>`).
        if matches!(fn_name, "drop" | "copy" | "lit") || fn_name.starts_with("hole_") {
            return;
        }
        if fn_name.starts_with("to_") && fn_name != "to_text" {
            self.check_conversion_definition(fn_name, arguments, result);
            return;
        }
        let visible: Vec<&crate::data::Argument> = arguments
            .iter()
            .filter(|a| !a.label().starts_with("__"))
            .collect();
        // The symbol the form is written with, and how its signature is spelled in a message.
        let (symbol, other, answers) = match fn_name {
            "compare" => ("<", "T", "Ordering"),
            "plus" => ("+", "U", "V"),
            "minus" => ("-", "U", "V"),
            "divided_by" => ("/", "U", "V"),
            "remainder" => ("%", "U", "V"),
            "negate" => ("-", "U", "V"),
            "next" => ("for", "U", "E?"),
            "to_text" => ("\"{x}\"", "text", "text"),
            _ => ("*", "U", "V"),
        };
        let Some(first) = visible.first().filter(|a| a.name == "self") else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`operator {fn_name}` is a method: its first parameter is `self`, the type \
                 `{symbol}` is written on — `operator {fn_name}(self: T, other: {other}) -> \
                 {answers}`"
            );
            return;
        };
        if matches!(fn_name, "next" | "to_text") {
            self.check_unary_operator_shape(fn_name, &visible, result);
            if self.default {
                return; // `@FR-Op-Std` — the stdlib marks its own, on built-in types too
            }
        }
        if self.default {
            return;
        }
        // `@FR-Op-Shape` — `self` is the operand itself.  A `&` link to a type of the program's
        // own is no built-in type, so it gets its own cure rather than `Op-Home`'s.
        if let Type::RefVar(linked) = first.typedef.base()
            && matches!(linked.base(), Type::Reference(..) | Type::Enum(..))
        {
            let plain = linked.source_name(&self.data);
            diagnostic!(
                self.lexer,
                Level::Error,
                "`operator {fn_name}` takes `self` as the operand itself, not a `&` link to it: \
                 write `self: {plain}` — `operator {fn_name}(self: {plain}, …)`"
            );
            return;
        }
        let own = match first.typedef.base() {
            Type::Reference(d, _) | Type::Enum(d, _, _) => Some(*d),
            _ => None,
        }
        .filter(|d| {
            self.default
                || !crate::file_access::is_stdlib_source(self.data.def(*d).position().file.as_str())
        });
        // `@FR-Op-Home` (@C206) — a built-in `self` where the other operand is a type of this
        // source: only this source can write the pair, and nothing is commuted.
        if own.is_none()
            && let Some(right) = self.data.builtin_left_operand(
                fn_name,
                &visible.iter().map(|a| &a.typedef).collect::<Vec<_>>(),
            )
        {
            self.check_operator_shape(fn_name, symbol, visible.len(), result, right);
            return;
        }
        let Some(own) = own else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`operator {fn_name}` defines `{symbol}` for a type of its own package, and \
                 `{}` is not one; a built-in type already has its {}{}",
                first.typedef.source_name(&self.data),
                if fn_name == "compare" {
                    "order"
                } else {
                    "arithmetic"
                },
                // `@FR-Op-Home` (@C206) — the one built-in `self` a definition may take.
                if visible.len() == 2 && fn_name != "negate" {
                    if fn_name == "plus" && matches!(first.typedef.base(), Type::Text(_)) {
                        ", and a text's `+` appends any value"
                    } else {
                        "; a built-in `self` takes a definition only where the other operand is \
                         a struct or enum of this package"
                    }
                } else {
                    ""
                }
            );
            return;
        };
        // An instance of a generic struct (`Pair<T>`, `Pair<integer>`) is minted wherever it is
        // first spelled; its home is its template's (`@FR-Op-Home`, @PLN236 P5-G1).
        let home = self.data.method_family(own);
        if self.data.def(home).source != self.data.def(self.context).source {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`operator {fn_name}` on `{}` can only be defined where `{}` is declared; call \
                 an ordinary method by name instead",
                self.data.def(home).name(),
                self.data.def(home).name()
            );
            return;
        }
        if self.refuse_plain_enum_compare(fn_name, &first.typedef, own) {
            return;
        }
        if matches!(fn_name, "next" | "to_text") {
            return; // shape checked above
        }
        self.check_operator_shape(fn_name, symbol, visible.len(), result, own);
    }

    /// `@FR-Op-EnumNum`, `@C204` — a plain enum is ordered by its declaration, the order its
    /// `<`, a keyed collection and a walk already use, so a `compare` of its own would give it
    /// a second order: refused where it is written, naming the two ways to sort otherwise.
    /// Answers whether it refused.
    fn refuse_plain_enum_compare(&mut self, fn_name: &str, self_tp: &Type, own: u32) -> bool {
        if fn_name != "compare"
            || !matches!(self_tp.base(), Type::Enum(_, false, _))
            || !crate::keys::enum_declared_order_enabled()
        {
            return false;
        }
        let t = self.data.def(own).name().to_string();
        diagnostic!(
            self.lexer,
            Level::Error,
            "`{t}` is ordered by its declaration, so it takes no `operator compare`: sort by \
             another order with `sort_by` and a key, or give that order to a struct that holds a \
             `{t}`"
        );
        true
    }

    /// `@FR-Op-Shape` — the parameter count and result an arithmetic, unary or `compare`
    /// definition must have, on `own`, the type it is defined for.
    fn check_operator_shape(
        &mut self,
        fn_name: &str,
        symbol: &str,
        params: usize,
        result: &Type,
        own: u32,
    ) {
        let t = self.data.def(own).name().to_string();
        if fn_name == "negate" {
            // `@FR-Op-Shape` — the unary form takes `self` alone and answers a value.
            if params != 1 || matches!(result.base(), Type::Void) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`operator negate` takes `self` alone and answers the result of `-x`: \
                     `operator negate(self: {t}) -> V`"
                );
            }
            return;
        }
        if fn_name != "compare" {
            // `@FR-Op-Shape` — an arithmetic form takes `self` and the right operand, and
            // answers a value.
            if params != 2 || matches!(result.base(), Type::Void) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`operator {fn_name}` takes `self` and the right operand of `{symbol}`, and \
                     answers the result: `operator {fn_name}(self: {t}, other: U) -> V`"
                );
            }
            return;
        }
        let ordering = self.data.def_nr("Ordering");
        // A nullable `Ordering?` is refused: `a < b` needs an answer for every pair.
        let answers_ordering = !matches!(result, Type::Optional(_))
            && matches!(result.base(), Type::Enum(d, false, _) if *d == ordering);
        if params != 2 || !answers_ordering {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`operator compare` takes `self` and the value it is compared with, and \
                 answers an `Ordering`: `operator compare(self: {t}, other: {t}) -> Ordering`"
            );
        }
    }

    /// What a program's `fn Op…` of `arity` parameters would have meant, and what to write
    /// instead: the operator it does not define, and the cure; `None` for a name that backs no
    /// operator.
    fn retired_operator_cure(fn_name: &str, arity: usize) -> Option<(&'static str, String)> {
        Some(match fn_name {
            "OpLt" | "OpLe" | "OpGt" | "OpGe" => (
                "does not define `<`, `<=`, `>` or `>=`",
                "write `operator compare(self: T, other: T) -> Ordering`".to_string(),
            ),
            "OpAdd" => (
                "does not define `+`",
                "write `operator plus(self: T, other: U) -> V`".to_string(),
            ),
            "OpMin" if arity == 2 => (
                "does not define `-`",
                "write `operator minus(self: T, other: U) -> V`".to_string(),
            ),
            "OpMul" => (
                "does not define `*`",
                "write `operator times(self: T, other: U) -> V`".to_string(),
            ),
            "OpEq" | "OpNe" => (
                "is not called by `==` or `!=`, which compare the type field by field",
                // @C134 — no type redefines `==`: the cure is the name, never an operator.
                "give it a lower-case name (`same_second(self, other)`) and call it by name"
                    .to_string(),
            ),
            "OpNot" => (
                "is not called by `!x`, which asks whether the value is present",
                "give it a lower-case name and call it where you meant it".to_string(),
            ),
            "OpIndex" => (
                "does not define `x[i]`",
                "give the type a named method".to_string(),
            ),
            "OpMin" => (
                "does not define the unary `-`",
                "write `operator negate(self: T) -> V`".to_string(),
            ),
            "OpDiv" => (
                "does not define `/`",
                "write `operator divided_by(self: T, other: U) -> V`".to_string(),
            ),
            "OpRem" => (
                "does not define `%`",
                "write `operator remainder(self: T, other: U) -> V`".to_string(),
            ),
            "OpPow" | "OpLand" | "OpLor" | "OpEor" | "OpSLeft" | "OpSRight" | "OpBitNot"
            | "OpAppend" => (
                "does not define its operator, which a type cannot define yet",
                "give it a lower-case name and call it by name".to_string(),
            ),
            _ => {
                let conversion = fn_name
                    .strip_prefix("OpConv")
                    .or_else(|| fn_name.strip_prefix("OpCast"))
                    .and_then(|rest| rest.split_once("From"))
                    .filter(|(to, from)| !to.is_empty() && !from.is_empty());
                let (to, _) = conversion?;
                // The stdlib's conversion names abbreviate the base types (`OpConvIntFromX`).
                let (target, shown) = match to {
                    "Int" | "Long" => ("integer".to_string(), "integer".to_string()),
                    "Bool" => ("boolean".to_string(), "boolean".to_string()),
                    "Text" | "Float" | "Single" | "Character" => {
                        (to.to_lowercase(), to.to_lowercase())
                    }
                    other => (crate::data::Data::snake_case_name(other), other.to_string()),
                };
                (
                    "does not define an `as` conversion",
                    format!("write `operator to_{target}(self: S) -> {shown}`"),
                )
            }
        })
    }

    /// `@FR-Op-Hook` (C23-R1) — the hook a `fn OpDrop` or `fn OpCopy` on `self` was written
    /// for, in the spelling that was a hook before `operator drop` and `operator copy`.
    fn hook_spelled_as_fn(
        fn_name: &str,
        arguments: &[crate::data::Argument],
    ) -> Option<&'static str> {
        let on_self = arguments
            .iter()
            .find(|a| !a.label().starts_with("__"))
            .is_some_and(|a| a.name == "self");
        match fn_name {
            "OpDrop" if on_self => Some("drop"),
            "OpCopy" if on_self => Some("copy"),
            _ => None,
        }
    }

    /// `@FR-Op-Hook` (C23-R1) — `fn OpDrop` is no hook: refused, naming the `operator` to write,
    /// with the edit `loft fix --apply` makes.  Compiled as a plain function it would be a
    /// release the compiler never calls, so it is refused, not passed over.
    fn refuse_hook_spelled_as_fn(
        &mut self,
        form: &str,
        fn_at: crate::lexer::Position,
        name_at: crate::lexer::Position,
    ) {
        let old = if form == "drop" { "OpDrop" } else { "OpCopy" };
        diagnostic_at!(
            self.lexer,
            &name_at,
            Level::Error,
            code = "hook-written-as-fn",
            "`fn {old}` is not a hook: write `operator {form}`, which the compiler calls on its \
             own and no program calls by name"
        );
        // `fn OpDrop` → `operator drop`: the keyword through the name, when both share a line.
        let edit = (fn_at.line == name_at.line && name_at.pos >= fn_at.pos).then(|| {
            crate::diagnostics::Edit {
                line: fn_at.line,
                col: fn_at.pos,
                len: name_at.pos - fn_at.pos + u32::try_from(old.len()).unwrap_or(0),
                text: format!("operator {form}"),
            }
        });
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: if edit.is_some() {
                crate::diagnostics::FixKind::Mechanical
            } else {
                crate::diagnostics::FixKind::Conditional
            },
            title: format!("write `operator {form}` where `fn {old}` stands"),
            condition: edit
                .is_none()
                .then(|| "the declaration's `fn` and its name stand on one line".to_string()),
            edit,
            concept: "drop hooks",
            concept_ref: "@F115",
        });
    }

    /// `@FR-Op-Std` (C23-R6) — a program's function name is lower case, `Op…` included: the
    /// capitals are refused as `fn FooBar`'s are.  Where the name was written for a hook or an
    /// operator the refusal names what to write: `operator drop`, `operator plus`, `operator
    /// to_<type>`.
    fn refuse_op_named_function(
        &mut self,
        fn_name: &str,
        arguments: &[crate::data::Argument],
        fn_at: crate::lexer::Position,
        name_at: crate::lexer::Position,
    ) {
        if let Some(form) = Self::hook_spelled_as_fn(fn_name, arguments) {
            self.refuse_hook_spelled_as_fn(form, fn_at, name_at);
            return;
        }
        let arity = arguments
            .iter()
            .filter(|a| !a.label().starts_with("__"))
            .count();
        let Some((now, cure)) = Self::retired_operator_cure(fn_name, arity) else {
            diagnostic_at!(
                self.lexer,
                &name_at,
                Level::Error,
                "Expect function names to be in lower case style"
            );
            return;
        };
        diagnostic_at!(
            self.lexer,
            &name_at,
            Level::Error,
            code = "retired-operator-function",
            "`fn {fn_name}` {now}, and a function's name is lower case: {cure}"
        );
        let conversion = fn_name.starts_with("OpConv") || fn_name.starts_with("OpCast");
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: cure,
            condition: Some(format!(
                "`{fn_name}` was written to give the type its operator"
            )),
            edit: None,
            concept: if conversion {
                "type conversions"
            } else {
                "operators"
            },
            concept_ref: if conversion { "@F5" } else { "@F37" },
        });
    }

    /// `@FR-Op-Conv` (@PLN182) — `operator to_<name>(self: S) -> T` drives `x as T`: the
    /// suffix is `T`'s conversion name (`Data::conversion_name`), `self` is the only parameter,
    /// and S or T is a type of this source — a conversion INTO the source's own type may take a
    /// foreign `self` (`operator to_date_time(self: text) -> DateTime`), so only `DateTime`'s
    /// package defines it.
    fn check_conversion_definition(
        &mut self,
        fn_name: &str,
        arguments: &[crate::data::Argument],
        result: &Type,
    ) {
        let visible: Vec<&crate::data::Argument> = arguments
            .iter()
            .filter(|a| !a.label().starts_with("__"))
            .collect();
        let named = self.data.conversion_name(result.base());
        // `@FR-Op-Conv` with `@FR-I-Narrow` (C26) — a narrowed integer (a regime file's
        // `integer`, an `i32`, a `u8`) has no conversion of its own: the cure is the 64-bit
        // one, which a cast into the narrowed integer converts through and then narrows.
        if named.is_none() && matches!(result.base(), Type::Integer(_)) {
            let r = result.source_name(&self.data);
            let s = visible
                .first()
                .map_or_else(|| "S".to_string(), |a| a.typedef.source_name(&self.data));
            diagnostic!(
                self.lexer,
                Level::Error,
                "`operator {fn_name}` answers `{r}`, a narrowed integer, which has no conversion \
                 of its own: declare `operator to_integer(self: {s}) -> i64`, and `x as {r}` \
                 converts through it, then narrows (`as {r}?` gives the value or null)"
            );
            return;
        }
        if named.as_deref() != Some(&fn_name["to_".len()..]) {
            let answers = named.map_or_else(
                || "a type it names".to_string(),
                |n| {
                    format!(
                        "`{}`, whose conversion is `to_{n}`",
                        result.source_name(&self.data)
                    )
                },
            );
            diagnostic!(
                self.lexer,
                Level::Error,
                "`operator {fn_name}` answers {answers}: the name after `to_` is the type the \
                 conversion answers, in snake case (`to_date_time` answers `DateTime`)"
            );
            return;
        }
        let Some(first) = visible
            .first()
            .filter(|a| a.name == "self" && visible.len() == 1)
        else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`operator {fn_name}` converts `self` and nothing else: `operator {fn_name}(self: \
                 S) -> {}`",
                result.source_name(&self.data)
            );
            return;
        };
        if self.default {
            return;
        }
        let here = self.data.def(self.context).source;
        let own = |t: &Type| match t.base() {
            Type::Reference(d, _) | Type::Enum(d, _, _) => self.data.def(*d).source == here,
            _ => false,
        };
        if !own(&first.typedef) && !own(result) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`operator {fn_name}` converts `{}` to `{}`, and neither is a type of this \
                 package: a conversion is defined with the type it converts from or into",
                first.typedef.source_name(&self.data),
                result.source_name(&self.data)
            );
        }
    }

    /// `@FR-Op-Shape` for the forms a single value reaches: `next(self) -> E?` drives `for e
    /// in x`, and `to_text(self) -> text`, `to_text(self, spec: text) -> text` or
    /// `to_text(self, spec: text, width: integer) -> text` drives `"{x}"` and `"{x:spec}"`.
    fn check_unary_operator_shape(
        &mut self,
        fn_name: &str,
        visible: &[&crate::data::Argument],
        result: &Type,
    ) {
        // `@FR-Op-Shape` — `next` answers the item and null when the walk is done.  An answer
        // with no null at all — a non-null `boolean`, two-state — never ends a `for` (a
        // cursor's advance, which is a plain `fn next`).  A non-null `integer`, `text` or
        // record still ends through its null sentinel (loft#1310), warned where it stores one.
        let ok = if fn_name == "next" {
            visible.len() == 1
                && !matches!(result.base(), Type::Void)
                && !(matches!(result, Type::Boolean))
        } else {
            // `@FR-F-Spec` — `(self)`, `(self, spec: text)`, or `(self, spec: text, width:
            // integer)`, which also receives the hole's width.
            matches!(result.base(), Type::Text(_))
                && (visible.len() == 1
                    || (visible.len() >= 2
                        && visible.len() <= 3
                        && matches!(visible[1].typedef.base(), Type::Text(_))
                        && (visible.len() == 2
                            || matches!(visible[2].typedef.base(), Type::Integer(_)))))
        };
        // `@FR-F-Spec-One` — a type has ONE `operator to_text`, and its shape decides what a
        // hole hands it.  Two shapes made the first one written win: every spec was refused
        // where the second asked for it.  Reported at each definition after the first.
        if ok
            && fn_name == "to_text"
            && let Type::Reference(d, _) | Type::Enum(d, _, _) = visible[0].typedef.base()
        {
            // The type's key names the first definition; a later one is stored apart.
            let first = self.data.def_nr(&self.data.method_key(
                *d,
                &crate::data::Data::op_key("to_text"),
                1,
            ));
            if first != u32::MAX && first != self.context && self.data.def(first).operator_form() {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`{}` already has an `operator to_text`: a type has one, and its shape \
                     decides what a hole hands it — `(self)` nothing, `(self, spec: text)` the \
                     spec, `(self, spec: text, width: integer)` the spec and the width",
                    self.data.def(*d).name()
                );
            }
        }
        if !ok {
            let want = if fn_name == "next" {
                "`operator next(self: T) -> E?`, answering null when the walk is done — a \
                 cursor that advances and answers whether it did is a plain `fn next`"
            } else {
                "`operator to_text(self: T) -> text`, `operator to_text(self: T, spec: text) \
                 -> text` for `\"{x:spec}\"`, or `operator to_text(self: T, spec: text, width: \
                 integer) -> text` to receive the hole's width too"
            };
            diagnostic!(
                self.lexer,
                Level::Error,
                "`operator {fn_name}` has the wrong shape: {want}"
            );
        }
    }

    /// The table's names not built yet: the form each will back.
    const OPERATOR_FORMS_NOT_BUILT: &[(&str, &str)] = &[
        ("at", "`x[i]`"),
        ("set_at", "`x[i] = v`"),
        ("slice", "`x[a..b]`"),
        ("key_range", "a keyed slice"),
        ("power", "`**`"),
        ("bit_and", "`&`"),
        ("bit_or", "`|`"),
        ("bit_xor", "`^`"),
        ("bit_not", "`~`"),
        ("shift_left", "`<<`"),
        ("shift_right", "`>>`"),
    ];

    /// Does `refuse_operator_name` refuse `fn_name` — `equals`, a form not built yet, or a name
    /// that is no form at all?  Asked before the definition exists, so a refused name never
    /// meets another definition of it (`index` is a stdlib name).
    fn backs_no_form(fn_name: &str) -> bool {
        fn_name == "equals"
            || Self::OPERATOR_FORMS_NOT_BUILT
                .iter()
                .any(|(n, _)| *n == fn_name)
            || !crate::data::Data::is_operator_form_name(fn_name)
    }

    /// `@FR-Op-Def`'s name half: a form of the table not built yet is refused by name, saying
    /// what it will back, and a name that is no form at all is refused as one.  Answers whether
    /// it refused.
    fn refuse_operator_name(&mut self, fn_name: &str) -> bool {
        let placed = Self::OPERATOR_FORMS_NOT_BUILT;
        // @C134 (owner) — `==` is always structural, for every type at every depth; no
        // type defines it, so a deep comparison of its own is a named method.
        if fn_name == "equals" {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`==` is always structural, for every type: there is no `operator equals` — write \
                 a named method (`same_second(self, other)`) and call it"
            );
            return true;
        }
        if let Some((_, form)) = placed.iter().find(|(n, _)| *n == fn_name) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`operator {fn_name}` will back {form}, which a type cannot define yet; \
                 declare it with `fn` as an ordinary method for now"
            );
            return true;
        }
        if !crate::data::Data::is_operator_form_name(fn_name) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{fn_name}` is not an operator: `operator` takes the name of the form it backs \
                 — `compare` for `<`, `<=`, `>` and `>=`, `plus` for `+`, `minus` for `-`, \
                 `times` for `*`, `divided_by` for `/`, `remainder` for `%`, `negate` for a \
                 unary `-`, `next` for `for e in x`, `to_text` for \
                 `\"{{x}}\"`, `to_<type>` for `x as <type>`; declare an ordinary method with `fn`"
            );
            return true;
        }
        false
    }

    fn parse_fn_name(&mut self) -> Option<String> {
        if let Some(name) = self.lexer.has_identifier() {
            return Some(name);
        }
        if self.default {
            if self.lexer.has_token("assert") {
                return Some("assert".to_string());
            }
            if self.lexer.has_token("panic") {
                return Some("panic".to_string());
            }
        }
        // A keyword where the name belongs.  Say which word and why it is taken, then go on
        // parsing the definition under a name no call can spell (`#` cannot occur in a loft
        // identifier), so this one error stands alone instead of a second "unexpected"
        // report against a definition that is otherwise well formed.
        // The message does not describe what the word does today: `assert`, `panic`, `sizeof`
        // and `debug_assert` are reserved so the language can give them more meaning later, and
        // an error that spelled out the current one would read as a promise not to.
        if let crate::lexer::LexItem::Token(word) = self.lexer.peek().has.clone()
            && crate::lexer::is_keyword(word)
        {
            if matches!(word, "assert" | "panic" | "sizeof" | "debug_assert") {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`{word}` is reserved: the language gives it a meaning of its own, now and in later versions, so a program cannot define a function by that name; choose another name"
                );
            } else {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`{word}` is a keyword and cannot name a function; choose another name"
                );
            }
            self.lexer.cont();
            return Some(format!("{word}#reserved"));
        }
        diagnostic!(
            self.lexer,
            Level::Error,
            "Expect name in function definition"
        );
        None
    }

    /// Parse a generic header — `<T>`, `<T: A + B>`, `<K, V: A>` — after a definition's
    /// name: the ONE header parser.  Empty when no `<` follows.  Each variable carries its
    /// spelling, the interface names bounding it (resolved later, where the definition
    /// exists) and where it is written.
    pub(crate) fn parse_type_var_header(&mut self) -> Vec<HeaderVar> {
        let mut out: Vec<HeaderVar> = Vec::new();
        if !self.lexer.has_token("<") {
            return out;
        }
        loop {
            let at = *self.lexer.peek_pos();
            let Some(tv) = self.lexer.has_identifier() else {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Expected type variable name after '<'"
                    );
                }
                break;
            };
            if !is_camel(&tv) && !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Type variable '{}' must be CamelCase",
                    tv
                );
            }
            // I4: `<T: A + B>` — the raw bound names; resolved where the definition exists.
            let mut bounds: Vec<String> = Vec::new();
            if self.lexer.has_token(":") {
                loop {
                    if let Some(bound_name) = self.lexer.has_identifier() {
                        bounds.push(bound_name);
                    } else if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Expected interface name in type bound"
                        );
                    }
                    if !self.lexer.has_token("+") {
                        break;
                    }
                }
            }
            out.push(HeaderVar {
                name: tv,
                bounds,
                at,
            });
            if !self.lexer.has_token(",") {
                break;
            }
        }
        self.lexer.closing_angle();
        out
    }

    /// Resolve a header variable's bound names to interface definitions, reporting a name
    /// that is no interface.  On the first pass an unknown name is skipped in silence: the
    /// interface may be declared further down, and the second pass reports what is still
    /// unknown.
    fn resolve_bound_names(&mut self, names: &[String]) -> Vec<u32> {
        let mut bounds = Vec::new();
        for bname in names {
            let b_nr = self.data.def_nr(bname);
            if b_nr == u32::MAX {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "'{}' is not a known interface",
                        bname
                    );
                }
            } else if !matches!(self.data.def_type(b_nr), DefType::Interface) {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "'{}' is not an interface — bounds must be interface names",
                        bname
                    );
                }
            } else {
                bounds.push(b_nr);
            }
        }
        bounds
    }

    /// A `struct` or `enum` declares no type variables: a `<…>` after its name is refused
    /// once, where it is written, and read past so the declaration parses.  Reported on the
    /// first pass, which keeps the layout check (skipped once an error stands) from also
    /// reporting the field the variable typed.
    fn refuse_type_var_header(&mut self, kind: &str, id: &str) {
        if !self.lexer.peek_token("<") {
            return;
        }
        let at = *self.lexer.peek_pos();
        let header = self.parse_type_var_header();
        // The declaration's fields may name what its refused header declared: that is this
        // refusal's to report, not `D-Scope`'s a second time.
        self.refused_header_vars = header.iter().map(|v| v.name.clone()).collect();
        if self.first_pass && !header.is_empty() {
            let names: Vec<&str> = header.iter().map(|v| v.name.as_str()).collect();
            diagnostic_at!(
                self.lexer,
                &at,
                Level::Error,
                "{kind} declares no type variables — `{id}<{}>`; a container over any \
                 type is a generic FUNCTION over `vector<{}>`",
                names.join(", "),
                names[0]
            );
        }
    }

    /// Bind one header variable to the placeholder that stands for it (`@FR-G-Gen`: a header
    /// INTRODUCES its variables).  `u32::MAX` when there is nothing to bind (a header the
    /// first pass refused).
    ///
    /// @FR-G-Gen-Scope — the placeholder is minted under a name the source cannot write
    /// (`K#1`), so the variable occupies no spelling: a declaration of the same name — in
    /// this file, another, the stdlib or a REPL session — is neither blocked by it nor
    /// mistaken for it, and inside the header's own definition `def_nr_in_scope` resolves
    /// the spelling to the variable first.
    fn bind_header_var(&mut self, var: &HeaderVar) -> u32 {
        let type_var_name = &var.name;
        let bounds_key = Self::type_var_bounds_key(&var.bounds);
        let claimed = self
            .type_var_holders
            .get(&(type_var_name.clone(), bounds_key.clone()))
            .copied()
            // … and where this parser did not mint it, the Data it continues knows.
            .or_else(|| self.data.holder_for_spelling(type_var_name, &bounds_key));
        // A placeholder an older Data minted under the bare spelling is still reused when its
        // bounds match; any other definition under the spelling is the program's own and
        // is no concern of the header's (@FR-G-Gen-Scope).
        let existing = self.data.def_nr(type_var_name);
        let existing = if existing != u32::MAX && self.data.is_type_var_placeholder(existing) {
            existing
        } else {
            u32::MAX
        };
        if let Some(holder) = claimed {
            // This exact `(spelling, bounds)` header has been seen — on the other
            // pass, or in another function declaring the same variable the same way.
            self.data.type_var_bound_keys.insert(holder, bounds_key);
            return holder;
        }
        // `@FR-G-Gen`: this header INTRODUCES the variable.  It may reuse the
        // placeholder the spelling already names, but only while that placeholder
        // stands for the same bound set — a second bound set is a second variable
        // and needs a placeholder of its own, because the placeholder is what keys
        // the bound-method stubs.
        // Where this parser has no record of the placeholder — it was minted by another parse
        // whose Data this one continues (a prepared or cached stdlib) — the placeholder's OWN
        // recorded bounds decide: reused blind, a `<T>` took a stdlib `<T: Ordered>`'s
        // placeholder and, once a variable's bounds live on its placeholder (@PLN165 C2), its
        // bound as well — an unbounded `a == b` compiled and a `boolean` was refused as not
        // `Ordered`.
        let reusable = existing != u32::MAX
            && self.type_var_bounds.get(&existing).map_or_else(
                || self.placeholder_bounds_key(existing) == bounds_key,
                |b| *b == bounds_key,
            );
        let holder = if reusable {
            existing
        } else if !self.first_pass {
            // Placeholders are minted on the first pass; reaching here on the
            // second means the first refused this header, and there is nothing
            // to bind.
            u32::MAX
        } else {
            // register the type variable as a struct so parse_type
            // resolves it to Reference(d, []).  The definition is never
            // compiled — it only exists for the template's type resolution.
            //
            // Always under a name the source cannot write, since `#` is not an
            // identifier character, so `T#1` is reachable only through this header
            // (@FR-G-Gen-Scope).
            //
            // Uniqueness is asked PROGRAM-WIDE, not of this source: the
            // placeholder is registered as a store structure under
            // `__typevar_<name>`, and that registry is not keyed by source.
            let mut n = 1;
            let mut name = format!("{type_var_name}#{n}");
            while self.data.name_taken_anywhere(&name) {
                n += 1;
                name = format!("{type_var_name}#{n}");
            }
            let tv_nr = self.data.add_def(&name, self.lexer.pos(), DefType::Struct);
            self.data
                .set_returned(tv_nr, Type::Reference(tv_nr, crate::data::Deps::none()));
            tv_nr
        };
        if holder != u32::MAX {
            self.type_var_holders
                .insert((type_var_name.clone(), bounds_key.clone()), holder);
            self.data
                .type_var_bound_keys
                .insert(holder, bounds_key.clone());
            self.type_var_bounds.insert(holder, bounds_key);
        }
        holder
    }

    /// The bound-set key (`Parser::type_var_bounds_key`'s spelling) of the bounds a type-variable
    /// placeholder carries on its own definition — the record that travels with the Data
    /// (@PLN165 C2), where this parser's own map may not.
    fn placeholder_bounds_key(&self, holder: u32) -> String {
        let names: Vec<String> = self.data.definitions[holder as usize]
            .bounds
            .iter()
            .map(|b| self.data.def(*b).name().to_string())
            .collect();
        Self::type_var_bounds_key(&names)
    }

    /// `@FR-Op-Const` (@C205, @PLN236 P5-R3) — is `a` an operand an `operator` holds read-only?  Every
    /// operand of a form that answers a value ([`crate::data::Data::operator_form_answers_value`])
    /// whose write would reach the caller's value (`@FR-F-ParamHeap`: a struct that is not a
    /// value struct, a vector, a keyed collection).  A value struct, a scalar and a text are the
    /// operator's own values already, so a write to one changes nothing the caller holds and
    /// stays admitted.
    fn const_operand(&self, is_operator: bool, written: &str, a: &crate::data::Argument) -> bool {
        is_operator && self.data.holds_operand_const(written, &a.name, &a.typedef)
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    // @F16 — functions & declarations (pub, parameters, return)
    pub(crate) fn parse_function(&mut self) -> bool {
        let fn_at = *self.lexer.peek_pos();
        // @PLN182 — `operator` takes `fn`'s place: a function in its definition, an operator
        // in its use.
        let mut version = self.group_version.take();
        let is_operator = if version.is_some() || self.lexer.has_token("fn") {
            false
        } else if self.lexer.has_token("operator") {
            true
        } else {
            return false;
        };
        let name_at = *self.lexer.peek_pos();
        let Some(fn_name) = version
            .as_ref()
            .map(|v| v.name.clone())
            .or_else(|| self.parse_fn_name())
        else {
            return false;
        };
        // `@PLN251` H2 — a header is part of its function's text: a parameter default calls
        // (`t = mk(k)`).  The sweep collects what it reads up to the body (`skip_body`).
        self.lexer.mentions = self
            .sweeping_headers()
            .then(std::collections::BTreeSet::new);
        // `@FR-Op-Def` — an `operator` whose name backs no form is refused in the second pass by
        // the name as written; its definition takes a private name so that it collides with
        // nothing first (`operator index(…)` met the stdlib's `index`).
        let (fn_name, written_name) =
            if is_operator && !self.default && Self::backs_no_form(&fn_name) {
                (format!("__refused_operator_{fn_name}"), Some(fn_name))
            } else {
                (fn_name, None)
            };
        // `@FR-Op-Name` (@PLN236 C9) — an operator definition is keyed by its form behind a `#`
        // (`Data::op_key`), so it is reached only through the form and its name stays free.
        let (fn_name, written_name) = if is_operator && written_name.is_none() {
            (crate::data::Data::op_key(&fn_name), Some(fn_name))
        } else {
            (fn_name, written_name)
        };
        let as_written = written_name.clone().unwrap_or_else(|| fn_name.clone());
        // Marked or not: an unmarked `fn to_<t>` is what `as` names in its refusal (`@FR-Op-Mark`).
        if !self.default && as_written.starts_with("to_") && as_written != "to_text" {
            self.data.user_operator_conversions = true;
        }
        crate::timeout::checkpoint_parse_fn(
            self.lexer.pos().file.as_str(),
            name_at.line,
            &fn_name,
            self.first_pass,
        );
        self.vars = Function::new(&fn_name, self.lexer.pos().file.as_str());
        // @PLN25 E2 — clear any type-var from a previous function before parsing
        // this one; set below if this function is generic.
        self.cur_type_vars.clear();
        if let Some(v) = &mut version {
            self.cur_type_vars = std::mem::take(&mut v.type_vars);
        }
        if version.is_none() && !self.default && !is_lower(&fn_name) && !is_op(&fn_name) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Expect function names to be in lower case style"
            );
        }
        // detect `<T>` type parameter after function name.
        // @F25 — generics: type variables, inferred from the call's arguments.
        let header = if version.is_some() {
            Vec::new()
        } else {
            self.parse_type_var_header()
        };
        let is_generic = !header.is_empty();
        let type_var_name = header.first().map(|v| v.name.clone()).unwrap_or_default();
        // @PLN165 C2 — a header declares a LIST of variables (`<K, V>`); each is bound on its
        // own, carries its own bounds, and is inferred from the parameters that name it.
        // `LOFT_NO_SEVERAL_VARS=1` refuses a header with more than one again.
        let several = header.len() > 1 && !crate::keys::several_vars_enabled();
        if several && !self.first_pass {
            let names: Vec<&str> = header.iter().map(|v| v.name.as_str()).collect();
            diagnostic_at!(
                self.lexer,
                &header[1].at,
                Level::Error,
                "`{fn_name}` declares {} type variables (`{}`), and a generic function declares \
                 one — `<{}>`",
                header.len(),
                names.join("`, `"),
                header[0].name
            );
        }
        // @PLN217 — a standard-library function without a loft body binds the runtime, which
        // computes in 64 bits: under the regime its signature keeps the 64-bit `integer` /
        // `float`, as an `Op…` declaration's `__word` does, and a 32-bit caller's answer is
        // narrowed where the call returns (`width32_call_result`).
        let wide_binding = self.default && self.data.width32() && self.body_less_ahead();
        self.machine_types = wide_binding;
        let mut arguments = Vec::new();
        let mut implicit_const: Vec<u16> = Vec::new();
        if let Some(v) = &mut version {
            arguments = std::mem::take(&mut v.arguments);
        } else if self.lexer.token("(") {
            // register the type variable as a struct so parse_type
            // resolves it to Reference(d, []).  The definition is never
            // compiled — it only exists for the template's type resolution.
            if is_generic {
                for var in &header {
                    // @PLN25 E2 — the placeholder is recorded here (valid in both passes:
                    // it is added on the first and found again on the second) so
                    // `e2_nullable_elem` leaves a generic `vector<T>` dense.  It is also
                    // what `parse_type` resolves the spelling to from here on, which is
                    // what keeps two headers writing `T` apart.  A header the first pass
                    // refused binds nothing.
                    let holder = self.bind_header_var(var);
                    if holder != u32::MAX {
                        if !var.bounds.is_empty() && crate::keys::several_vars_enabled() {
                            let early_bounds: Vec<u32> = var
                                .bounds
                                .iter()
                                .filter_map(|bname| {
                                    let b_nr = self.data.def_nr(bname);
                                    (b_nr != u32::MAX
                                        && matches!(self.data.def_type(b_nr), DefType::Interface))
                                    .then_some(b_nr)
                                })
                                .collect();
                            self.data.definitions[holder as usize].bounds = early_bounds;
                        }
                        self.cur_type_vars.push((var.name.clone(), holder));
                    }
                }
            }
            if !self.parse_arguments(&fn_name, &mut arguments) {
                self.machine_types = false;
                return true;
            }
            self.lexer.token(")");
            // `@FR-Op-Const` (@C205) — an operand the operator holds read-only IS a `const`
            // parameter: the body's writes and every hand-off of it read that one flag, so the
            // operand may go on to another operator's operand or a `const` parameter, and a
            // caller may hand the operator a `const` value.
            for (a_nr, a) in arguments.iter_mut().enumerate() {
                if !a.constant && self.const_operand(is_operator, &as_written, a) {
                    a.constant = true;
                    implicit_const.push(a_nr as u16);
                }
            }
        }
        // The entry point takes nothing, or the invocation arguments as one `vector<text>`.
        //
        // `State::execute_argv` fills exactly that one shape: it pushes a TEXT vector before
        // the return address when `main` declares a single vector parameter, and pushes
        // nothing otherwise.  Every other signature was still accepted and simply never
        // filled — `main(who: text)` read `""`, two integers read whatever the frame held,
        // and a `text` among two crashed on a corrupt store reference.  A `vector` of any
        // OTHER element type is the same fault one step on: the text vector is pushed into a
        // slot typed for something else (loft#1172).
        //
        // Refused rather than filled, because none of these shapes does anything today: there
        // is no argument to lose.  Reading them is `args: vector<text>`.
        if !self.default && !self.first_pass && fn_name == "main" {
            let visible: Vec<&crate::data::Argument> = arguments
                .iter()
                .filter(|a| !a.label().starts_with("__work_") && !a.label().starts_with("__ref_"))
                .collect();
            let supported = visible.is_empty()
                || (visible.len() == 1
                    && matches!(&visible[0].typedef,
                                Type::Vector(inner, _) if matches!(inner.base(), Type::Text(_))));
            if !supported {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`main` takes no parameters, or one `vector<text>` for the invocation \
                     arguments — `fn main(args: vector<text>)`.  Any other signature is never \
                     filled, so it would read empty or worse"
                );
            }
        }
        // `D-Every-Var` (@PLN165 C1): every declared variable appears in SOME parameter,
        // which is where a call infers it from.  It replaces the first-parameter rule: the
        // binding reads every parameter (`Parser::bind_template`), so the first is not special.
        let mut unnamed_var = false;
        if is_generic && several {
            // Refused at the header; the rules below are about one variable.
        } else if is_generic && !arguments.is_empty() {
            // The HEADER's variable, not whatever the spelling names globally: two headers
            // writing `T` bind two placeholders, and the parameters were resolved against
            // this one.
            let unnamed: Vec<String> = self
                .cur_type_vars
                .iter()
                .filter(|(_, h)| {
                    !arguments
                        .iter()
                        .any(|a| self.data.type_mentions(&a.typedef, *h))
                })
                .map(|(n, _)| crate::data::Data::type_var_spelling(n).to_string())
                .collect();
            unnamed_var = !unnamed.is_empty();
            if unnamed_var && !self.first_pass {
                // @C126 — a type variable binds from any parameter, and a generic may declare
                // several.
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "type variable {} of `{fn_name}` appears in no parameter — a call infers a \
                     type variable from its arguments, so each must name one \
                     (`fn {fn_name}<{}>(x: {}, …)`)",
                    unnamed[0],
                    unnamed[0],
                    unnamed[0]
                );
            }
        } else if is_generic && arguments.is_empty() && !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Generic function must have at least one parameter of type {}",
                type_var_name
            );
        }
        self.context = if self.sweeping_bodies() {
            // `@FR-F-Order` — the header sweep declared it; this walk reads its body.
            self.swept_fn(&fn_at)
        } else if let Some(v) = &version {
            self.declare_version(v, &arguments)
        } else if self.default && self.first_pass && is_op(&fn_name) {
            self.data.add_op(&mut self.lexer, &fn_name, &arguments)
        } else if self.first_pass {
            let d = self.data.add_fn(&mut self.lexer, &fn_name, &arguments);
            self.note_swept_fn(&fn_at, d);
            if is_generic && d != u32::MAX {
                self.data.definitions[d as usize].def_type = DefType::Generic;
            }
            // A user-defined conversion `fn OpConvXFromY` / `fn OpCastXFromY`
            // is a global stored `n_OpConv…`, so it skipped `add_op` and never entered the
            // `possible` map that `convert`/`cast` search.  Register it (by type-matched
            // prefix) so `value as T` and implicit conversions dispatch a user `S → T`,
            // exactly like a built-in — the loop in `convert` still matches on arg/return type.
            // `@FR-Op-Std`, C132 — only the stdlib's `OpConv…` / `OpCast…` convert; a program
            // converts with `operator to_<t>` (`@FR-Op-Conv`).
            if d != u32::MAX && self.default {
                if fn_name.starts_with("OpConv") {
                    self.data.register_possible("OpConv", d);
                } else if fn_name.starts_with("OpCast") {
                    self.data.register_possible("OpCast", d);
                }
            }
            d
        } else if self.default && is_op(&fn_name) {
            self.data.def_nr(&fn_name)
        } else {
            self.data.get_fn(&fn_name, &arguments)
        };
        if self.context == u32::MAX {
            self.machine_types = false;
            return false;
        }
        self.fn_name_at.insert(self.context, name_at);
        // @PLN244 — the deviation markers above it are this routine's.
        self.routine_marks_at = None;
        self.data.definitions[self.context as usize].marks =
            std::mem::take(&mut self.routine_marks);
        self.data.definitions[self.context as usize]
            .loop_marks
            .clear();
        // @FR-F-Test (C23-R10) — `#test` marks a zero-parameter function as a test.
        if std::mem::take(&mut self.test_mark) {
            if is_operator || !arguments.is_empty() {
                diagnostic_at!(
                    self.lexer,
                    &fn_at,
                    Level::Error,
                    "`#test` marks a function the test runner calls with nothing: `{fn_name}` takes \
                     parameters, so it cannot be a test"
                );
            } else {
                self.data.definitions[self.context as usize].test_mark = true;
            }
        }
        if is_operator {
            self.data.definitions[self.context as usize].operator_form = true;
        }
        // loft#1538's shape: a template refused at its declaration answers its declared
        // return at a call, which the declaration's own refusal explains.
        if (several || unnamed_var) && !self.first_pass {
            self.refused_templates.insert(self.context);
        }
        // @PLN86 §7.2 (F7) — now the function's def_nr exists, key each parsed parameter
        // `…#default` lock by `(this fn, param index)`.  First pass only (definitions
        // resolve there); the call-site gate reads `param_locks` on the second pass.
        if self.first_pass {
            for (idx, token) in std::mem::take(&mut self.pending_param_locks) {
                self.param_locks.insert((self.context, idx as u32), token);
            }
            // @PLN187 — each parameter keeps where its declared type names an alias.  Drained,
            // not taken: the buffer is reused by every function, not allocated per function.
            if self.context != u32::MAX {
                let attrs = &mut self.data.definitions[self.context as usize].attributes;
                for (a, fact) in attrs.iter_mut().zip(self.pending_param_facts.drain(..)) {
                    a.fact = fact;
                }
            }
            self.pending_param_facts.clear();
        }
        // @PLN115 tail — now `self.context` (the fn's def_nr) is known, record each
        // parameter's DECLARATION occurrence: `Local{fn_def, var_nr}` at the signature
        // name.  The param arg-index IS its var_nr (pass 2 re-types params by index —
        // `change_var_type(a_nr, …)`), so no var-table lookup is needed.  Pass 2 only
        // (the recording pass); populated only when recording (else the vec is empty).
        if !self.first_pass {
            for (idx, pos, len) in std::mem::take(&mut self.pending_param_positions) {
                self.record_decl(
                    &pos,
                    len,
                    crate::resolution::Resolution::Local {
                        fn_def: self.context,
                        var_nr: idx,
                    },
                );
            }
        }
        // @PLN86 step 1.2 — record the sandbox profile for a host-designated
        // function so the admission walk (and the nesting guard, 0.1) know this
        // def is restricted.  Designation is host-controlled — `fn:<name>`, or a
        // path selector matching this def's source file (#631) — never from the
        // source, so a script cannot mark itself.  Re-derived on every pass
        // (def_sandbox is cleared at parse start).
        let src_file = self.data.def(self.context).position().file;
        if let Some(profile) = self
            .sandbox
            .designation_for(&fn_name, src_file.as_str())
            .map(str::to_string)
        {
            self.def_sandbox.insert(self.context, profile);
            // @PLN86 step 0.1 — enter restricted parsing for this def's body: the
            // nesting guard activates and its depth state starts fresh.
            self.in_sandbox = true;
        } else {
            self.in_sandbox = false;
        }
        // Every def's nesting is counted from its own body (`crate::limits::LIMIT`).
        self.parse_depth = 0;
        self.depth_overflowed = false;
        self.depth_trip_mark = None;
        // Plan-17 phase 01 (B) — bound resolution + t-stub creation now
        // happens on BOTH passes.  Before, this block was gated on
        // `!self.first_pass`, leaving `definitions[ctx].bounds` empty
        // on first pass.  The body parser's bounded-T method-dispatch
        // path (`fields.rs::field` I7) then couldn't find the t-stub,
        // returned `Type::Unknown(0)`, and the receiving variable
        // stayed Unknown — `s + "!"` after `s = x.to_text()` then
        // failed with "No matching operator '+' on 'unknown(0)' and
        // 'text'".  By resolving on first pass too, the t-stub exists
        // when the body parses on first pass and the dispatch returns
        // the bound's declared return type.
        //
        // First-pass forward-decl tolerance: if a bound's interface
        // hasn't been declared yet (forward reference), `def_nr` returns
        // u32::MAX.  We skip the diagnostic on first pass (it'll fire
        // again on second pass with all defs visible) but still install
        // any bounds we CAN resolve so the body can dispatch.
        // I4: resolve each variable's bound names to interface def_nrs.  The definition's
        // `bounds` are its FIRST variable's (what a one-variable reader has always asked);
        // every variable's own are on its placeholder (@PLN165 C2), which is where
        // `has_bound_for_method` and satisfaction read them — a placeholder stands for one
        // (spelling, bound set) pair, so the two never disagree.
        for (i, var) in header.iter().enumerate() {
            if var.bounds.is_empty() {
                continue;
            }
            let bounds = self.resolve_bound_names(&var.bounds);
            if i == 0 {
                self.data.definitions[self.context as usize]
                    .bounds
                    .clone_from(&bounds);
            }
            // I7/I8.1: Create T-parameterized stubs for each bound interface's methods so
            // the body parser can emit `Value::Call(t_stub_nr, ...)` for method/op calls on T.
            // `re_resolve_call` then substitutes these with the concrete type's implementation.
            if let Some(&(_, holder)) = self.cur_type_vars.iter().find(|(n, _)| *n == var.name) {
                if holder != u32::MAX && crate::keys::several_vars_enabled() {
                    self.data.definitions[holder as usize]
                        .bounds
                        .clone_from(&bounds);
                }
                self.create_bound_method_stubs(holder, &bounds);
            }
        }
        let mut returned_not_null = false;
        let mut returned_const = false;
        let mut returned_ref = false;
        self.pending_forward_return.clear();
        self.type_fact = AliasFact::Plain;
        let mut result = if self.lexer.has_token("->") {
            self.keeps_forward_args = true;
            let (tp, rr, rc, rnn) = self.parse_def_return_type(self.data.def_nr(&fn_name));
            self.keeps_forward_args = false;
            returned_ref = rr;
            returned_const = rc;
            returned_not_null = rnn;
            tp
        } else {
            Type::Void
        };
        self.machine_types = false;
        if wide_binding && self.context != u32::MAX {
            self.data.mark_wide_instance(self.context);
        }
        // A refused `operator` definition's parameters are not linted: the refusal names what
        // to write (`self: T` for a `&self`), and "remove the &" would say it twice.
        let mut operator_refused = false;
        if is_operator && !self.first_pass {
            let written = written_name.as_deref().unwrap_or(&fn_name);
            let before = self.lexer.diagnostics().error_count();
            self.check_operator_definition(written, &arguments, &result);
            operator_refused = self.lexer.diagnostics().error_count() > before;
        }
        if !is_operator && !self.first_pass && !self.default && is_op(&fn_name) {
            self.refuse_op_named_function(&fn_name, &arguments, fn_at, name_at);
        }
        // `@FR-G-NoRefParam` — a generator takes no `&` parameter.  Its call binds the arguments
        // into a frame that runs LATER, and a `&` parameter writes through to the caller's
        // place — so the generator would hold a reference into a
        // frame it can outlive (`fn outer() -> iterator<integer> { v = [1]; gen(v) }`).  The
        // interpreter ran it with that dangling risk and `--native` failed with a rustc error in
        // code the author cannot read.  Nothing is lost: a struct or vector argument is already
        // SHARED (`(F-Param*)`), so a generator that advances a caller's cursor takes the record
        // (`fn tokens(c: Cursor)`, writing `c.pos`) — which lives in a store and cannot dangle.
        if !self.first_pass
            && matches!(result.base(), Type::Iterator(..))
            && let Some(a) = arguments
                .iter()
                .find(|a| matches!(a.typedef.base(), Type::RefVar(_)))
        {
            diagnostic!(
                self.lexer,
                Level::Error,
                "a generator cannot take the `&` parameter `{}` — it runs after the call has \
                     returned, and could outlive the variable the `&` names; pass the value \
                     instead (a struct or vector argument is shared, so a generator can advance a \
                     caller's record: `fn {fn_name}(c: Cursor) -> …` writing `c.pos`), or yield \
                     what the caller needs",
                a.name
            );
        }
        // @FR-G-Gen — a keyed collection over the type variable (`hash<T[key]>`) names a FIELD
        // of `T` as its key, and a type variable has no fields until it is instantiated, so no
        // monomorph can resolve it.  Refused here, where it is written: the definition used to
        // compile and drop out of every call's candidates, so each call reported the function
        // as unknown and nothing pointed at the declaration.
        if is_generic && !self.first_pass && !self.cur_type_vars.is_empty() {
            let tvs: Vec<u32> = self.cur_type_vars.iter().map(|(_, h)| *h).collect();
            let keyed_over_tv = |t: &Type| {
                t.any_node(&mut |n| {
                    // `@FR-N-Shape` — a keyed collection is a SHAPE, alike for `τ` and `τ?`.
                    matches!(n.base(),
                        Type::Hash(d, _, _)
                        | Type::Sorted(d, _, _)
                        | Type::Index(d, _, _)
                        | Type::Radix(d, _, _)
                        | Type::Trie(d, _, _) if tvs.contains(d))
                })
            };
            let at = arguments
                .iter()
                .find(|a| keyed_over_tv(&a.typedef))
                .map(|a| format!("parameter `{}`", a.name))
                .or_else(|| keyed_over_tv(&result).then(|| "the return type".to_string()));
            if let Some(at) = at {
                self.refused_templates.insert(self.context);
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "{at} is a keyed collection over the type variable {type_var_name}, and its \
                     key names a field that {type_var_name} does not have until it is \
                     instantiated — declare the collection over a concrete record type \
                     (`hash<Entry[key]>`)"
                );
            }
        }
        // @FR-G-Gen — a method whose receiver IS the type variable (`fn show<T>(self: T)`) is
        // stored under the placeholder's key, `t_1T_show`, and a method call looks its method
        // up on the RECEIVER's type, so no call can ever reach it: each call reported an
        // unknown field of whatever it was called on.  Refused where it is written.  A
        // receiver built over the variable (`self: vector<T>`) is keyed on `vector` and works.
        if is_generic && !self.first_pass && arguments.first().is_some_and(|a| {
            a.name == "self"
                && matches!(a.typedef.peel_link(), Type::Reference(d, _) if self.is_header_type_var(*d))
        }) {
            self.refused_templates.insert(self.context);
            diagnostic!(
                self.lexer,
                Level::Error,
                "a method's receiver cannot be the type variable {type_var_name} itself — a \
                 method is found on the receiver's type, and {type_var_name} is not a type \
                 until it is instantiated; write `fn {fn_name}<{type_var_name}>(x: \
                 {type_var_name})` and call it as `{fn_name}(x)`"
            );
        }
        // @C123 — `both` as a first parameter is deprecated: `self` already gives a function both
        // call spellings, so the two names meant one thing.  Still accepted, meaning exactly
        // `self`, and warned — a warning gates a library's CI, which is how published uses are
        // found and renamed.
        if !self.first_pass && arguments.first().is_some_and(|a| a.name == "both") {
            diagnostic!(
                self.lexer,
                Level::Warning,
                code = "both-receiver-deprecated",
                "`both` as a first parameter is deprecated — `self` already gives `{fn_name}` \
                 both call spellings, `x.{fn_name}(…)` and `{fn_name}(x, …)`; rename the \
                 parameter to `self`"
            );
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "rename the parameter to `self`, and its uses in the body".to_string(),
                condition: Some(
                    "every `both` the body reads is renamed with it — the calls do not change"
                        .to_string(),
                ),
                edit: None,
                concept: "functions",
                concept_ref: "@F16",
            });
        }
        // @PLN102 Phase 3 (N-Domain) — the domain-partial math fns are declared `-> τ?` in the
        // stdlib (they yield the reserved null out of their real domain). When LOFT_NULLFLOW is
        // OFF, strip the `?` so their return stays non-null and the default surface is byte-
        // identical until the flag flips default-on. Self-contained fns only (no desugar cascade):
        // sqrt / asin / acos. (pow / log — and their desugar consumers exp / ln / log2 / log10 —
        // land with the constant-in-domain elision, step 3.5.)
        if !crate::keys::ndomain_enabled()
            && matches!(result, Type::Optional(_))
            && matches!(
                fn_name.as_str(),
                "sqrt" | "asin" | "acos" | "ln" | "log" | "log2" | "log10" | "pow"
            )
        {
            result = result.base().clone();
        }
        // @PLN86 P6.2 — the call-gate capability link in the SIGNATURE, after the output
        // (`-> int fs#read`, or a void fn's `) fs#update`): a first-class part of the
        // contract beside the params + return, NOT in the `#native`/`#impure`/`#wasm`
        // implementation plumbing.  A restricted caller needs this granted to CALL the
        // function (`admit_capabilities`); passing arguments is part of the call.  After
        // an output, only `;` / `{` / a link is legal, so a leading identifier is
        // unambiguously a link.  Re-read each pass, so set unconditionally.
        if let Some(token) = self.try_cap_link() {
            self.data.definitions[self.context as usize].cap = token;
        }
        // Plan-14 phase 07 (P234 runtime): when the declared return type
        // is `Type::Tuple(elems)` and any element carries a lifetime
        // concern (Text, Reference, Vector, Enum-struct, keyed
        // collection, RefVar, or a nested tuple containing one of
        // those), rewrite the return type to `Reference(__tuple<…>)`
        // — the synthetic struct that loft already creates via
        // `data.tuple_def(...)` for stored tuples (P189b path).
        // The function then returns a DbRef and all existing
        // `ref_return` / `text_return` ownership-transfer machinery
        // applies unchanged.  Pure-value tuples skip the rewrite and
        // keep using Rust's tuple ABI (the T1.8a path for shapes
        // like `(integer, integer)`).
        //
        // Skip for generic templates — `T` resolves later to a concrete
        // type which may or may not have lifetime concerns; rewriting
        // pre-specialisation would freeze the wrong shape.  Mirrors the
        // generic-template guard in `block_result` (control.rs ~line 426)
        // that excludes generic templates from `ref_return` /
        // `text_return`.
        let is_generic_template =
            self.context != u32::MAX && self.data.def_type(self.context) == DefType::Generic;
        // A7.1: a pure-value tuple wider than the 8-byte primitive return slot is
        // boxed the same way, but ONLY for a par worker (loft#808).  Par dispatch
        // carries a worker result home through per-route buffers that cover ≤8-byte
        // primitives, text, fn-refs and references and nothing else, so a bare
        // `(integer, integer)` return has nowhere to ride; routing it through the
        // synthetic struct puts it on the reference route with the lifetime-bearing
        // case from Phase 07.  Safe after P236's fix (work-ref unification across If
        // branches in `parser/control.rs::unify_if_branches_work_refs`); without it,
        // `min_max(...) -> (integer, integer) { if cond { (a, b) } else { (c, d) } }`
        // loses the if/else's value on `--native`, because each branch's separate
        // synthetic-struct work-ref drops it.
        //
        // Everywhere ELSE the boxing is pure cost: it turns `(float, float, float)`
        // into a store record claimed and freed on every call, so the SAME arithmetic
        // ran ~5.6x slower crossing a function boundary than inline (loft#808 measured
        // 728ms vs 129ms on `--ship`; the local compiles to a real Rust
        // `(f64, f64, f64)`).  A tuple return keeps Rust's tuple ABI unless it is a
        // worker's.  See `Parser::par_worker_defs` for why the set is complete here on
        // pass 2 and topped up between the passes.
        //
        // P196 follow-up (2026-05-12): exclude tuples that contain a
        // `Type::Function` element from the size>8 trigger.  Function
        // values are 16 bytes (u32 d_nr + DbRef closure ref), so any
        // tuple containing one trips size>8 even when the OTHER
        // elements are pure primitives — but the synthetic struct
        // wrapping breaks at the assignment site `Pair { v: pp }` where
        // `Pair.v: (fn, integer)` stays as a bare tuple type but
        // `pp: Reference(__tuple<fn, integer>)` after the rewrite.
        // The `has_lifetime_concern` arm still fires for Text / Reference /
        // Vector / etc. elements that genuinely need by-reference passing;
        // only the size-driven trigger is narrowed.
        let needs_tuple_rewrite = matches!(&result, crate::data::Type::Tuple(elems)
            if elems.iter().any(crate::data::has_lifetime_concern)
                || (self.par_worker_defs.contains(&self.context)
                    && u32::from(crate::variables::size(&result, &crate::data::Context::Argument)) > 8
                    && !elems.iter().any(|e| matches!(e, crate::data::Type::Function(..)))));
        // @PLN85 generic-tuple-return-fix.md — a generic template whose return SHAPE
        // is already concrete (`-> (text, text)`, no `T` in any element) is not the
        // "T resolves later" case the skip guards; let it ride the same promotion the
        // non-generic gets so the monomorph inherits it (sites 1 + 3 + block_result).
        // Only a shape that DEPENDS on `T` (`-> (T, T)`) defers to instantiation.
        let generic_return_promotable =
            !is_generic_template || !self.return_shape_depends_on_type_var(&result);
        if generic_return_promotable && needs_tuple_rewrite {
            result = self.boxed_tuple_return(result);
        }
        let returned_fact = std::mem::take(&mut self.type_fact);
        if !self.first_pass && self.context != u32::MAX {
            self.begin_final_body(self.context);
        }
        self.vars
            .append(&mut self.data.bodies[self.context as usize].variables);
        // `@FR-O-Borrow-Final`: a variable's dependencies are the ones its FINAL pass computed — pass 2
        // starts from clean lists, and keeps pass 1's apart as a lookahead record.
        if !self.first_pass {
            self.vars.strip_carried_deps();
        }
        if self.declares() {
            self.data.set_returned(self.context, result);
            self.data.definitions[self.context as usize].returned_not_null = returned_not_null;
            self.data.definitions[self.context as usize].returned_fact = returned_fact;
            self.data.definitions[self.context as usize].returned_const = returned_const;
            self.data.definitions[self.context as usize].returned_ref = returned_ref;
            // @PLN236 value-or-place census: `-> const &T` / `-> &const T`.
            if returned_ref && returned_const && crate::vp_census::on() {
                let at = *self.data.def(self.context).position();
                let tp = self.data.def(self.context).returned.source_name(&self.data);
                self.vp_report_named("return:const-amp", "", &at, &tp);
            }
            for (stub, args) in self.take_forward_args() {
                self.forward_generic_returns
                    .push((self.context, stub, args));
            }
        }
        // Dep inference for native methods: if a native fn (no body, `;`-terminated)
        // has a `self` parameter and returns the same struct-enum type, the return
        // borrows from self's store.  Mark dep=[0] (self attribute) so
        // inline_struct_return can distinguish accessors (dep non-empty, borrow)
        // from constructors (dep empty, own).
        if self.first_pass && self.lexer.peek_token(";") {
            let def = &self.data.definitions[self.context as usize];
            if let Some(self_attr) = def.attributes().first()
                && self_attr.name == "self"
                && let Type::Enum(ret_nr, true, dep) = def.returned()
                && dep.is_empty()
                && let Type::Enum(self_nr, true, _) = &self_attr.typedef
                && ret_nr == self_nr
            {
                self.data.definitions[self.context as usize].returned =
                    Type::Enum(*ret_nr, true, crate::data::Deps::attrs(vec![0]));
            }
        }
        self.fn_has_body = !self.lexer.has_token(";");
        if self.fn_has_body {
            for (a_nr, a) in arguments.iter().enumerate() {
                if self.first_pass {
                    let v_nr = self.create_var(a.var_name(), &a.typedef);
                    if v_nr != u16::MAX {
                        self.vars.become_argument(v_nr);
                        self.var_usages(v_nr, false);
                        // @PLN40 const-model — `p: const T` (const before the type) is
                        // VALUE-const: a read-only borrow.  Mutation through `p` is
                        // rejected (step 3 base-resolution), but a rebind `p = other`
                        // re-points the local slot and is allowed.  Set on BOTH passes:
                        // a text arg's read-only-borrow auto-promotion (parse_assign_op)
                        // is decided on the FIRST pass, so the flag must exist by then to
                        // suppress promotion and let the write reach the const guard.
                        if a.constant {
                            self.vars.set_value_const(v_nr);
                        }
                    }
                } else {
                    // A parameter naming a generic struct declared BELOW (`l: Later<integer>`
                    // above `struct Later<T>`) was a stub on pass 1, which the signature and the
                    // variable kept; this pass names the instance (@PLN165 D7).
                    let ctx = self.context as usize;
                    if a_nr < self.data.definitions[ctx].attributes.len()
                        && self
                            .data
                            .names_unresolved(&self.data.definitions[ctx].attributes[a_nr].typedef)
                        && !self.data.names_unresolved(&a.typedef)
                    {
                        self.data.definitions[ctx].attributes[a_nr].typedef = a.typedef.clone();
                        self.vars.set_type(a_nr as u16, a.typedef.clone());
                    }
                    self.change_var_type(a_nr as u16, &a.typedef);
                    if a.constant {
                        self.vars.set_value_const(a_nr as u16);
                    }
                    if implicit_const.contains(&(a_nr as u16)) {
                        self.const_operands.insert((self.context, a_nr as u16));
                    }
                }
            }
            // @PLN187 — a parameter declared with an alias abstract here holds that alias.
            self.seed_abstract_params();
            // @PLAN59 / H1 phase 1 — the unconditional heap-return buffer:
            // every BODY-carrying plain fn returning Reference / Vector /
            // struct-Enum gets its hidden `__retbuf` attribute + backing
            // argument var at signature parse, so arity is fixed before ANY
            // caller parses.  `ref_return` binds a promoted local to it by
            // renaming the ATTR and retiring this placeholder var (probes
            // C3/C6 in plans/59-return-abi).  Excluded: native decls (`;`,
            // handled by the enclosing branch), ops / `#rust`-templated fns
            // (implemented in Rust, never promoted — their ABI must not
            // change), generic templates (specialisations never promote,
            // I9-var), lambdas (separate parse path, no earlier callers).
            // `@FR-I-Break` — a parameter written `iterator<T[#break]>` declares the function
            // may end the loop walking it: its hidden flag comes from the signature, right after
            // the visible parameters (a call through a function value hands it there), so a
            // `pub` function, a lambda and a function value can break once it says so.
            if self.first_pass {
                self.declare_break_flags();
            }
            if self.first_pass
                && generic_return_promotable
                && matches!(
                    self.data.def_type(self.context),
                    DefType::Function | DefType::Generic
                )
                && self.data.def(self.context).rust().is_empty()
                && !self.data.def(self.context).returned_ref
                // loft#938 gate 1 of 5 — `ret_promo_base` peels `Optional(Vector)` so a
                // NULLABLE collection return gets the buffer too.  Identity while
                // `LOFT_NULLABLE_RETBUF` is off, which is the default.
                // loft#1934 — a RECORD return takes no buffer (`Type::takes_ret_buffer`).
                && self.data.def(self.context).returned().takes_ret_buffer()
            {
                // The buffer's own type is the BASE: it is storage, and storage is never
                // absent.  The RETURN keeps its `?` — a null answer is a value the caller
                // reads, not a buffer it fails to receive.
                let ret = self
                    .data
                    .def(self.context)
                    .returned()
                    .ret_promo_base()
                    .clone();
                // The body sweep reads a body into the signature the header sweep declared,
                // which holds the buffer already; only its variable is this walk's.
                if !self.sweeping_bodies() || self.data.attr(self.context, "__retbuf") == usize::MAX
                {
                    let a = self.data.add_attribute(
                        &mut self.lexer,
                        self.context,
                        "__retbuf",
                        ret.clone(),
                    );
                    self.data.definitions[self.context as usize].attributes[a].hidden = true;
                    self.data.definitions[self.context as usize].attributes[a].name_made = true;
                }
                let v = self.create_var(VarName::made("__retbuf"), &ret);
                if v != u16::MAX {
                    self.vars.become_argument(v);
                    self.var_usages(v, false);
                    self.vars.mark_used(v);
                }
            }
            self.shadow_by_value_params();
            if !self.first_pass {
                // Plan-22 phase 02d-iii.e — ACTIVATE the type
                // flip.  After this point, every mutated-scalar-
                // capture local in this function carries
                // `Reference(__cell_<T>, [])` instead of its
                // original scalar type.  Lambdas inside the body
                // will snapshot the flipped type into
                // `capture_context`, so phase 02c's auto-Reference
                // closure-record encoding fires correctly.
                //
                // Reads (parent body + closure body): wrapped by
                // 02d-iii.b's `auto_deref_boxed_scalar` hook in
                // `parse_var`.  Writes (parent body): wrapped by
                // 02d-iii.d's `maybe_prepend_cell_alloc` hook in
                // `parse_assign_op` (alloc on first-set; existing
                // `towards_set` → `call_to_set_op` machinery
                // emits the OpSet<T> via the auto-deref'd LHS
                // pattern).  Writes (closure body): handled
                // for free by the same machinery.
                //
                // The void-return write-back path in
                // `parse_call_ref` is gated to skip boxed-scalar
                // attributes — propagation goes through the
                // shared cell DbRef, not via per-call slot copy.
                self.flip_scalars_to_box_types();
                // `@FR-L-Escape` — a struct holding a capturing closure may be RETURNED: the
                // closure record leaves inside it and takes its adopted captures along
                // (`@FR-L-CapOwn`; the claim moves them, the struct's teardown releases them,
                // a copy of the struct copies them — `Stores::claim_child_rec`,
                // `remove_claims`, `copy_claims`).
            }
            self.vars.mark_declared_parameters(&self.data, self.context);
            // `@FR-F-Order` — the header sweep declares; the body is read once every header is.
            if self.sweeping_headers() {
                self.data.bodied_ahead.insert(self.context);
                self.skip_body();
                return self.end_swept_header();
            }
            let errors_before_body = self.lexer.diagnostics().error_count();
            if let Some(v) = &version {
                self.version_links_at = Some(*self.lexer.peek_pos());
                self.lexer.links_ahead(&v.binds);
                for [name, record, field] in &v.links {
                    self.link_parameter(name, record, field);
                }
            }
            self.parse_code();
            // A routine's length, from its `fn` line to the line of the `}` that ends its body.
            if !self.first_pass && !self.default {
                let lines = self.lexer.prev_end_line().saturating_sub(fn_at.line) + 1;
                self.check_routine_length(lines, fn_at.line);
            }
            self.refuse_too_many_variables();
            // A nesting refusal in this body: what the frames above it reported while unwinding
            // over tokens they were not written for is dropped, leaving the one refusal.
            if let Some(mark) = self.depth_trip_mark.take() {
                self.lexer.rewind_diagnostics(mark);
            }
            self.literal_body_constant();
            self.refuse_unmarked_foreign_return();
            self.warn_exposed_writes();
            // #314 — pass-1 sibling of the pass-2 flip above: now that
            // the whole body is parsed, `scalars_to_box` is final;
            // reject any mutated scalar that more than one closure
            // captures (GOALS.md § "Stability trumps features").
            if self.first_pass {
                // #687 — same moment, same reason: a capture's STORAGE also depends on
                // facts that are only final now (whether the binding ended up with a
                // hidden out-parameter of its own).  Runs first: the rejection below
                // consumes this parent's lambda list.
                self.closure_parent_end(self.context);
            }
            // reset transient closure state after each function body.
            // Without this, a lambda inside make_adder leaks last_closure_work_var
            // into the next function parsed (main), causing closure_var_of to
            // return a stale value for add5 = make_adder(5).
            self.last_closure_work_var = u16::MAX;
            if !self.first_pass {
                let body_had_errors = self.lexer.diagnostics().error_count() > errors_before_body;
                // (A link handed beside its record is written through that record.)
                let linked = version.as_ref().is_some_and(|v| !v.links.is_empty());
                self.check_ref_mutations(&arguments, body_had_errors || operator_refused || linked);
                self.warn_empty_body_return(self.context, body_had_errors);
                self.warn_api_per_call_work();
                // Analyse each `let r = parallel_for(...)` site for materialising
                // uses of r and emit a deprecation warning pointing
                // users at the streaming form (fused for-par) or
                // explicit `par_to_vec(...)` (planned phase 11).
                self.check_par_result_singlepass();
            }
        }
        if !self.first_pass {
            // Stub functions with an empty body `{ }` and a `self` parameter are intentional
            // skips (e.g. to silence the "no implementation for variant" warning).
            // Don't warn about unused parameters in that case.
            let is_stub = {
                let def = &self.data.definitions[self.context as usize];
                let def_body = &self.data.bodies[self.context as usize];
                let body_empty =
                    matches!(def_body.code(), Value::Block(bl) if bl.operators.is_empty());
                // @F19 — method dispatch via self / both
                let first_is_self = def.attributes().first().is_some_and(|a| a.name == "self");
                body_empty && first_is_self
            };
            // Each warning pass below seeks the lexer to a diagnostic site
            // (`lexer.to(..)`) without rewinding the actual read cursor.
            // `to()` only moves the *reporting* line/pos, but the tokenizer
            // increments that line on every subsequent physical line it
            // pulls — so a backward seek here silently offsets the line
            // number of every diagnostic emitted for the code that follows
            // (e.g. a later dead-assignment).  Save the true position and
            // restore it once the passes finish so they are position-neutral.
            let warn_pos = self.lexer.at();
            // @PLN107 S1 — observable dead-store classification dump (gated on
            // LOFT_DUMP_READS; no warning). Runs before test_used so the read/write-target
            // split can be inspected against the corpus.
            {
                let ctx = self.context as usize;
                let body = self.data.bodies[ctx].code();
                let fn_name = self.data.definitions[ctx].name();
                crate::use_analysis::debug_dead_store_dump(&self.vars, fn_name, body, &self.data);
            }
            // The lints read the body where it lives: `self.vars`, `self.lexer` and
            // `self.data` are disjoint fields, and the `&mut self` lints below borrow it
            // themselves, so no copy of the body is made per function.
            let ctx = self.context as usize;
            if !is_stub {
                if self.lexer.diagnostics().error_count() == 0 {
                    self.vars.refuse_untyped_members(
                        &mut self.lexer,
                        &self.data,
                        &self.data.bodies[ctx].code,
                    );
                }
                self.vars.test_used(
                    &mut self.lexer,
                    &self.data,
                    &self.data.bodies[ctx].code,
                    self.context,
                );
            }
            // `@FR-R-TailSelf` (@C155) — a self-call in tail position is a jump that reuses the
            // frame.  Where this frame cannot be reused — a parameter or local held in a store,
            // a `&` parameter, a heap result, a generator, a `parallel` block or a closure in
            // the body — the call stays an ordinary call and is WARNED here, on the source
            // shape: a call that stops at `MAX_CALL_DEPTH` holds for small inputs and fails for
            // large ones, so it is never left a call silently, and the warning gates a
            // library's CI.  The predicate is the pass's own (`tail_frame::admit_frame`), so
            // what is warned is exactly what the pass leaves a call.
            if !self.data.definitions[ctx].is_operator()
                && !crate::tail_frame::off()
                && crate::keys::tail_warn_enabled()
            {
                let def = &self.data.definitions[ctx];
                let def_body = &self.data.bodies[ctx];
                // At the call the refusal names, or — for a reason the whole frame carries —
                // the first tail call.
                let first = crate::tail_frame::tail_calls(
                    &def_body.code,
                    self.context,
                    &self.vars,
                    &self.data,
                )
                .into_iter()
                .next();
                let seen = first.is_some();
                let refused = first.and_then(|call| {
                    crate::tail_frame::admit_frame_at(
                        &self.vars,
                        def.returned(),
                        &def_body.code,
                        &self.data,
                        &crate::tail_frame::declared_params(def),
                        self.context,
                    )
                    .err()
                    .map(|(at, _, why)| (at.or(call.at), why))
                });
                // What the parser admits here the pass must find again in the lowered body.
                if seen && refused.is_none() {
                    self.data.tail_self_admitted.insert(self.context);
                } else {
                    self.data.tail_self_admitted.remove(&self.context);
                }
                if let Some((at, why)) = refused {
                    let fn_name = def.name().trim_start_matches("n_").to_string();
                    let msg = format!(
                        "`{fn_name}` calls itself in tail position, but this call stays an \
                         ordinary call, which a development build stops at 10 000 frames: {why}.  Write the \
                         recursion as a loop (`while`), or keep that value outside the frame"
                    );
                    match at {
                        Some(pos) => diagnostic_at!(
                            self.lexer,
                            &pos,
                            Level::Warning,
                            code = "tail-call-not-jumped",
                            "{msg}"
                        ),
                        None => diagnostic!(
                            self.lexer,
                            Level::Warning,
                            code = "tail-call-not-jumped",
                            "{msg}"
                        ),
                    }
                    self.lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Conditional,
                        title: format!("keep it an ordinary call on purpose: bind its value first, `r = {fn_name}(…); r`"),
                        condition: Some(
                            "the recursion stays well under 10 000 frames for every input it is given".to_string(),
                        ),
                        edit: None,
                        concept: "functions",
                        concept_ref: "@F16",
                    });
                }
            }
            // P246 follow-up — UPPER_CASE locals without `const`
            // violate the "UPPER_CASE means immutable constant"
            // convention.  Run once per function in the second pass
            // (after const_param flags are settled).  Takes the body for the
            // same reason `test_used` does: a name the code never mentions is
            // a pass-1 placeholder, not a local of this function.
            self.vars
                .warn_upper_case_locals(&mut self.lexer, &self.data.bodies[ctx].code);
            // Plan-07 phase 4e.2 — undefended fault-site warning.
            // Walks this function's body looking for fault-prone op
            // calls (OpDivInt / OpRemInt / OpGetVector / OpVectorRef /
            // OpTextCharacter) that survived the 4d.1 / 4d.2 / 4e.1
            // swap passes; emits `Level::Warning` unless an easy-proof
            // skip pattern applies.  Silenceable via
            // `LOFT_NO_WARN_RUNTIME=1` env var.  Second-pass only —
            // first pass doesn't have the swap-pass results yet.
            self.warn_undefended_fault_sites();
            // @PLN87 P3 (W4) — a `&` on a heap struct param that is never reassigned
            // has no effect (field mutation propagates regardless).
            self.warn_redundant_amp();
            // @PLN46 W3 — auto-infer `#null_safe` from entry guards (after the warn
            // pass, so this fn's flag is set for LATER callers' walks).
            self.infer_function_null_safe();
            self.warn_function_complexity();
            self.warn_parameter_count();
            self.warn_boolean_flag_cluster();
            self.lexer.to(warn_pos);
        }
        self.lexer.has_token(";");
        let errors = self.lexer.diagnostics().error_count();
        self.parse_rust();
        if !self.fn_has_body && self.lexer.diagnostics().error_count() == errors {
            self.check_has_code(&as_written, &name_at);
        }
        self.check_drop_signature();
        self.data.op_code(self.context);
        self.body_end(self.context);
        self.data.bodies[self.context as usize]
            .variables
            .append(&mut self.vars);
        self.context = u32::MAX;
        // @PLN86 step 0.1 — leave restricted parsing; trusted top-level code that
        // follows is never depth-guarded.
        self.in_sandbox = false;
        true
    }

    /// `@FR-F-Code` — a function has a body, or an annotation that says where its code is
    /// (`#c`, `#native`).  One that has neither is refused here, for every route: a call of it
    /// ran whatever stood at position 0 and answered a wrong number.  A standard-library
    /// declaration may also be a template (`#rust`), a form the compiler lowers (`#builtin`) or a
    /// native this binary carries under its name; one it does not carry is another tree's.
    /// (An interface's method declaration is read by `parse_interface`, not here.)
    fn check_has_code(&mut self, written: &str, at: &Position) {
        if self.first_pass {
            return;
        }
        let def = self.data.def(self.context);
        if !def.native().is_empty() || !def.c_symbol.is_empty() || !def.rust().is_empty() {
            return;
        }
        if !self.default {
            diagnostic_at!(
                self.lexer,
                at,
                Level::Error,
                "`{written}` has no body, and nothing says where its code is — write its body, or \
                 bind it to C code with `#c`"
            );
        } else if !def.is_operator() && !def.builtin && !crate::native::has_builtin(def.name()) {
            diagnostic_at!(
                self.lexer,
                at,
                Level::Error,
                "`{written}` has no body, and this loft binary has no native code for it — \
                 rebuild loft from the tree that owns this standard library"
            );
        }
    }

    /// @PLN24 arc A — `#c "<symbol>" "<c-signature>"`.
    ///
    /// Stores both strings and checks the signature against the loft
    /// declaration it annotates. Every problem is reported, not just the first:
    /// an author fixing a signature wants the whole list, and each message
    /// names the C position so a long parameter list stays navigable.
    ///
    /// The check is the entire safety of this feature. A `#c` call has no
    /// runtime signal — the probe pointed the caller at a wrong arity and at a
    /// variadic function and both returned the *right answer* — so a mistake
    /// that gets past here gets past everything.
    fn parse_c_binding(&mut self) {
        // The cursor drifts to the NEXT definition while the two strings are
        // read, so the annotation's own position is captured up front and every
        // message below points at it — a signature error that pointed at the
        // following `fn` would send the author to the wrong line.
        let at = *self.lexer.pos();
        let Some(symbol) = self.lexer.has_cstring() else {
            diagnostic_at!(
                self.lexer,
                &at,
                Level::Error,
                "Expect the C symbol after #c, e.g. #c \"PQstatus\" \"int(void*)\""
            );
            return;
        };
        let Some(sig_src) = self.lexer.has_cstring() else {
            diagnostic_at!(
                self.lexer,
                &at,
                Level::Error,
                "Expect the C signature after the symbol, e.g. #c \"{symbol}\" \"int(void*)\" — \
                 the signature is required because nothing at runtime can check the binding"
            );
            return;
        };
        let ctx = self.context as usize;
        self.data.definitions[ctx].c_symbol.clone_from(&symbol);
        self.data.definitions[ctx].c_sig.clone_from(&sig_src);
        if self.first_pass {
            // Parameter types are not resolved yet on pass 1, so checking here
            // would report against half-built types.  The strings are stored;
            // pass 2 does the checking.
            return;
        }
        let target = crate::c_signature::CTarget::host();
        let sig = match crate::c_signature::CSignature::parse(&symbol, &sig_src, target) {
            Ok(s) => s,
            Err(e) => {
                diagnostic_at!(self.lexer, &at, Level::Error, "#c signature: {e}");
                return;
            }
        };
        let def = self.data.def(self.context);
        // The SAME filter the interpreter's marshaller uses (`c_call::register`).
        // It has to be: it derives the slot assignment from this list, so a list
        // that differs here would check one binding and call another.
        let params: Vec<crate::data::Type> = def
            .attributes()
            .iter()
            .filter(|a| !a.label().starts_with("__") && !a.name.starts_with('#'))
            .map(|a| a.typedef.clone())
            .collect();
        let ret = def.returned().clone();
        let void_return = matches!(ret, crate::data::Type::Void);
        let twin = self.fn_has_body;
        for problem in
            crate::c_signature::check_for(&self.data, &sig, &params, &ret, void_return, twin)
        {
            diagnostic_at!(self.lexer, &at, Level::Error, "#c \"{symbol}\": {problem}");
        }
    }

    /// loft#2227 — record the type id a `#native`'s heap answer is copied out with when the
    /// native built it in an argument's store (`Definition::native_answer_tp`): a vector's
    /// ELEMENT type, as `OpAppendVector` copies with it, or a record's own type.  Here because
    /// only the parser may register a type (`vector_element_type` mints a narrow element's).
    fn record_native_answer_type(&mut self) {
        let returned = self.data.def(self.context).returned().clone();
        let tp = match returned.base() {
            Type::Vector(elm, _) => self
                .data
                .vector_element_type(elm, &mut self.database)
                .unwrap_or(u16::MAX),
            Type::Reference(d, _) | Type::Enum(d, true, _) => self.data.def(*d).known_type(),
            _ => u16::MAX,
        };
        self.data.definitions[self.context as usize].native_answer_tp = tp;
    }

    // <rust> ::= { '#rust' <string> | '#iterator' <string> <string> }
    // <native> ::= '#native' <string>   (any file)
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_rust(&mut self) {
        loop {
            if !self.lexer.peek_token("#") {
                break;
            }
            // Speculatively consume `#`; revert if the annotation is not recognised.
            let link = self.lexer.link();
            self.lexer.has_token("#");
            let id = self.lexer.has_identifier();
            if id.as_deref() == Some("native") {
                // Capture the cstring's position BEFORE consuming it — once
                // `has_cstring()` returns, the lexer has advanced past the
                // closing quote onto the next token, so a diagnostic at the
                // current cursor would point at the NEXT declaration instead
                // of the offending annotation.
                let sym_pos = self.lexer.peek().position;
                if let Some(sym) = self.lexer.has_cstring() {
                    // Explicit override — for the rare case where the native
                    // symbol differs from the loft fn name (e.g. a
                    // `foo_native` loft wrapper backing the `n_foo` symbol).
                    // If the explicit string EQUALS the canonical
                    // default (the fn's own stored name, `n_<fn>` for a free
                    // fn), it's redundant: a bare `#native` derives the same
                    // symbol.  Reject it so the redundant form can't drift
                    // back in — bare `#native` is the only spelling for the
                    // common case; an explicit string is reserved for a
                    // symbol that genuinely DIFFERS from the fn name.
                    let canonical = self.data.def(self.context).name().to_string();
                    if sym == canonical {
                        diagnostic_at!(
                            self.lexer,
                            &sym_pos,
                            Level::Error,
                            "redundant `#native \"{sym}\"` — the symbol equals the \
                             function name; write a bare `#native` instead (an \
                             explicit string is only for a symbol that differs)"
                        );
                    }
                    self.data.definitions[self.context as usize].native = sym;
                } else {
                    // A bare `#native` defaults the symbol to the
                    // function's own name.  A free `fn foo(...)` is stored as
                    // `n_foo` (see `Data::add_fn`), which IS the conventional
                    // native symbol, so the binding needs no separate string.
                    let default_sym = self.data.def(self.context).name().to_string();
                    self.data.definitions[self.context as usize].native = default_sym;
                }
                self.record_native_answer_type();
            } else if self.default && id.as_deref() == Some("rust") {
                if let Some(c) = self.lexer.has_cstring() {
                    self.data.definitions[self.context as usize].rust = c;
                } else {
                    diagnostic!(self.lexer, Level::Error, "Expect rust string");
                }
            } else if self.default && id.as_deref() == Some("loft") {
                // An operator's `#loft"…"` template: the loft runner's body for it, read by the
                // loft generator of `fill.loft` (@PLN91); the Rust compiler skips it.
                if self.lexer.has_cstring().is_none() {
                    diagnostic!(self.lexer, Level::Error, "Expect loft string");
                }
            } else if self.default && id.as_deref() == Some("iterator") {
                if let Some(init) = self.lexer.has_cstring() {
                    self.data.definitions[self.context as usize].rust = init;
                } else {
                    diagnostic!(self.lexer, Level::Error, "Expect rust init string");
                }
                if let Some(next) = self.lexer.has_cstring() {
                    self.data.definitions[self.context as usize].rust += "#";
                    self.data.definitions[self.context as usize].rust += &next;
                } else {
                    diagnostic!(self.lexer, Level::Error, "Expect rust next string");
                }
            } else if !self.default
                && (id.as_deref() == Some("rust") || id.as_deref() == Some("iterator"))
            {
                // @C87 — `#rust` / `#iterator` are the standard library's templates for its own
                // operators, compiled into loft itself; a library's native part is C, bound
                // with `#c` and built from its `[c] shim`, which reaches every target.  The template
                // strings are consumed so the refusal is the only diagnostic.  @C135 — this is
                // also the door a program would observe representation through: it stays shut,
                // so every representation rewrite may assume no program can tell the forms apart.
                let what = id.unwrap_or_default();
                while self.lexer.has_cstring().is_some() {}
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "#{what} is the standard library's own Rust template, not a library route; \
                     a library's native part is C: bind the function with \
                     `#c \"<symbol>\" \"<signature>\"` and list its source under `[c] shim`"
                );
            } else if id.as_deref() == Some("c") {
                // @PLN24 arc A — `#c "<symbol>" "<c-signature>"` binds this
                // declaration straight to a C symbol.  Both strings are
                // required, and the SIGNATURE is the load-bearing one: the
                // architecture probe (tests/fixtures/c_abi/) showed a runtime
                // caller cannot detect a wrong arity or a variadic mismatch —
                // both returned the right answer by luck — so a `#c` binding is
                // checked here or nowhere.
                //
                // Arc A lands INERT: this parses, checks and stores.  Nothing
                // calls a `#c` function yet, and `native` is deliberately left
                // empty so the Rust dispatch path does not pick it up.
                //
                // A binding IS the implementation, so it has no loft body; one written after a
                // body was ignored on every backend, and is a `#c_twin` misspelled.
                if self.fn_has_body {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a `#c` binding has no body — the C symbol is the function; for a C \
                         version of a loft body, which the C backend calls instead, write \
                         `#c_twin`"
                    );
                }
                self.parse_c_binding();
            } else if id.as_deref() == Some("c_twin") {
                // `#c_twin "<symbol>" "<c-signature>"` (@C-twin): the C backend calls this C
                // routine in place of the function's loft body, which every other backend runs
                // and which states what the routine must answer.  The routine comes from the
                // package's `[c] shim`, bound as a `#c` binding is (`parse_c_binding`).
                if !self.fn_has_body {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a `#c_twin` is a C version of a loft body, and this function has none — \
                         to bind a C symbol as the whole function, write `#c`"
                    );
                }
                self.parse_c_binding();
            } else if matches!(id.as_deref(), Some("hot" | "cold")) {
                // `#hot` / `#cold` — the dispatch priority of a standard-library operator: a hot
                // one runs inline in the lean loop on its registers (`fill::dispatch_lean`), a
                // cold one is rare.  The generator reads it; the language never does.
                let d_nr = self.context;
                let priority = if id.as_deref() == Some("hot") {
                    crate::data::OP_HOT
                } else {
                    crate::data::OP_COLD
                };
                let current = self.data.def(d_nr).op_priority;
                if !(self.default && self.data.def(d_nr).is_operator()) {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "#hot and #cold set the dispatch priority of a standard-library operator"
                    );
                } else if current != crate::data::OP_NORMAL && current != priority {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "an operator is #hot or #cold, not both"
                    );
                } else {
                    self.data.definitions[d_nr as usize].op_priority = priority;
                }
            } else if id.as_deref() == Some("null_safe") {
                // @PLN46 W2 — `#null_safe` asserts every nullable parameter
                // tolerates null and yields a defined result, so a fault-prone
                // expression (`s[i]`) passed DIRECTLY as an argument is not flagged
                // at the call site (the possible-null is the callee's contract).
                self.data.definitions[self.context as usize].null_safe = true;
            } else if id.as_deref() == Some("builtin") {
                // @PLN165 arc E — `#builtin`: the declaration above is a built-in's signature,
                // and a call selecting it — the method spelling included — lowers through the
                // compiler's special form of its name.  The standard library's alone: a
                // program's definition of the name is an ordinary body, reached as one.
                if self.default {
                    self.data.definitions[self.context as usize].builtin = true;
                } else {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "#builtin marks a standard-library declaration the compiler lowers itself; a program's function is its own body"
                    );
                }
            } else if id.as_deref() == Some("superseded") {
                // @PLN102 arc C — `#superseded "Y"` marks this callable as
                // superseded by the successor symbol Y (a bare name, e.g.
                // `write_through`).  Step 1 only PARSES + STORES the name;
                // nothing reads it yet, so it is inert (byte-identical bytecode).
                // A later step steers an OWNED-source caller toward Y, and a
                // `make ci` lint checks Y resolves and this body is a shim over it.
                if let Some(succ) = self.lexer.has_cstring() {
                    self.data.definitions[self.context as usize].superseded = succ;
                } else {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Expect #superseded successor name string, e.g. #superseded \"write_through\""
                    );
                }
            } else if id.as_deref() == Some("pure") {
                // `#pure` declares "no observable side effects, no
                // parent-store writes".  Always par-safe.
                self.data.definitions[self.context as usize].purity = crate::data::Purity::Pure;
            } else if id.as_deref() == Some("impure") {
                // `#impure(category)` classifies the side effect.
                // Five categories: host_io, prng, io, parent_write,
                // par_call.
                if !self.lexer.has_token("(") {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Expect '(' after #impure — use #impure(host_io|prng|io|parent_write|par_call)"
                    );
                    self.lexer.revert(link);
                    break;
                }
                let category = self.lexer.has_identifier();
                let cat = match category.as_deref() {
                    Some("host_io") => crate::data::ImpureCategory::HostIo,
                    Some("prng") => crate::data::ImpureCategory::Prng,
                    Some("io") => crate::data::ImpureCategory::Io,
                    Some("parent_write") => crate::data::ImpureCategory::ParentWrite,
                    Some("par_call") => crate::data::ImpureCategory::ParCall,
                    other => {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Unknown #impure category {:?} — expected host_io|prng|io|parent_write|par_call",
                            other.unwrap_or("(missing)")
                        );
                        self.lexer.revert(link);
                        break;
                    }
                };
                if !self.lexer.has_token(")") {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Expect ')' after #impure category"
                    );
                    self.lexer.revert(link);
                    break;
                }
                self.data.definitions[self.context as usize].purity =
                    crate::data::Purity::Impure(cat);
            } else {
                // Not a recognised annotation — put the `#` back and stop.
                self.lexer.revert(link);
                break;
            }
        }
    }

    /// @PLN125 arc B — check a just-parsed `OpDrop`, the hook a type runs at scope end.
    ///
    /// `OpDrop` is a reserved name rather than an attribute, for the same reason `to_text`,
    /// `OpAdd`, `next` and `OpIndex` are: every other first-grade surface keys behaviour to
    /// a TYPE by the method's name, and the scope-end hook is one more of those.  (The
    /// original sketch proposed a `#drop` attribute; attributes describe a function's
    /// implementation — `#pure`, `#native` — and this describes a type's contract.)
    ///
    /// Two things are checked here because neither can be recovered from later:
    ///
    /// **It must not answer.** A drop runs at a closing brace with no caller left to tell,
    /// and loft has no runtime errors (@C80), so a result would go nowhere.  That is a real
    /// semantic weakening and it is the design: anything whose failure MATTERS stays an
    /// explicit call (`tx.commit()` answers; the scope end does not).  Better to say so at
    /// the declaration than to let an author write a `-> boolean` nobody reads.
    ///
    /// **It must take exactly the receiver.** A drop is called by the compiler, so there is
    /// nowhere for a second argument to come from.
    /// The two hooks the compiler calls on its own — `OpDrop` at a structure's death and
    /// `OpCopy` on the new structure a copy makes (`@FR-H-Copy-Lease`, formal/heap.md) — take
    /// `self` alone and answer nothing, because no caller is there to pass or read anything.
    fn check_drop_signature(&mut self) {
        if self.context == u32::MAX || self.first_pass {
            return;
        }
        let def = self.data.def(self.context);
        let (hook, when) = if def.name().ends_with(crate::data::Data::DROP_SUFFIX) {
            ("operator drop", "runs at scope end")
        } else if def.name().ends_with(crate::data::Data::COPY_SUFFIX) {
            ("operator copy", "runs on the new copy")
        } else {
            return;
        };
        let declared = def
            .attributes()
            .iter()
            .filter(|a| !a.label().starts_with("__"))
            .count();
        let returns = !matches!(def.returned(), Type::Void);
        // The whole body is parsed before either check runs, so the cursor has already
        // reached the NEXT declaration — reporting at it sends the reader to an unrelated
        // function that the message never mentions.  Point at the hook itself.
        let at = *def.position();
        if returns {
            diagnostic_at!(
                self.lexer,
                &at,
                Level::Error,
                "`{hook}` cannot return — it {when} with no caller to answer; \
                 anything whose failure matters stays an explicit call"
            );
        }
        if declared != 1 {
            diagnostic_at!(
                self.lexer,
                &at,
                Level::Error,
                "`{hook}` takes only `self` — the compiler calls it, so a second argument \
                 has nowhere to come from"
            );
        }
        self.refuse_value_struct_drop_without_copy(at);
    }

    /// `@FR-H-Drop-Value` (@C207) — a value struct that declares `operator drop` declares
    /// `operator copy` too.  A value struct is copied where a struct is viewed (a parameter,
    /// `self`, an operator's operands, a field or element read out), and a drop without a copy
    /// forbids every copy (`@FR-H-Copy-Refuse`), so the type would be refused at nearly every
    /// use.  Asked on pass 2, where a copy declared further down already exists.
    fn refuse_value_struct_drop_without_copy(&mut self, at: crate::lexer::Position) {
        let def = self.data.def(self.context);
        if !def.name().ends_with(crate::data::Data::DROP_SUFFIX) {
            return;
        }
        let Some(first) = def.attributes().first() else {
            return;
        };
        let td = self.data.type_def_nr(first.typedef.base());
        if td == u32::MAX || !self.data.is_value_struct(td) {
            return;
        }
        let ty = self.data.def(td).name().to_string();
        let copy = crate::data::Data::mangle_method(&ty, crate::data::Data::COPY_KEY);
        if self.data.type_hook(td, &copy) != u32::MAX {
            return;
        }
        diagnostic_at!(
            self.lexer,
            &at,
            Level::Error,
            code = "value-struct-drop-without-copy",
            "`{ty}` is a value struct, copied at every call and every read out of a record, so \
             its `operator drop` needs an `operator copy` beside it: declare \
             `operator copy(self: {ty})`, or make `{ty}` a `struct`, which is read where it lives"
        );
        for (title, condition) in [
            (
                format!("declare `operator copy(self: {ty})` beside the drop"),
                "each copy may hold the resource on a lease of its own",
            ),
            (
                format!("declare `{ty}` a `struct`"),
                "a parameter may share the caller's value, and a read out of a record is a view",
            ),
        ] {
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title,
                condition: Some(condition.to_string()),
                edit: None,
                concept: "drop hooks",
                concept_ref: "@F115",
            });
        }
    }

    /// `crate::limits`: a function binds at most 300 variables of its own — every name the
    /// author binds in its body, parameters apart (they have their own limit) and the
    /// compiler's temporaries (`_`-prefixed) not counted.  Reported once, at the 301st.
    fn refuse_too_many_variables(&mut self) {
        if !self.first_pass {
            return;
        }
        // A walk that stops at the 301st: run on every function, so it allocates nothing.
        let Some(extra) = (0..self.vars.count())
            .filter(|&v| {
                !self.vars.is_argument(v)
                    && !self.vars.label(v).starts_with('_')
                    && !self.vars.name(v).contains('#')
            })
            .nth(self.data.limits.count as usize)
        else {
            return;
        };
        let (line, pos) = self.vars.var_source(extra);
        let at = Position {
            file: self.lexer.pos().file,
            line,
            pos,
        };
        let name = self.vars.name(extra).to_string();
        let fn_name = self.data.def(self.context).display_name().to_string();
        self.lexer.pos_diagnostic(
            Level::Error,
            &at,
            &format!(
                "`{fn_name}` binds more than {} variables — `{name}` is one more; move part of \
                 the work into a function of its own",
                self.data.limits.count
            ),
        );
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_arguments(&mut self, fn_name: &str, arguments: &mut Vec<Argument>) -> bool {
        // @PLN86 §7.2 (F7) — collect this list's `…#default` parameter locks fresh; the
        // caller (`parse_function`) records them once the function's def_nr exists.
        self.pending_param_locks.clear();
        self.pending_param_facts.clear();
        // @PLN115 tail — likewise collect each parameter's name position; the def_nr /
        // var_nr are not established until after this list, so the DECLARATION
        // occurrence is recorded in `parse_function` (param arg-index == var_nr).
        self.pending_param_positions.clear();
        loop {
            if self.lexer.peek_token(")") {
                break;
            }
            // Capture the parameter name's position before it is consumed (only when
            // recording — `Position` holds a `String`, so no clone on a normal compile).
            let attr_pos = self.record_resolutions.then(|| *self.lexer.peek_pos());
            let name_pos = *self.lexer.peek_pos();
            self.type_fact = AliasFact::Plain;
            let Some(attr_name) = self.lexer.has_identifier() else {
                diagnostic!(self.lexer, Level::Error, "Expect attribute");
                return false;
            };
            if let Some(pos) = attr_pos {
                self.pending_param_positions.push((
                    arguments.len() as u16,
                    pos,
                    attr_name.chars().count() as u16,
                ));
            }
            if !is_lower(&attr_name) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Expect function attributes to be in lower case style"
                );
            }
            for a in arguments.iter() {
                if attr_name == a.name {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Double attribute '{fn_name}.{attr_name}'"
                    );
                }
            }
            let mut constant = false;
            let mut reference = false;
            // loft#1003 — the modifier's OWN position, taken before the token is consumed
            // (`peek_pos` is the start of what is about to be read, where `pos` is the scan
            // cursor already past it).  `needless-reference-parameter` and
            // `needless-const-parameter` both cure by deleting exactly this token, and this
            // is the only point in the parse where it has a position: the checks run after
            // the body, from the variable's source, which is inside the body.  Without it the
            // caret pointed at the wrong construct and neither fix could carry an edit.
            let mut ref_pos = (0, 0);
            let mut const_pos = (0, 0);
            let typedef = if self.lexer.has_token(":") {
                let at_ref = *self.lexer.peek_pos();
                if self.lexer.has_token("&") {
                    reference = true;
                    ref_pos = (at_ref.line, at_ref.pos);
                }
                // Will be the correct def_nr on the second pass
                let at_const = *self.lexer.peek_pos();
                if self.has_const() {
                    constant = true;
                    const_pos = (at_const.line, at_const.pos);
                }
                self.type_place = TypePlace::Variant;
                if let Some(tp) = self.parse_type_full(self.data.def_nr(fn_name), false) {
                    // @PLN25 E2/E3 — a `vector<Struct>` PARAM is already rewritten by
                    // the vector-type-resolution chokepoint (`sub_type` `vector` arm),
                    // so no per-site hook here.
                    if reference {
                        // `@FR-T-Ref-Rep` — a `&(…)` reference tuple reaches its elements through the
                        // tuple's stored DbRef with the `(ref, offset)` ops a struct field uses,
                        // and only the SCALAR kinds are laid out for that. `ref_var_type` is the
                        // one place that decides, shared with the annotated-local and `b = &a`
                        // positions so a `&` refused here cannot be accepted there.
                        self.ref_var_type(tp)
                    } else {
                        tp
                    }
                } else {
                    diagnostic!(self.lexer, Level::Error, "Expecting a type");
                    return true;
                }
            } else {
                Type::Unknown(0)
            };
            // if this parameter has `= expr`, the expression may
            // reference earlier parameters of the same function.  Inject
            // those earlier params into `self.vars` before parsing the
            // default, track which var_nr each maps to, then rewrite the
            // parsed Value tree so references use the *argument index*
            // (0, 1, …) rather than the parser's internal var_nr.
            // `fill_defaults` in src/parser/mod.rs::substitute_param_refs
            // replaces `Var(argument_index)` with the caller's actual arg.
            let injected: Vec<(String, u16, u16)> = if self.lexer.peek_token("=") {
                let mut mapping = Vec::new();
                for (i, a) in arguments.iter().enumerate() {
                    // A parameter whose type is a stub (`t: b::U`, read in a `use` cycle before
                    // `U` is declared) holds its slot all the same: a temporary of the default
                    // numbered into a free slot below the parameter count reads as that
                    // parameter (`default_fn_params`), so `= []` took `t` in the build that read
                    // the signature first and nothing in the other (`@FR-F-Order`).
                    if matches!(a.typedef.base(), Type::Unknown(0)) {
                        continue;
                    }
                    if self.vars.var(a.var_name()) != u16::MAX {
                        continue;
                    }
                    let v = self
                        .vars
                        .add_variable(a.var_name(), &a.typedef, &mut self.lexer);
                    if v != u16::MAX {
                        self.vars.become_argument(v);
                        self.vars.defined(v);
                        mapping.push((a.name.clone(), v, i as u16));
                    }
                }
                mapping
            } else {
                Vec::new()
            };
            let val = 'dflt: {
                if self.lexer.has_token("=") {
                    let dpos = *self.lexer.pos();
                    // `@FR-F-Default` — where the default's value is BUILT decides whether it can be
                    // replayed at a call site.  Mark the source position first: one that turns
                    // out to need a temporary is re-parsed from here into a function of its own.
                    let value_start = self.lexer.link();
                    let unresolved_before = self.unresolved_names;
                    let unresolved_types_before = self.unresolved_types;
                    let unplaced_fields_before = self.unplaced_fields;
                    let open_calls_before = self.open_calls;
                    let fitted_names_before = self.fitted_names;
                    // Parsed as a VALUE (`Null`), not into the slot `Var(arguments.len())`: no variable
                    // occupies that number while the default is parsed, so a literal building
                    // "into" it met its own element temporary minted at the same number, and a
                    // seeded `vector<S>` default failed with "Variable '_elm_1' cannot change type".
                    // The slot stays the marker for a default whose parse BUILT nothing — a pass-1
                    // call to a function declared below (`@FR-F-Order`) — which is not the `null` literal
                    // that means "no default".
                    let null_literal = self.lexer.peek_token("null");
                    let dflt_fn = self.default_fn_name(fn_name, arguments, &attr_name);
                    if !matches!(typedef.base(), Type::RefVar(_))
                        && let Some(call) =
                            self.minted_default_again(&dflt_fn, arguments, &typedef, &dpos)
                    {
                        break 'dflt call;
                    }
                    let mut t = Value::Null;
                    // `@FR-F-Default` — the parameter's declared type is the expected type for its
                    // DEFAULT, exactly as it is for an argument a caller passes: a default is
                    // checked against it a few lines below, and `fn takes(f: fn(integer) ->
                    // integer = |x| { x * 2 })` has no other way to say what `x` is.
                    let saved_expected = std::mem::replace(&mut self.expected, Type::Unknown(0));
                    if let Some(h) = self.argument_hint(typedef.base().clone()) {
                        self.expected = h;
                    }
                    let outer_reads = self.default_reads.replace(Vec::new());
                    let said = self.lexer.diagnostics().mark();
                    let loops_before = self.vars.loops_opened();
                    let named_before = self.lambdas_named;
                    let dtype = self.expression(&mut t);
                    let loops = self.vars.loops_opened() != loops_before;
                    let reads =
                        std::mem::replace(&mut self.default_reads, outer_reads).unwrap_or_default();
                    // The earlier parameters the default named, by their index.
                    let named_params: Vec<u16> = injected
                        .iter()
                        .filter(|(_, slot, _)| reads.contains(slot))
                        .map(|(_, _, arg_idx)| *arg_idx)
                        .collect();
                    self.expected = saved_expected;
                    let built_nothing = matches!(t, Value::Null) && !null_literal;
                    if built_nothing {
                        t = Value::Var(arguments.len() as u16);
                    }
                    // Type-check + coerce the default expression against the
                    // parameter type, exactly as a call-site
                    // argument is (`convert` then `validate_convert`, mod.rs:5907).
                    // An unchecked default (`text = 42`) otherwise reaches runtime and
                    // the interpreter uses the wrong-typed value as a pointer → SIGSEGV;
                    // `float = 5` here coerces to `5.0` just as `f(5)` would.  Only a
                    // definite KNOWN-vs-KNOWN mismatch is rejected; the check is skipped
                    // when either side is not a concrete type to check against:
                    //   * a literal `null` default — the internal "no default" sentinel
                    //     and a valid absent-value default for any type (@C80 in-band
                    //     null), e.g. a `&Data = null` mutable-reference param;
                    //   * an `unknown` default type — an untyped literal that takes its
                    //     type from the parameter (e.g. `&vector<integer> = []`, an
                    //     empty vector whose element type is only fixed by context);
                    //   * an `unknown` parameter type (nothing to check against).
                    // A `Rewritten(T)` marker wraps an untyped literal whose type is
                    // fixed by context later (e.g. `[]` parses as `Rewritten(Unknown)`);
                    // look through it so such a literal counts as unknown here.
                    let dtype_concrete = dtype.peel_rewritten();
                    // A by-reference param (`&T`, `Type::RefVar`) is exempt: `convert`
                    // would ref-coerce the default into a `text_ref`-style block that
                    // takes `&Var(slot)` of the DEFINING frame — valid transiently at a
                    // call site but a dangling reference once the default is stored and
                    // re-injected at each caller (segfaults at runtime).  Such a default
                    // is kept raw here; the reference is taken at injection time (the
                    // pre-check behaviour).  The check still guards by-VALUE params, which
                    // is where the wrong-type-as-pointer SIGSEGV (`text = 42`) lives.
                    if !typedef.is_unknown()
                        && !dtype_concrete.is_unknown()
                        && !matches!(t, Value::Null)
                        && !matches!(typedef.base(), Type::RefVar(_))
                        && !self.convert(&mut t, &dtype, &typedef)
                    {
                        self.validate_convert("default value", &dtype, &typedef, &dpos);
                    }
                    // Rewrite Var(injected_slot) → Var(arg_index) so the stored
                    // default is portable across call sites.
                    for (_name, slot, arg_idx) in &injected {
                        t = Self::remap_var_nr(t, *slot, *arg_idx);
                    }
                    // `@FR-F-Default` — a parameter default is stored on the SIGNATURE and replayed
                    // in the CALLER's frame, so the only names that survive are the earlier
                    // parameters `substitute_param_refs` transplants.  A default needing a
                    // temporary numbered one in THIS function's table, and that index then
                    // resolved against the caller's locals: `= [1, 2]` tripped the
                    // database-reference assert, `= "a" + "b"` returned the wrong text on the
                    // interpreter and would not compile natively, `= []` on a `hash` read
                    // garbage.  Give it a function of its own, exactly as a field default gets
                    // one, and store the call — the earlier parameters it references
                    // become that function's own arguments, so nothing crosses tables.
                    //
                    // A by-reference param keeps its default RAW (see the `convert` exemption
                    // above): `add_defaults`'s `RefVar` arm appends it into the buffer it
                    // mints, so there is no crossing to remove.
                    let site = DefaultSite::Parameter {
                        count: arguments.len() as u16,
                    };
                    //
                    // A default that named something pass 1 could not resolve is lowered too,
                    // however simple its tree looks.  What pass 1 parsed is what a call site
                    // replays — the pass-2 re-parse is discarded — so a forward-referenced
                    // constant froze the collapsed pass-1 reading: `b: integer = a + LATER`
                    // stored just `a` and answered 5 where 15 was written, silently
                    // (`@FR-F-Order`).  Lowering it puts the value in a function BODY, and a body
                    // is re-parsed in pass 2, where the name resolves.
                    // A default that built nothing on pass 1 is a call to a function declared below
                    // as well, though no name went unresolved: what it passes that function is not in
                    // the tree, so the earlier parameters it reads cannot be read off it
                    // (`= twice(c)` minted a function without `c`).
                    let named_a_forward_reference = self.first_pass
                        && (self.unresolved_names != unresolved_before
                            || built_nothing
                            || self.lexer.diagnostics().mark() != said);
                    // The same collapse reached WITHOUT losing a name.  A call to a function
                    // declared below resolves its name — definitions are recorded before bodies
                    // are parsed — while its RETURN TYPE is not linked yet, so the counter above
                    // stays still and pass 1 froze a reading it would have got right on the
                    // second: `= 1 + late(0)` stored the bare `1`, and `= true && late(0)`
                    // answered `false` and left the interpreter a short stack (`@FR-F-Order`).
                    let typed_against_a_forward_declaration =
                        self.first_pass && self.unresolved_types != unresolved_types_before;
                    // A field read pass 1 built holds no position — no struct is laid out before
                    // pass 2 — and a call site replays that tree: `m: integer = t.k` read the
                    // field at the sentinel and answered 0, silently (`@FR-F-Default`).  Lowered,
                    // the read is in a body, which pass 2 reads with the layout.
                    let reads_a_field =
                        self.first_pass && self.unplaced_fields != unplaced_fields_before;
                    let calls_a_generic = self.first_pass && self.open_calls != open_calls_before;
                    let names_a_fitted_function =
                        self.first_pass && self.fitted_names != fitted_names_before;
                    let hoisted_in_pass_1 =
                        !self.declares() && self.minted_default_nr(&dflt_fn, arguments) != u32::MAX;
                    // A default meeting a nullable narrow parameter takes the checked narrowing
                    // (`@FR-I-Narrow-Opt`), which only pass 2's `convert` applies — and a call site
                    // replays PASS 1's tree, so kept in place the default reached the slot raw
                    // (`u8? = 300` held 300).  Hoisted, its body is converted like any return.
                    // Pass 1 converts nothing, so it asks the same TYPE question `convert` will.
                    let checked_narrow_in_pass_2 =
                        self.first_pass && Self::takes_checked_narrow(&dtype, &typedef);
                    // A struct enum's unit variant (`t: N = Void`) is a plain `Enum` constant on
                    // pass 1 and a record built into this frame's work-ref on pass 2
                    // (`EnumUnitLit`), which a call site cannot replay.  Pass 2 then hoisted a
                    // function pass 1 never minted: the lookup missed after the source was
                    // rewound, and the default's own tokens were left unread (`@FR-F-Default`).
                    let unit_record_in_pass_2 = self.first_pass
                        && matches!(t.unspan(), Value::Enum(..))
                        && [&dtype, &typedef]
                            .iter()
                            .any(|tp| matches!(tp.base(), Type::Enum(_, true, _)));
                    // The walk that declares the signature decides whether the default becomes a
                    // function; every later reading of it — the body sweep, pass 2 — follows that
                    // decision rather than deciding again.  Decided again, it read a tree in which
                    // a callee had since grown a hidden parameter from its body (a text built in a
                    // work buffer), wanted a function no definition was minted for, and left the
                    // default's own tokens unread (`@FR-F-Order`).
                    let mint = if self.declares() {
                        named_a_forward_reference
                            || typed_against_a_forward_declaration
                            || reads_a_field
                            || calls_a_generic
                            || names_a_fitted_function
                            || checked_narrow_in_pass_2
                            || unit_record_in_pass_2
                            || loops
                            || !default_replayable_in_place(&t, site)
                    } else {
                        hoisted_in_pass_1
                    };
                    // The function's own reading of the default reports what is wrong with it.  This
                    // one is read where no local can live: `{ q = 4; q }` lost `q`.
                    let stopped = self.lexer.diagnostics().mark() != said;
                    if mint && !matches!(typedef.base(), Type::RefVar(_)) {
                        self.lexer.rewind_diagnostics_to_reread(said);
                        self.note_default_lambdas(&dpos, named_before);
                    }
                    // `@FR-F-Order` — the body sweep reads a signature the header sweep declared:
                    // a default it minted is a call of that function, whose body the header sweep
                    // read; the value just read in place stands for nothing else.
                    if self.sweeping_bodies() {
                        if mint {
                            let d_nr = self.minted_default_nr(&dflt_fn, arguments);
                            let call_args = self
                                .hoisted_default_signature(&dflt_fn, arguments)
                                .map(|(_, args)| args)
                                .unwrap_or_default();
                            t = Value::Call(d_nr, call_args);
                        }
                    } else if !matches!(typedef.base(), Type::RefVar(_)) && mint {
                        // Pass 1's signature is the one the function HAS, so pass 2 re-parses
                        // the body against those parameters rather than against a list
                        // recomputed from a tree that now resolves more names than pass 1's
                        // did.  And a pass-1 tree that lost a name to a forward reference
                        // cannot be asked which earlier parameters the default reads, so it
                        // takes them all — an over-wide signature is wasteful where a short
                        // one fails to compile.
                        // A tree that LOST a node — a name declared below, an operator over a type
                        // not declared yet (`call_op_as`) — does not hold every parameter the
                        // default reads; the parameters it NAMED are known all the same, and are
                        // the same whichever file of a `use` cycle declared its types first.
                        let (params, call_args) = self
                            .hoisted_default_signature(&dflt_fn, arguments)
                            .unwrap_or_else(|| {
                                // (A reading that met an error stopped there: more may be named.)
                                let all: Vec<u16> = injected.iter().map(|(_, _, i)| *i).collect();
                                let mut named = if stopped { all } else { named_params };
                                // (A value of type `vector<T>` names its `T` through them.)
                                if !self.type_vars_in(&typedef).is_empty() {
                                    named.extend((0..arguments.len() as u16).filter(|i| {
                                        let own = &arguments[usize::from(*i)].typedef;
                                        !self.type_vars_in(own).is_empty()
                                    }));
                                }
                                Self::default_fn_params(&t, arguments, &injected, &named)
                            });
                        self.lexer.revert(value_start);
                        t = self.default_value_fn(&dflt_fn, &params, &typedef, call_args);
                        self.lexer.drop_repeated_diagnostics(said);
                    }
                    t
                } else {
                    Value::Null
                }
            };
            for (name, _, _) in &injected {
                self.vars.remove_name(VarName::written(name));
            }
            // @PLN86 §7.2 (F7) — an optional `group#default` lock after the parameter
            // (its default): `count: int = 1 spawn.count#default`.  Consumed on BOTH
            // passes (else the second pass chokes on the token); the index is the slot
            // this parameter is about to occupy (`arguments.len()`).  `try_cap_link` is
            // non-destructive, so a `,`/`)` after the default is never mis-consumed.
            if let Some(token) = self.try_cap_link() {
                self.pending_param_locks.push((arguments.len(), token));
            }
            if val == Value::Null && (!self.default || !matches!(typedef.base(), Type::Vector(..)))
            {
                self.refuse_unclear_type(&typedef);
            }
            self.pending_param_facts
                .push(std::mem::take(&mut self.type_fact));
            // `crate::limits`: a function takes at most 300 parameters.
            if arguments.len() == self.data.limits.count as usize && self.first_pass {
                self.lexer.pos_diagnostic(
                    Level::Error,
                    &name_pos,
                    &format!(
                        "`{fn_name}` takes more than {} parameters — pass a struct instead",
                        self.data.limits.count
                    ),
                );
            }
            (*arguments).push(Argument {
                name: attr_name,
                typedef,
                default: val,
                constant,
                ref_pos,
                const_pos,
                name_made: false,
            });
            if !self.lexer.has_token(",") {
                break;
            }
        }
        true
    }

    /// `@FR-I-Break` — the hidden `__brk_<p>` of each parameter of the current definition
    /// whose type declares `#break` (idempotent: a flag already made is left alone).
    pub(crate) fn declare_break_flags(&mut self) {
        let params: Vec<String> = self
            .data
            .def(self.context)
            .attributes()
            .iter()
            .filter(|a| !a.hidden && a.typedef.declares_break())
            .map(|a| a.name.clone())
            .collect();
        for p in params {
            let flag_name = format!("__brk_{p}");
            let flag_tp = Type::RefVar(Box::new(Type::Boolean));
            if self.data.attr(self.context, &flag_name) == usize::MAX {
                let a = self.data.add_attribute(
                    &mut self.lexer,
                    self.context,
                    &flag_name,
                    flag_tp.clone(),
                );
                self.data.definitions[self.context as usize].attributes[a].hidden = true;
                self.data.definitions[self.context as usize].attributes[a].name_made = true;
            } else if self.vars.var(VarName::made(&flag_name)) != u16::MAX {
                continue;
            }
            // A lambda's variable table is made again on each pass; its attributes are not.
            let v = self.create_var(VarName::made(&flag_name), &flag_tp);
            if v != u16::MAX {
                self.vars.become_argument(v);
                self.var_usages(v, false);
                self.vars.mark_used(v);
            }
        }
    }

    /// `@FR-I-Keep` — the attributes a cursor's type lists after its element type,
    /// `iterator<T[#count, #last, #break]>`, at the `[` (none when there is no `[`).
    pub(crate) fn parse_cursor_keeps(&mut self) -> crate::data::CursorKeeps {
        let mut keeps = crate::data::CursorKeeps::NONE;
        if !self.lexer.has_token("[") {
            return keeps;
        }
        loop {
            if self.lexer.has_token("]") {
                break;
            }
            let hash = self.lexer.has_token("#");
            let name = if self.lexer.has_token("break") {
                Some("break".to_string())
            } else {
                self.lexer.has_identifier()
            };
            let bit = name.as_deref().and_then(|n| {
                crate::data::CursorKeeps::NAMES
                    .iter()
                    .find(|(k, _)| *k == n)
                    .map(|(_, b)| *b)
            });
            if let (true, Some(b)) = (hash, bit) {
                keeps = keeps.with(b);
            } else {
                let written = name.map_or_else(String::new, |n| {
                    format!("`{}{n}` ", if hash { "#" } else { "" })
                });
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "{written}is not an attribute a cursor keeps — write `#count`, `#index`, \
                     `#last`, `#remove` or `#break` between the brackets"
                );
                while !self.lexer.peek_token("]")
                    && !self.lexer.peek_token(">")
                    && self.lexer.peek().has != crate::lexer::LexItem::None
                {
                    self.lexer.cont();
                }
                self.lexer.has_token("]");
                break;
            }
            if !self.lexer.has_token(",") {
                self.lexer.token("]");
                break;
            }
        }
        keeps
    }

    pub(crate) fn parse_fn_type(&mut self, d_nr: u32) -> Type {
        let mut r_type = Type::Void;
        let mut args = Vec::new();
        let mut consts = Vec::new();
        self.lexer.token("(");
        loop {
            if self.lexer.peek_token(")") {
                break;
            }
            // @FR-L-Escape — `fn(&T)`: the type of a function with a `&` parameter, as
            // `Type::render` prints it.
            // `@FR-B-Ref-Intro` admits `&τ` for every τ and a lambda `fn(p: &P) { … }` has this
            // type, so a parameter, field or local that holds one must be able to say so; the
            // link goes through `ref_var_type`, the one place a declared `&` parameter is
            // decided, so a `&` refused there is refused here too.
            let is_ref = self.lexer.has_token("&");
            // `@FR-Const-Value` — `fn(const T)`: a parameter the function behind the reference may not
            // write, so a value-const value can be handed through it (C124, D-bind-45).
            let is_const = self.has_const();
            if is_const && args.len() >= crate::data::ConstParams::LIMIT {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "A function type can declare `const` on its first {} parameters only",
                    crate::data::ConstParams::LIMIT
                );
            }
            self.type_place = TypePlace::Variant;
            if let Some(tp) = self.parse_type_full(d_nr, false) {
                args.push(if is_ref { self.ref_var_type(tp) } else { tp });
                consts.push(is_const);
            }
            if !self.lexer.has_token(",") {
                break;
            }
        }
        self.lexer.token(")");
        let mut ret_ref = false;
        let mut ret_const = false;
        if self.lexer.has_token("->") {
            let (tp2, rr, rc, _) = self.parse_return_type(d_nr);
            ret_ref = rr;
            ret_const = rc;
            if !matches!(tp2.base(), Type::Void) {
                // `@FR-F-Ret` / `@FR-G-Mono` — a return shaped by a type variable is boxed
                // at instantiation (`box_fn_tuple_return`), never here: whether `(T, integer)`
                // carries a lifetime is a fact of `T`'s binding.  Asked of the type, not of
                // the context, which in a generic's own parameter list is not yet that
                // generic — boxing there froze `__tuple<T, integer>`, whose instance
                // `__tuple<integer, integer>` no concrete `fn(…) -> (integer, integer)` names.
                r_type = if self.shape_mentions_type_var(&tp2) {
                    tp2
                } else {
                    self.boxed_tuple_return(tp2)
                };
            }
            if ret_ref {
                // @FR-B-RefType-Return — record candidate place-bearing parameters in `r_type`'s
                // attr-space deps so `CallRef` translates the borrow to the caller's argument.
                let cand: Vec<u16> = args
                    .iter()
                    .enumerate()
                    .filter_map(|(i, a)| {
                        (!matches!(
                            a.base(),
                            Type::Integer(..)
                                | Type::Single
                                | Type::Float
                                | Type::Boolean
                                | Type::Character
                                | Type::Enum(_, false, _)
                                | Type::Text(_)
                                | Type::Tuple(_)
                        ))
                        .then_some(i as u16)
                    })
                    .collect();
                if !cand.is_empty() {
                    r_type = r_type.rewrap_deps(&crate::data::Deps::attrs(cand));
                }
            }
        }
        Type::Function(
            args,
            Box::new(r_type),
            crate::data::Deps::none(),
            crate::data::ConstParams::from_flags(consts).with_ret_ref(ret_ref, ret_const),
        )
    }

    // <type> ::= <identifier> [::<identifier>] [ '<' ( <sub_type> | <type> ) '>' ] [ <depend> ] [ '?' ]
    //
    // @PLN25 Phase 0 (EXPAND): accept a postfix `?` on ANY scalar / struct type
    // (`integer?`, `text?`, `S?`) as the nullable opt-in. Today plain types are
    // ALREADY nullable by default, so `?` is a behaviour-preserving no-op — its
    // job in EXPAND is purely to let nullable sites be pre-annotated (MIGRATE)
    // before the Phase-2 default flip gives the marker teeth. The vector ELEMENT
    // `?` (`vector<S?>`) is consumed earlier in `sub_type_inner` (before this
    // returns), so this wrapper never steals it — it only catches the outer `?`.
    /// @PLN125 arc A step A2b — resolve a `Self.X` associated-type reference.
    ///
    /// `base` is the type just parsed.  Answers `Some(placeholder)` only when all of it
    /// holds: the parser is inside an interface body, `base` is that interface's `Self`,
    /// the next token is `.`, and the name after it was declared by a `type` line in this
    /// interface.  Anything else leaves the lexer untouched and answers `None`, so no
    /// existing spelling changes meaning.
    ///
    /// A `.` after `Self` naming something NOT declared is an error rather than a silent
    /// fallthrough: the alternative is the A1 symptom, where the leftover `.X` desynced the
    /// interface-body loop and reported "Expected 'fn' in interface body" twice, pointing
    /// at neither the cause nor the line the author has to change.
    fn self_assoc_type(&mut self, base: &Type) -> Option<Type> {
        // `@FR-G-Companion` — `Self.R` inside an interface body, or `T.R` for a header type
        // variable `<T: … + I + …>` in a generic's parameters, return type, or body.
        enum AssocOwner {
            Iface(u32),
            TypeVar(u32),
        }
        let owner = if self.context != u32::MAX
            && matches!(self.data.def_type(self.context), DefType::Interface)
        {
            let self_nr = self.data.def_nr("Self");
            if self_nr == u32::MAX
                || !matches!(base.base(), Type::Reference(nr, _) if *nr == self_nr)
            {
                return None;
            }
            AssocOwner::Iface(self.context)
        } else if let Type::Reference(nr, _) = base.base()
            && self.cur_type_vars.iter().any(|(_, h)| h == nr)
        {
            AssocOwner::TypeVar(*nr)
        } else {
            return None;
        };
        if !self.lexer.has_token(".") {
            return None;
        }
        let prefix = match owner {
            AssocOwner::Iface(_) => "Self".to_string(),
            AssocOwner::TypeVar(nr) => {
                crate::data::Data::type_var_spelling(self.data.def(nr).name()).to_string()
            }
        };
        let Some(name) = self.lexer.has_identifier() else {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Expect an associated type name after '{prefix}.'"
                );
            }
            return None;
        };
        match owner {
            AssocOwner::Iface(iface) => Some(self.resolve_iface_assoc(iface, &name)),
            AssocOwner::TypeVar(nr) => Some(self.resolve_typevar_assoc(nr, &prefix, &name)),
        }
    }

    fn resolve_iface_assoc(&mut self, iface: u32, name: &str) -> Type {
        let ifaces = self.data.expand_interface_bounds(&[iface]);
        let matches: Vec<(u32, u32)> = ifaces
            .iter()
            .filter_map(|&sup| {
                let a_nr = self
                    .data
                    .def_nr_seen_by(sup, &format!("{}.{name}", self.data.def(sup).name()));
                (a_nr != u32::MAX).then_some((sup, a_nr))
            })
            .collect();
        match matches.as_slice() {
            [(_, a_nr)] => self.data.def(*a_nr).returned().clone(),
            [(i1, _), (i2, _), ..] => {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "associated type 'Self.{name}' is ambiguous — declared by \
                         both '{}' and '{}'",
                        self.data.def(*i1).name(),
                        self.data.def(*i2).name()
                    );
                }
                Type::Unknown(0)
            }
            [] => {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "'{}' has no associated type '{name}' — declare it with `type {name}` \
                         in the interface body",
                        self.data.def(iface).name()
                    );
                }
                Type::Unknown(0)
            }
        }
    }

    fn resolve_typevar_assoc(&mut self, nr: u32, prefix: &str, name: &str) -> Type {
        let direct: Vec<u32> = self
            .data
            .def(nr)
            .bounds
            .iter()
            .copied()
            .filter(|&b| matches!(self.data.def_type(b), DefType::Interface))
            .collect();
        let ifaces = self.data.expand_interface_bounds(&direct);
        let matches: Vec<(u32, u32)> = ifaces
            .iter()
            .filter_map(|&iface| {
                let a_nr = self
                    .data
                    .def_nr_seen_by(iface, &format!("{}.{name}", self.data.def(iface).name()));
                (a_nr != u32::MAX).then_some((iface, a_nr))
            })
            .collect();
        match matches.as_slice() {
            [(_, a_nr)] => self.data.def(*a_nr).returned().clone(),
            [(i1, _), (i2, _), ..] => {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "associated type '{prefix}.{name}' is ambiguous — declared by \
                         both '{}' and '{}'",
                        self.data.def(*i1).name(),
                        self.data.def(*i2).name()
                    );
                }
                Type::Unknown(0)
            }
            [] => {
                if !self.first_pass {
                    if ifaces.is_empty() {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "type variable '{prefix}' has no interface bound — \
                             '{prefix}.{name}' requires a bound declaring `type {name}`"
                        );
                    } else if let [iface] = ifaces.as_slice() {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "'{}' has no associated type '{name}' — declare it with \
                             `type {name}` in the interface body",
                            self.data.def(*iface).name()
                        );
                    } else {
                        let bound_names: Vec<String> = ifaces
                            .iter()
                            .map(|&i| self.data.def(i).name().to_string())
                            .collect();
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "none of '{prefix}'s bounds ({}) declares associated type \
                             '{name}' — declare it with `type {name}` in the interface body",
                            bound_names.join(" + ")
                        );
                    }
                }
                Type::Unknown(0)
            }
        }
    }

    pub(crate) fn parse_type(
        &mut self,
        on_d: u32,
        type_name: &str,
        returned: bool,
    ) -> Option<Type> {
        // @PLN187 — this level's fact, set by the alias arm or `sub_type`'s vector; a
        // nested level takes its own before returning here.
        self.own_fact = None;
        // `@FR-I-Resume` — the types a keyed collection's cursor lambda names (`cursor_lambda`).
        if let Some((source, item, till)) = &self.cursor_snippet {
            match type_name {
                "__cursor_source" => return Some(source.clone()),
                "__cursor_item" => return Some(item.clone()),
                "__cursor_till" => {
                    if let Some(t) = till {
                        return Some(t.clone());
                    }
                }
                _ => {}
            }
        }
        let place = std::mem::take(&mut self.type_place);
        let at = self.lexer.name_pos();
        let t = self.parse_type_inner(on_d, type_name, returned);
        self.type_fact = self.own_fact.take().unwrap_or_default();
        let t = self.whole_enum(type_name, at, place, t?);
        // @PLN125 arc A step A2b — `Self.X`, an interface's ASSOCIATED TYPE used in one
        // of its own method signatures:
        //
        //   interface SqlDb {
        //     type Rows: SqlRows
        //     fn select(self: Self, sql: text) -> Self.Rows
        //   }
        //
        // Resolves to the placeholder the `type` line registered, which is what lets the
        // signature parse and the generic body type against a name rather than a concrete
        // def.  Inert: the placeholder behaves as any interface-scoped type does today, and
        // A2c is what binds it to the implementor's companion per monomorph.  Only fires
        // inside an interface body on the `Self` type — anywhere else `.` after a type is
        // not this construct, and is left to fail as it always has.
        let t = self.self_assoc_type(&t).unwrap_or(t);
        if self.lexer.has_token("?") {
            // `@FR-N-Opt` — the postfix `?` forms `τ?`, a type only where τ has a value to spend on
            // absence; that side condition has one home, `data::has_null`, which every rule that
            // CONSTRUCTS a `τ?` asks too — never a type list restated here.
            // `@FR-L-Null-Tag` — a `value struct` IS nullable, and the way it is
            // nullable is the tag.  It is stored INLINE, which is precisely the case
            // `(L-Null-Tag)` governs: `S?` is the synthetic `__nullable<S>`, layout(S?) =
            // discriminant ++ layout(S), absence is discriminant 0.  `synth_nullable_target`
            // already admits it (a `value struct` is a `DefType::Struct`), so the whole tagged
            // path — declaration, local, field, vector element, `??` discharge — carries it
            // with no new machinery.
            // @PLN25 slice (a): the postfix `?` constructs the real `Optional` former
            // (idempotent + normalising via `Type::optional`). GATED on `LOFT_PLN25_OPT`
            // while the slice-(b) peel audit is incomplete — OFF keeps the Phase-0 no-op
            // (suite byte-identical), ON surfaces the remaining consuming-site mis-routes.
            if crate::keys::pln25_optional_enabled() {
                return Some(Type::optional(t));
            }
            // Gate OFF — Phase-0 behaviour: Integer records nullable explicitly; other
            // scalars have no flag yet, so accept-and-ignore (the base `t` falls through).
            if let Type::Integer(spec) = &t {
                return Some(Type::Integer(IntegerSpec {
                    not_null: false,
                    ..*spec
                }));
            }
        }
        Some(t)
    }

    // `pub(crate)` so the `as`-cast (operators.rs) can parse the target type
    // WITHOUT the postfix-`?` consumer — the cast detects the `?` itself to tell
    // `as τ` (fit-checked) from `as τ?` (checked cast); see DN4.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_type_inner(
        &mut self,
        on_d: u32,
        type_name: &str,
        returned: bool,
    ) -> Option<Type> {
        // @PLN204 — under the 32-bit regime a plain `integer` is an `i32` and a plain
        // `float` a `single`; `i64` / `f64` name the 64-bit forms there and everywhere.
        // `integer limit(…)` names its own range, and `limit` follows `integer` only.
        let type_name = self.width32_name(type_name);
        // @PLN204 — `i64` is the wide template (`IntegerSpec::i64`), in every file.
        if type_name == "i64" {
            return Some(Type::Integer(crate::narrow::IntegerSpec::i64()));
        }
        // Phase 2c round 10c: `long` has been removed as a user-facing
        // type.  Callers now use `integer` everywhere; if anyone still
        // writes `long` it parses as an unknown identifier and fails
        // normally via the standard `data.def_nr` lookup path below.
        // The library source and type name of a qualified `lib::Type`, when `lib` names a
        // loaded library — where a pass-1 forward stub for it belongs.
        let mut qualified: Option<(u16, String)> = None;
        let tp_nr = if self.lexer.has_token("::") {
            if let Some(name) = self.lexer.has_identifier() {
                let source = self.data.get_source(type_name);
                let at = *self.lexer.pos();
                self.note_qualifier(type_name, source, &at);
                let nr = self.data.source_nr(source, &name);
                // loft#1848 — `lib::Type` reaches only what `use lib::*` would.
                if source != u16::MAX
                    && source != self.data.source
                    && let Some(msg) = self.data.qualified_refusal(
                        source,
                        type_name,
                        &name,
                        &self.lexer.pos().file,
                    )
                {
                    diagnostic!(self.lexer, Level::Error, "{msg}");
                }
                if source != u16::MAX {
                    qualified = Some((source, name));
                }
                nr
            } else {
                diagnostic!(self.lexer, Level::Error, "Expect type from {type_name}");
                return None;
            }
        } else {
            // `@FR-G-Gen` — the enclosing generic header gets first refusal on the spelling.
            let d = self.def_nr_in_scope(type_name);
            if d == u32::MAX {
                self.importer_type(type_name)
            } else {
                d
            }
        };
        if self.first_pass && tp_nr == u32::MAX && type_name != "spatial" {
            // For a qualified `lib::Type` reference, `tp_nr`
            // was computed as `source_nr(source, name)` (the type, e.g.
            // `CellSnap`), but the pass-1 placeholder is keyed on
            // `type_name` (the lib prefix, e.g. `audience_crystal`).  When
            // the lib isn't resolvable yet in pass-1 (e.g. Windows lib-path
            // resolution lands the load after this reference), a SECOND
            // unresolved `lib::Other` ref would re-`add_def(lib_prefix)` →
            // "Dual definition" panic.  Reuse an existing same-named Unknown
            // placeholder instead of re-adding it; pass-2 resolves the real
            // type once the lib is fully parsed.  (The non-qualified path
            // already dedups via `tp_nr` below, so this only affects the
            // qualified shape.)
            // loft#1766 — a qualified `lib::Type` whose library is loaded but has not reached
            // that declaration yet (a mutual `use` pair: the library is suspended at its own
            // `use` of this file) is a forward reference INTO the library.  The stub belongs
            // there, under the type's own name, so the library's `struct Type` adopts it in
            // place like any forward reference.  Keyed on the prefix instead, nothing could
            // ever adopt it, and it was reported as the undefined type `lib`.
            if let Some((lib_source, name)) = qualified {
                let saved = self.data.source;
                self.data.source = lib_source;
                let existing = self.data.source_nr(lib_source, &name);
                let u_nr = if existing == u32::MAX {
                    let u = self.data.add_def(&name, self.lexer.pos(), DefType::Unknown);
                    self.qualified_stubs.insert(u, type_name.to_string());
                    u
                } else {
                    existing
                };
                self.data.source = saved;
                let args = self.skip_forward_type_args(on_d);
                self.note_forward_return(returned, u_nr, args);
                return Some(Type::Unknown(u_nr));
            }
            let existing = self.data.def_nr(type_name);
            let u_nr = if existing != u32::MAX && self.data.def_type(existing) == DefType::Unknown {
                existing
            } else {
                self.data
                    .add_def(type_name, self.lexer.pos(), DefType::Unknown)
            };
            let args = self.skip_forward_type_args(on_d);
            self.note_forward_return(returned, u_nr, args);
            return Some(Type::Unknown(u_nr));
        }
        if tp_nr != u32::MAX && self.data.def_type(tp_nr) == DefType::Unknown {
            // A WRITTEN type is the evidence a `Name { … }` construction alone is not: the
            // stub a construction registered on speculation is now a type the author named,
            // and `resolve_deferred_unknowns` must report it when nothing adopts it.  Kept
            // speculative, the report was left to the construction site, the annotation
            // carried the unresolved stub into pass 2, and `for h in d` over a
            // `d: vector<Hex>` read `def(u32::MAX)` — an internal compiler error where
            // "Undefined type Hex — it is in `lat` …" belonged.
            if self.first_pass {
                self.speculative_type_refs.remove(&tp_nr);
            }
            let args = self.skip_forward_type_args(on_d);
            self.note_forward_return(returned, tp_nr, args);
            return Some(Type::Unknown(tp_nr));
        }
        // `D-Template` — an INSTANCE in type position (@PLN165 D3): `Box<integer>` names the
        // struct `instance_def` mints for those arguments.
        if tp_nr != u32::MAX
            && self.data.def_type(tp_nr) == DefType::TypeTemplate
            && self.lexer.has_token("<")
        {
            let mut args: Vec<Type> = Vec::new();
            while let Some(t) = self.parse_type_full(on_d, false) {
                args.push(t);
                if !self.lexer.has_token(",") {
                    break;
                }
            }
            self.lexer.closing_angle();
            let takes = self.data.def(tp_nr).type_params.len();
            if takes != args.len() {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`{type_name}` takes {takes} type argument{}, and {} {} given",
                        if takes == 1 { "" } else { "s" },
                        args.len(),
                        if args.len() == 1 { "is" } else { "are" }
                    );
                }
                return Some(Type::Never);
            }
            // `Shape<integer>::Dot` — a VARIANT of an enum instance as a type (@PLN165 D8), found
            // in the instance: a bare `Dot` names the template's own variant.
            let variant = if self.lexer.has_token("::") {
                self.lexer.has_identifier()
            } else {
                None
            };
            let mut dep = Vec::new();
            self.parse_depended(returned, &mut dep);
            let inst = self.instance_def(tp_nr, &args);
            if let Some(vname) = variant
                && inst != u32::MAX
            {
                let v = self.data.variant_of(inst, &vname);
                if v == u32::MAX {
                    if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "`{type_name}` has no variant `{vname}`"
                        );
                    }
                    return Some(Type::Never);
                }
                return Some(Type::Reference(v, crate::data::Deps::unknown(dep)));
            }
            if inst == u32::MAX {
                // An argument not resolved yet (pass 1), or one that still names a type
                // variable (an OPEN instance, @PLN165 D5).
                return Some(Type::Unknown(0));
            }
            // An enum instance (@PLN165 D8) is spelled as its enum is: `Enum(inst, mixed)`.
            if let Type::Enum(e, mixed, _) = self.data.def(inst).returned().base() {
                return Some(Type::Enum(*e, *mixed, crate::data::Deps::unknown(dep)));
            }
            return Some(Type::Reference(inst, crate::data::Deps::unknown(dep)));
        }
        let link = self.lexer.link();
        if self.lexer.has_token("<")
            && let Some(value) = self.sub_type(on_d, type_name, link)
        {
            return Some(value);
        }
        let mut dep = Vec::new();
        self.parse_depended(returned, &mut dep);
        let mut min = i32::MIN + 1;
        let mut max = i64::from(i32::MAX);
        if type_name == "integer" {
            let has_limit = self.parse_type_limit(&mut min, &mut max);
            // `@FR-L-Narrow-Alias` — a stored WIDTH is a property of a named type, so `size(n)`
            // is written in a `type` alias and nowhere else.  `parse_typedef` is the only reader
            // of it; here the parser simply never looked, so an inline `size(1)` drew three
            // errors about the punctuation after it (`Expect token )`, `Tuple types require at
            // least 2 elements`, `Expect token }`) and named neither the modifier nor its home.
            // (It once also propped up a `NarrowSlot::of_slot` assertion about spare-code
            // types reaching only through an alias; C127 retired both the mechanism and the
            // assertion, and the rule stands on its own.)
            // PEEKED, never consumed: `parse_typedef` is the site that legitimately reads
            // `size`, and taking the token here made the stdlib's own `type i32 = integer
            // size(4)` stop parsing.  `on_d` is what tells the two apart — inside a `type`
            // alias it names the TYPE being defined, and the `size` ahead is that alias's.
            let in_alias =
                on_d != u32::MAX && self.data.def_type(on_d) == crate::data::DefType::Type;
            // Reported on BOTH passes, unlike most refusals: the parse derails at the `size`
            // token itself, so pass 2 never runs and a `!first_pass` gate made this silent
            // while three punctuation errors stood in for it.
            if !in_alias
                && self.lexer.peek().has == crate::lexer::LexItem::Identifier("size".to_string())
            {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`size(…)` is a property of a NAMED type — write it in a `type` alias \
                     (`type Small = integer limit(0, 200) size(1);`) and use that name here"
                );
                // CONSUME it and carry on as the plain range, the way `parse_type_limit`
                // recovers from a bound it refuses: left in the stream the modifier drew
                // three further errors about the punctuation after it, and the reader had to
                // decide which of the four was theirs.
                self.lexer.has_keyword("size");
                self.lexer.token("(");
                self.lexer.has_long();
                self.lexer.token(")");
            }
            // T1.7: check for `not null` annotation after the integer type
            let not_null = self.has_deprecated_not_null();
            if has_limit || not_null {
                // Phase 2c round 10c — all integer ranges stay as Type::Integer
                // (i64 storage + i64 arithmetic at rest).  Narrow-bounded
                // ranges (u8/u16/i8/i16/i32-range) get packed storage via
                // `forced_size`; wide ranges (up to u32::MAX) use full
                // 8-byte storage.  Type::Long is no longer produced.
                return Some(Type::Integer(IntegerSpec {
                    min,
                    max,
                    not_null,
                    forced_size: None,
                }));
            }
        }
        // `D-Scope` (@PLN165 D1): a type variable is a type only inside the definition whose
        // header declares it.  Its placeholder is a global definition, so without this any
        // later signature or struct field could name it — `fn g(x: T)` compiled and refused
        // every call, and `struct Holder { v: T }` reached layout as `__typevar_T`, reported at
        // the file's last line.  Refused where the name is written, in the author's words.
        if tp_nr != u32::MAX
            && self.data.type_var_bound_keys.contains_key(&tp_nr)
            && !self.is_header_type_var(tp_nr)
            && !self.refused_header_vars.iter().any(|n| n == type_name)
        {
            let msg = Self::type_var_out_of_scope(crate::data::Data::type_var_spelling(type_name));
            diagnostic!(self.lexer, Level::Error, "{msg}");
        }
        let dt = self.data.def_type(tp_nr);
        // `@FR-G-Scope`, `@C175` — an interface is a BOUND on a type variable, never a value
        // type (no runtime vtable/type-erased representation).  It
        // fell to the `None` below, which every caller spells in its own words — `Expecting a
        // type` for a parameter, `Expect token ;` for an annotated local — and none of them
        // named the interface or the bound that replaces it.  Reported on BOTH passes: a
        // local's annotation is parsed on pass 1, where the derail stops the run.  `Never`
        // poisons the site, so the call or the assignment that follows adds no second error.
        if tp_nr != u32::MAX && dt == DefType::Interface {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{type_name}` is an interface, not a type — a value always has a concrete \
                 type, and an interface only constrains one.  Take a type variable bounded by \
                 it, `fn f<T: {type_name}>(x: T)`, or name the concrete type"
            );
            return Some(Type::Never);
        }
        // `D-Template` — a generic struct is not a type until its arguments are named.
        if tp_nr != u32::MAX && dt == DefType::TypeTemplate && !self.lexer.peek_token("<") {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`{type_name}` is a generic struct — name its type arguments, \
                     `{type_name}<integer>`"
                );
                // The reported site is poisoned, so nothing reports it again.
                return Some(Type::Never);
            }
            return Some(Type::Unknown(0));
        }
        if tp_nr != u32::MAX
            && matches!(
                dt,
                DefType::Type | DefType::Enum | DefType::EnumValue | DefType::Struct
            )
        {
            // @PLN187 — the outermost type of a declaration was spelled with a user alias.
            // @PLN187 — a user alias spelled here: its fact is the alias itself.
            if dt == DefType::Type && self.data.def(tp_nr).source != crate::data::STD_SOURCE {
                self.own_fact = Some(AliasFact::Alias(tp_nr));
            }
            if matches!(dt, DefType::EnumValue)
                || (self.first_pass && matches!(dt, DefType::Struct))
            {
                // @FR-C-Var — a variant TYPE is a record variant, `Reference(S)`.  A PLAIN enum's
                // value is a discriminant with no record, so no expression ever has its type: a
                // parameter spelled with it is never selected, and beside a definition over the
                // enum every call silently reaches that one instead.  The enum is plain only
                // once its values are parsed, so this is asked on the second pass.
                if !self.first_pass && dt == DefType::EnumValue {
                    let parent = self.data.def(tp_nr).parent();
                    if matches!(
                        self.data.def(parent).returned().base(),
                        Type::Enum(_, false, _)
                    ) {
                        let enum_name = self.data.def(parent).name.clone();
                        let msg = Self::plain_value_type(type_name, &enum_name);
                        diagnostic!(self.lexer, Level::Error, "{msg}");
                    }
                }
                Some(Type::Reference(tp_nr, crate::data::Deps::unknown(dep)))
            } else if matches!(self.data.def(tp_nr).returned(), Type::Text(_)) {
                Some(Type::Text(crate::data::Deps::unknown(dep)))
            } else {
                // when a user-typed integer alias carries an
                // explicit `size(N)` annotation (e.g. `i32`, `u8`, `u16`),
                // stamp the forced width onto the returned Type::Integer so
                // the signal flows through `Box<Type>` in `Type::Vector` /
                // `Hash` / `Sorted` / `Index` to the element resolver
                // (Phase 2) and the indexing codegen (Phase 3).
                //
                // Skip the base `integer` primitive: its `forced_size = 8`
                // matches the default heuristic; stamping would clutter
                // every `Type::Integer` with `Some(8)` for no benefit.
                let mut tp = self.data.def(tp_nr).returned().clone();
                if type_name != "integer"
                    && let Type::Integer(mut spec) = tp
                    && let Some(forced) = self.data.forced_size(tp_nr)
                    && let Some(nz) = std::num::NonZeroU8::new(forced)
                    && forced != 8
                {
                    spec.forced_size = Some(nz);
                    tp = Type::Integer(spec);
                }
                // A `[param]` on the return type is this declaration's own borrow list, and
                // this arm builds its type by CLONING the named def's — which carries the
                // def's deps, not the declaration's.  Stamp the parsed list on, exactly as
                // the two arms above do, so a signature that says it returns a view of a
                // parameter says so in every type it can name.  Without this the annotation
                // parses, resolves its parameter, and is dropped: `field(self: JsonValue, …)
                // -> JsonValue[self]` read as an OWNED return, so the caller's local was
                // freed at scope end and it was the caller's own store that went
                // (@FR-H-View — a projection aliases the place, and freeing it is the
                // owner's business, never the viewer's).
                if !dep.is_empty() {
                    tp = tp.with_deps(&crate::data::Deps::unknown(dep));
                }
                Some(tp)
            }
        } else {
            None
        }
    }

    /// `@FR-F-Ret` — a parameter's and a return's type say what they hold: a `vector` without its
    /// element type is a list whose elements have no size, and was read past its end (loft#3558).
    /// The library's own operators take any list, so their callers leave a `vector` alone.
    fn refuse_unclear_type(&mut self, tp: &Type) {
        // (The answer of a function type is refused where it is read.)
        let said = matches!(tp.base(), Type::Function(_, answer, ..) if answer.has_unknown());
        if !self.first_pass && !said && tp.has_unknown() {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Expecting a clear type, found {}",
                tp.source_name(&self.data)
            );
        }
    }

    /// Reads a `const`, and answers whether it counts: not in a file `LOFT_NO_CONST` lists
    /// ([`crate::const_off`]).
    pub(crate) fn has_const(&mut self) -> bool {
        self.lexer.has_keyword("const") && !crate::const_off::skipped(&self.lexer.pos().file)
    }

    /// `@FR-B-RefType-Return` — parse a `-> ...` return type, accepting `-> &T`, `-> const &T`,
    /// `-> &const T`, `-> const T`, or `-> T` (`@FR-Const-Foreign`, @C139 when `const`).
    /// Returns `(tp, returned_ref, returned_const, returned_not_null)`.
    pub(crate) fn parse_return_type(&mut self, on_d: u32) -> (Type, bool, bool, bool) {
        let mut returned_const = self.has_const();
        let returned_ref = !self.lexer.peek_token("&&") && self.lexer.has_token("&");
        if returned_ref && !returned_const {
            returned_const = self.has_const();
        }
        let mut returned_not_null = false;
        let Some(mut tp) = self.parse_type_full(on_d, true) else {
            return (Type::Void, returned_ref, returned_const, false);
        };
        if self.has_deprecated_not_null() {
            returned_not_null = true;
        }
        if !self.default {
            self.refuse_unclear_type(&tp);
        }
        if returned_ref {
            if !self.first_pass && matches!(tp.base(), Type::Iterator(..)) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a generator cannot return a place (`-> &{}`) — an iterator produces values \
                     lazily and lives in no caller store; return `-> {}` instead",
                    tp.source_name(&self.data),
                    tp.source_name(&self.data)
                );
            }
            if matches!(tp.base(), Type::Tuple(_)) && !self.return_shape_depends_on_type_var(&tp) {
                tp = self.place_tuple_return(tp);
            } else if matches!(
                tp.base(),
                Type::Integer(..)
                    | Type::Single
                    | Type::Float
                    | Type::Boolean
                    | Type::Character
                    | Type::Enum(_, false, _)
                    | Type::Text(_)
            ) {
                tp = Type::RefVar(Box::new(tp));
            }
        }
        (tp, returned_ref, returned_const, returned_not_null)
    }

    /// Parse a type expression that may be a tuple `(T1, T2, ...)` or an identifier-based type.
    /// This is the entry point for type positions (return types, parameter types, annotations).
    /// @FR-B-RefType-OfVar — `&τ` is the type of a VARIABLE or PARAMETER linked to a place;
    /// every site that may legally carry one (a declared parameter, a local's annotation, a
    /// `fn(&τ)` parameter) consumes its `&` before it asks for the type.  A `&` that reaches
    /// the type itself sits where a value is held — a return, a field, an element, a tuple
    /// member — and was a parse cascade naming punctuation (*"Expect token {"*, *"Expect
    /// token ;"*).  Named here instead, and consumed so the type after it still parses.
    fn refuse_link_type(&mut self) {
        if self.lexer.peek_token("&") && !self.lexer.peek_token("&&") {
            self.lexer.has_token("&");
            diagnostic!(
                self.lexer,
                Level::Error,
                "`&` marks a variable, a parameter or a return type as a link to a place \
                 (`fn f(x: &T) -> &T`, `x = &a`); a field, an element or a tuple member holds a \
                 value and cannot be a link — drop the `&` (a field that points into another \
                 store is `reference<T>`)"
            );
        }
    }

    pub(crate) fn parse_type_full(&mut self, on_d: u32, returned: bool) -> Option<Type> {
        self.refuse_link_type();
        let place = std::mem::take(&mut self.type_place);
        if self.lexer.has_token("(") {
            // Tuple type: (T1, T2, ...)
            let mut types = Vec::new();
            let mut facts = Vec::new();
            loop {
                if self.lexer.peek_token(")") {
                    break;
                }
                self.type_fact = AliasFact::Plain;
                // `@FR-H-RefElem` — a stored reference is a struct FIELD; a tuple member holds a
                // value, and a `reference<T>` member was written as a copy of the record and
                // read as a pointer to one (loft#2926).  Every tuple type, wherever it is
                // written, reads its members here.
                if matches!(&self.lexer.peek().has, crate::lexer::LexItem::Identifier(n) if n == "reference")
                {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a tuple cannot hold a `reference<…>` member — a tuple member holds a \
                         value; name the pair as a struct with a reference field instead: \
                         `struct Link {{ k: integer, r: reference<T>? }}`"
                    );
                }
                let member = self.parse_type_full(on_d, false);
                facts.push(std::mem::take(&mut self.type_fact));
                if let Some(tp) = member {
                    types.push(tp);
                } else {
                    break;
                }
                if !self.lexer.has_token(",") {
                    break;
                }
            }
            self.lexer.token(")");
            // @PLN187 — `(Handle, u8)`: each member's fact, by position.
            self.type_fact = AliasFact::tuple(facts);
            if types.len() < 2 {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Tuple types require at least 2 elements"
                );
                return types.into_iter().next();
            }
            // Plan-06 phase 4d: register the synthetic `__tuple<…>`
            // struct as soon as the tuple type appears in a type
            // position (struct-field declaration, parameter, return
            // type, …).  Without this, `fill_database` later sees
            // `Type::Tuple` with `type_elm == u32::MAX` and silently
            // skips registering the host struct's tuple field —
            // leaving `database.position("v")` as `u16::MAX` when
            // codegen needs the host field offset.  Mirrors the
            // `sub_type` tuple arm below.  Idempotent.
            // `crate::limits`: a tuple holds at most 300 elements.
            if types.len() > self.data.limits.count as usize && !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a tuple holds at most {} elements, this type has {} — use a struct",
                    self.data.limits.count,
                    types.len()
                );
            }
            self.data.tuple_def(&mut self.lexer, &types);
            // A `?` after the closing paren.  `(N-Opt)` licenses `τ?` for every τ, but a tuple
            // is the one type former with NO representation for absence: `(L-Null)`'s sentinel
            // needs a value the type reserves and a tuple reserves none, and `(L-Null-Tag)`'s
            // discriminant is for a STRUCT stored inline.  The `?` was left unconsumed here, so
            // every position spelled it as a syntax cascade naming nothing — *"Expect token ;"*
            // for a local, *"Expect token )"* for a parameter, *"Expect token >"* inside a
            // `vector<…>`.  Consume it and name the refusal wherever the type is parsed, the
            // way the `value struct` case five lines into `parse_type` does — the other type
            // with no null to spend.  NOT gated on the second pass: a local's and a field's
            // declared type reach this branch on pass 1 only, so a pass-2 gate reports for a
            // parameter and stays silent for the two positions an author writes most often.
            // A `?` after `)` is a syntactic fact, so no resolution can change the answer.
            // `formal/types-history.md` D-Opt-NoNull.
            if self.lexer.has_token("?") {
                self.refuse_nullable_tuple(&Type::Tuple(types.clone()));
            }
            Some(Type::Tuple(types))
        } else if self.lexer.has_token("fn") {
            let tp = self.parse_fn_type(on_d);
            self.type_fact = AliasFact::Plain;
            Some(tp)
        } else if let Some(id) = self.lexer.has_identifier() {
            self.type_place = place;
            self.parse_type(on_d, &id, returned)
        } else {
            None
        }
    }

    /// @C119 — a tuple type is never nullable: the refusal of `tuple` with a `?`.
    pub(crate) fn refuse_nullable_tuple(&mut self, tuple: &Type) {
        let spelled = tuple.source_name(&self.data);
        diagnostic!(
            self.lexer,
            Level::Error,
            "`{spelled}?` is not allowed — a tuple is its members' bytes, with no \
             sentinel and no discriminant to spend on absence; make the MEMBERS nullable \
             (`(integer?, text?)`), or wrap the tuple in a `struct`, which can be `?`"
        );
    }

    pub(crate) fn sub_type(&mut self, on_d: u32, type_name: &str, link: Link) -> Option<Type> {
        self.type_fact = AliasFact::Plain;
        let tp = self.sub_type_inner(on_d, type_name, link);
        // @PLN187 — `vector<Handle>`: the element's fact, one level down.  Any other
        // collection holds records, whose fields carry their own facts.
        if type_name == "vector" {
            self.own_fact = Some(AliasFact::vector(std::mem::take(&mut self.type_fact)));
        }
        let tp = tp?;
        // @FR-L-Escape, @C116 (#318 sink R3): no collection of a closure-carrying struct.
        if crate::parser::vectors::is_collection(&tp) {
            self.refuse_closure_carrying_collection(&tp);
        }
        Some(tp)
    }

    /// `@FR-L-Escape`, `@C116` (#318 sink R3) — refuse a collection whose element type
    /// transitively carries a capturing closure, whether the collection type was written in syntax
    /// (`sub_type`) or inferred from a literal, comprehension, `map`, or generic substitution.
    pub(crate) fn refuse_closure_carrying_collection(&mut self, elem_or_coll: &Type) {
        if !self.first_pass
            && let Some((holder, field)) = self.closure_field_in(elem_or_coll)
        {
            let holder = Type::Reference(holder, crate::data::Deps::none()).source_name(&self.data);
            diagnostic!(
                self.lexer,
                Level::Error,
                "a collection cannot hold `{holder}`: its field `{field}` stores a closure with \
                 captures — keep the value in a local variable and pass it as an argument, or \
                 store a function without captures and put the captured value in a field beside it"
            );
        }
    }

    /// True when `vec` received an explicit declared type parsed by [`Self::sub_type`] (a
    /// `: TYPE` local annotation, a parameter, or the function's declared `-> vector<…>`
    /// `__retbuf`), so `sub_type` has already checked [`Self::refuse_closure_carrying_collection`].
    pub(crate) fn has_declared_collection_type(&self, vec: u16) -> bool {
        if vec == u16::MAX {
            return false;
        }
        let key = (self.context, vec);
        self.plain_declared.contains(&key)
            || self.abstract_vars.contains_key(&key)
            || self.vars.is_argument(vec)
            || self.vars.label(vec) == "__retbuf"
    }

    /// True when `tp` is already a collection with a resolved element type.
    pub(crate) fn is_resolved_collection(tp: &Type) -> bool {
        match tp.peel_link().base() {
            Type::Vector(elm, _) => !elm.is_unknown(),
            t => crate::parser::vectors::is_collection(t),
        }
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn sub_type_inner(&mut self, on_d: u32, type_name: &str, link: Link) -> Option<Type> {
        self.refuse_link_type();
        // Plan-06 phase 4d.A — accept tuple as the inner type of
        // `vector<(T1, T2, ...)>` (and reserve the same shape for
        // `iterator<(T1, T2)>` once that lands).  Without this, the
        // identifier-only check below would reject `(` and the parser
        // would mis-parse the rest of `<(...)>` as a less-than
        // expression on a bare `vector` type.
        if self.lexer.peek_token("(") {
            let tp = self.parse_type_full(on_d, false)?;
            // P189: register a synthetic tuple struct so the rest of
            // the type system (fill_database, type_def_nr, vector_of)
            // can treat the tuple identically to a named struct.
            // Idempotent — the same tuple shape resolves to the same
            // def_nr across the program.
            if let Type::Tuple(types) = &tp {
                self.data.tuple_def(&mut self.lexer, types);
            }
            return Some(match type_name {
                "vector" => {
                    self.lexer.closing_angle();
                    Type::Vector(Box::new(tp), crate::data::Deps::none())
                }
                "iterator" => {
                    let keeps = self.parse_cursor_keeps();
                    self.lexer.closing_angle();
                    Type::Iterator(Box::new(tp), Box::new(Type::Null), keeps)
                }
                _ => {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "{type_name}<(...)> not supported — tuple element types only \
                         allowed on vector / iterator"
                    );
                    self.lexer.has_closing_angle();
                    Type::Unknown(0)
                }
            });
        }
        // Plan-06 phase 4d.A.2 — recognise `fn` as a type-keyword inside
        // `vector<...>` and `iterator<...>`.  Before this, the parser
        // saw `vector<fn(integer) -> integer>`, sub_type's
        // identifier-only check rejected `fn`, the lexer reverted
        // past `<`, and the caller's annotation parser
        // (`parse_assign:1009`) entered a tight retry loop on the
        // unconsumed `<` — `loft --dump file.loft` hung at 100% CPU.
        //
        // Storage uses 4-byte i32 d_nr — `data::type_def_nr` and
        // `type_elm` route Type::Function to `i32`'s def_nr, and
        // `parser/vectors::get_type` returns `database.int(0, false)`
        // so vector elements are written as raw 4-byte d_nrs (the same
        // path `vector<i32>` uses).  At read-back time, the par
        // dispatcher's `read_tuple_at_wide` (with a single-element
        // `[Type::Function]` shape) inflates each row's 4 bytes into
        // the worker's 20-byte fn-ref slot ([8B i64 d_nr][12B null
        // closure DbRef]).
        if self.lexer.peek_token("fn") {
            self.lexer.token("fn");
            let tp = self.parse_fn_type(on_d);
            return Some(match type_name {
                "vector" => {
                    self.lexer.closing_angle();
                    Type::Vector(Box::new(tp), crate::data::Deps::none())
                }
                "iterator" => {
                    let keeps = self.parse_cursor_keeps();
                    self.lexer.closing_angle();
                    Type::Iterator(Box::new(tp), Box::new(Type::Null), keeps)
                }
                _ => {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "{type_name}<fn(...)> not supported — fn-ref element types \
                         only allowed on vector / iterator"
                    );
                    self.lexer.has_closing_angle();
                    Type::Unknown(0)
                }
            });
        }
        if let Some(sub_name) = self.lexer.has_identifier() {
            // @PLN25 storage-vs-access-nullability — a POSTFIX `?` on the element type
            // (`vector<S?>`) is the nullable-element opt-IN. Dense is the default: a
            // struct / enum element stores inline; `S?` synthesises the `__nullable<S>`
            // enum. The `?` is a flag on the type, not the headline — hence postfix,
            // pairing with `x ?? d`. Keyed collections stay dense (a key denotes
            // presence) — `?` there is an error.
            let mut nullable_elem = self.lexer.has_token("?");
            if nullable_elem && type_name != "vector" {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`?` (nullable element) is only valid on `vector` — `{type_name}` \
                     elements are always dense (a key / slot denotes presence)"
                );
            }
            // `@FR-H-RefElem` — a stored reference is a struct FIELD (`B-Ref-StoredRef`); as
            // a collection's element it had no meaning of its own and was read as the record
            // type, so the collection held COPIES and a write through either side never
            // reached the other — silently, on both backends.
            if sub_name == "reference"
                && matches!(
                    type_name,
                    "vector" | "sorted" | "hash" | "index" | "radix" | "spatial" | "trie"
                )
            {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a {type_name} cannot hold `reference<…>` elements — it would hold copies \
                     of the records; wrap the reference in a struct field instead: \
                     `struct Ref {{ r: reference<T> }}` and `{type_name}<Ref>`"
                );
            }
            // before trying to resolve the element type, fail fast if the
            // identifier shadows a non-type definition (constant, function).
            // parse_type silently returns None in that case; sub_type's later
            // assert!(self.first_pass) masks the issue in pass 1 and
            // typedef.rs::fill_database panics later when a struct-def happens
            // to carry the same name without being a real type.
            let dn = self.data.def_nr(&sub_name);
            if dn != u32::MAX {
                let dt = self.data.def_type(dn);
                if !matches!(
                    dt,
                    DefType::Struct
                        | DefType::Enum
                        | DefType::EnumValue
                        | DefType::Type
                        | DefType::Unknown
                        | DefType::TypeTemplate
                ) {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "'{}' is a {:?}, not a type — the element of {}<T> must \
                         be a struct or enum (defined at {})",
                        sub_name,
                        dt,
                        type_name,
                        self.data.def(dn).position()
                    );
                    // Consume the rest of the <...> so the parser stays
                    // synchronised on the next token.
                    self.lexer.recover_to(&[">", ";", "}"]);
                    self.lexer.has_closing_angle();
                    return Some(Type::Unknown(0));
                }
            }
            let element_is_template =
                dn != u32::MAX && self.data.def_type(dn) == DefType::TypeTemplate;
            self.forward_template_args = false;
            self.type_place = Self::type_place_in(type_name);
            if let Some(tp) = self.parse_type(on_d, &sub_name, false) {
                // `reference<B<T>>` naming a generic struct declared BELOW: its arguments were
                // read and set aside (`skip_forward_type_args`), so on this pass the pointer
                // has no target yet — `Unknown`, as the plain `B<T>` spelling is.  A pointer to
                // the stub would name the bare template once it is adopted (@PLN165 D7).
                if std::mem::take(&mut self.forward_template_args)
                    && type_name == "reference"
                    && let Type::Unknown(d) = tp
                {
                    self.lexer.closing_angle();
                    return Some(Type::Unknown(d));
                }
                // @PLN165 D3 — a template element (`vector<Box<integer>?>`) writes its `?`
                // after its own arguments, which `parse_type` has just read.
                if element_is_template && !nullable_elem && self.lexer.has_token("?") {
                    nullable_elem = true;
                    if type_name != "vector" {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "`?` (nullable element) is only valid on `vector` — `{type_name}` \
                             elements are always dense (a key / slot denotes presence)"
                        );
                    }
                } else if !nullable_elem && type_name != "vector" && matches!(tp, Type::Optional(_))
                {
                    // A `?` written after the element's own modifiers (`integer limit(0, 9)?`)
                    // is read by `parse_type` itself, past the identifier-adjacent test above —
                    // so ask the type it built.  Admitted, it typed an `iterator` element
                    // nullable that every other spelling refuses.
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`?` (nullable element) is only valid on `vector` — `{type_name}` \
                         elements are always dense (a key / slot denotes presence)"
                    );
                }
                // A QUALIFIED record element (`vector<lib::S?>`) writes its `?` after the
                // `::S` that `parse_type` reads, past the identifier-adjacent test above, so
                // it comes back as `Optional(S)`.  Left as that the element stayed DENSE and
                // a stored null read back as a present record (`@FR-N-Shape`: one notion,
                // `?` on a record element, whichever way the record is named).
                let tp = match tp {
                    Type::Optional(inner)
                        if type_name == "vector"
                            && !nullable_elem
                            && matches!(inner.base(), Type::Reference(..) | Type::Unknown(_)) =>
                    {
                        nullable_elem = true;
                        *inner
                    }
                    other => other,
                };
                let sub_nr = if let Type::Unknown(d) = tp {
                    d
                } else {
                    self.data.type_def_nr(&tp)
                };
                let mut fields = Vec::new();
                return Some(match type_name {
                    "index" => {
                        // @PLN25 — keyed collections (`index`/`hash`/`sorted`) are DENSE:
                        // nullability is a SEQUENCE concept (`vector`/`array`) only, so a keyed
                        // element is implicitly `not null` (a key denotes presence).  Accept an
                        // explicit `not null` in the definition as a no-op.  (Design:
                        // single-payload-refactor.md § "DESIGN DECISION (2026-06-20)".)
                        self.has_deprecated_not_null();
                        self.parse_fields(true, &mut fields);
                        let content = self.data.type_def_nr(&tp);
                        for (k, _) in &fields {
                            self.check_key_is_value(content, k, "index");
                        }
                        Type::Index(content, fields, crate::data::Deps::none())
                    }
                    "hash" => {
                        // Dense (implicitly `not null`) — see the `index` arm.
                        self.has_deprecated_not_null();
                        self.parse_fields(false, &mut fields);
                        self.data.set_referenced(sub_nr, on_d, Value::Null);
                        let mut f = Vec::new();
                        for (field, _) in fields {
                            self.check_key_is_value(sub_nr, &field, "hash");
                            f.push(field);
                        }
                        Type::Hash(sub_nr, f, crate::data::Deps::none())
                    }
                    "vector" => {
                        // @PLN25 E2/E3 — the ONE chokepoint where every inline
                        // `vector<S>` element type resolves (local / param / return /
                        // field / nested all reach here).  Default = nullable: rewrite
                        // a struct element `Reference(S)` to the synthetic
                        // `__nullable<S>` enum.  A `not null` after a NAMED element
                        // (`vector<Row not null>`) is the dense opt-out — consume it
                        // and skip the rewrite, leaving the bare inline struct.
                        // (Scalar elements consume their own `not null` in the type
                        // parse above, so this fires only for a named element.)
                        // `not null` still accepted (now redundant — dense IS the
                        // default) as a no-op, for back-compat with existing source.
                        self.has_deprecated_not_null();
                        self.lexer.closing_angle();
                        // loft#923 — a KEYED collection is not a vector element.
                        //
                        // ⚠ This is the chokepoint every WRITTEN `vector<…>` element passes
                        // through, and that is not every vector: an INFERRED literal
                        // (`hs = [mk(1), mk(2)]`) never writes the type, so it reached no
                        // check here and panicked the interpreter instead — the copy landed
                        // on `u16::MAX`, which the source-free bit masks to `0x7FFF`, an
                        // index into an 85-row table.  `parse_vector` asks
                        // `refuse_keyed_vector_element` for the same refusal.
                        //
                        // Nothing could ever fill one. A literal element types as the
                        // CONTENT struct ("cannot store vector<E> elements in a
                        // vector<hash<E,[\"k\"]>>"), and appending a keyed LOCAL walked
                        // off the type table. `--native` did not even get that far: the
                        // element type was never created, so the generated `init()`
                        // named a binding no line made and rustc refused the program.
                        // So it could be declared, and only declared.
                        //
                        // Refused where it is written rather than given storage — and
                        // the cure named below is a real one that costs nothing the
                        // element would not have cost.
                        //
                        // Named by its KIND, not by `Type::name`: a keyed type's
                        // registered name carries its key list in the schema's own
                        // spelling (`sorted<E,[("k", true)]>`), which is not what the
                        // author wrote and not something to hand back to them.
                        if self.refuse_keyed_vector_element(&tp) {
                            return Some(Type::Unknown(0));
                        }
                        // @PLN25 storage-vs-access-nullability: DENSE by default; the
                        // leading `?` (`vector<?S>`) opts in to a nullable element,
                        // synthesising the `__nullable<S>` enum.
                        let elem = if nullable_elem {
                            self.e2_nullable_elem(tp)
                        } else {
                            tp
                        };
                        Type::Vector(Box::new(elem), crate::data::Deps::none())
                    }
                    "sorted" => {
                        // Dense (implicitly `not null`) — see the `index` arm.
                        self.has_deprecated_not_null();
                        self.parse_fields(true, &mut fields);
                        for (k, _) in &fields {
                            self.check_key_is_value(sub_nr, k, "sorted");
                        }
                        Type::Sorted(sub_nr, fields, crate::data::Deps::none())
                    }
                    "trie" => {
                        // `trie<T[w]>` — a radix tree over ONE text key, answering
                        // exact lookup, key order and PREFIX.  Its own keyword rather
                        // than a `spatial` spelling because `spatial` means Morton
                        // interleaving of coordinate axes, and none of that applies to
                        // a word.  See doc/claude/plans/text-keyed-trie.md.
                        self.has_deprecated_not_null();
                        if self.lexer.peek_token("[") {
                            self.parse_fields(false, &mut fields);
                            self.data.set_referenced(sub_nr, on_d, Value::Null);
                            let f: Vec<String> = fields.into_iter().map(|(k, _)| k).collect();
                            if f.len() == 1 {
                                self.check_key_is_text(sub_nr, &f[0], true);
                                Type::Trie(sub_nr, f[0].clone(), crate::data::Deps::none())
                            } else if f.is_empty() {
                                // `parse_fields` refused the empty key list.
                                Type::Unknown(0)
                            } else {
                                diagnostic!(
                                    self.lexer,
                                    Level::Error,
                                    "trie<T[k]> keys on exactly ONE text field, got {} — a trie \
                                     orders one key's bytes, so several keys have no order to \
                                     share; use `sorted<T[a, b]>` for a multi-field order",
                                    f.len()
                                );
                                Type::Unknown(0)
                            }
                        } else {
                            self.lexer.closing_angle();
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                "trie<T[k]> needs its text key field, e.g. trie<Word[w]>"
                            );
                            Type::Unknown(0)
                        }
                    }
                    "spatial" => {
                        // @PLN48 S2 — `spatial<T[x, y]>` lowers to the shared `Radix`
                        // runtime kind (RADIX_TREE.md §8.1): the coordinate key fields
                        // become the Morton-interleaved axes.  Mirrors the `hash` arm;
                        // a spatial index needs its coordinate keys, so a bare
                        // `spatial<T>` (no key-spec) is a helpful error rather than a
                        // silent empty key.
                        self.has_deprecated_not_null();
                        if self.lexer.peek_token("[") {
                            self.parse_fields(false, &mut fields);
                            self.data.set_referenced(sub_nr, on_d, Value::Null);
                            let mut f = Vec::new();
                            for (field, _) in fields {
                                f.push(field);
                            }
                            // The Morton code interleaves at most `MAX_AXES` axes; a wider
                            // key would index past the `[u64; MAX_AXES]` array at runtime
                            // (a production panic).  Reject it here with a clean message.
                            if f.len() > crate::radix_db::MAX_AXES {
                                diagnostic!(
                                    self.lexer,
                                    Level::Error,
                                    "spatial<T[…]> supports at most {} coordinate axes, got {}",
                                    crate::radix_db::MAX_AXES,
                                    f.len()
                                );
                            }
                            for k in &f {
                                self.check_key_is_text(sub_nr, k, false);
                            }
                            Type::Radix(sub_nr, f, crate::data::Deps::none())
                        } else {
                            self.lexer.closing_angle();
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                "spatial<T[x, y]> needs coordinate key fields, e.g. spatial<Mob[x, y]>"
                            );
                            Type::Unknown(0)
                        }
                    }
                    "reference" => {
                        self.lexer.closing_angle();
                        self.data.set_referenced(sub_nr, on_d, Value::Null);
                        // #328: in struct-field position `reference<T>` is the
                        // documented POINTER — the `u16::MAX` dep is the
                        // auto-Reference share marker that selects the 12-byte
                        // `Parts::DbRef` layout in `fill_database` and the
                        // OpGetDbRef / OpSetDbRef read/write arms.  Without it
                        // the parse erased the pointer-ness: the field laid
                        // out as INLINE `T` bytes (a silent deep copy on
                        // write), `next: null` construction panicked on the
                        // unpositioned-field marker, and `reference<Self>`
                        // could not exist at all.  Non-field positions
                        // (locals, parameters, return types) keep the plain
                        // shape — their semantics are unchanged by #328.
                        // A generic struct's field is a struct field too (@PLN165 D7):
                        // `next: reference<Node<T>>?` is the list terminator in every instance.
                        if on_d != u32::MAX
                            && matches!(
                                self.data.def_type(on_d),
                                DefType::Struct | DefType::EnumValue | DefType::TypeTemplate
                            )
                        {
                            Type::Reference(sub_nr, crate::data::Deps::pointer_marker())
                        } else {
                            Type::Reference(sub_nr, crate::data::Deps::none())
                        }
                    }
                    "iterator" => {
                        // CO1.3c: comma and second type are optional for generators.
                        // iterator<T> = generator yield type; iterator<T, I> = collection iterator.
                        let keeps = self.parse_cursor_keeps();
                        let mut it_tp = Type::Null;
                        if self.lexer.has_token(",") {
                            if let Some(iter) = self.lexer.has_identifier() {
                                if let Some(it) = self.parse_type(on_d, &iter, false) {
                                    self.data.set_referenced(sub_nr, on_d, Value::Null);
                                    it_tp = it;
                                } else {
                                    diagnostic!(
                                        self.lexer,
                                        Level::Error,
                                        "Expect an iterator type"
                                    );
                                }
                            } else {
                                diagnostic!(self.lexer, Level::Error, "Expect an iterator type");
                            }
                        }
                        self.lexer.closing_angle();
                        Type::Iterator(Box::new(tp), Box::new(it_tp), keeps)
                    }
                    _ => {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Subtype only allowed on structures"
                        );
                        Type::Unknown(0)
                    }
                });
            }
            assert!(self.first_pass, "Incorrect handling of unknown types");
        } else {
            self.lexer.revert(link);
        }
        None
    }

    // <depend> ::= '[' { <field> [ ',' ] } ']'
    pub(crate) fn parse_depended(&mut self, returned: bool, dep: &mut Vec<u16>) {
        if self.default && returned && self.lexer.has_token("[") && self.context != u32::MAX {
            loop {
                if let Some(id) = self.lexer.has_identifier() {
                    if let Some(nr) = self.data.def(self.context).attr_names.get(&id) {
                        dep.push(*nr as u16);
                    } else {
                        diagnostic!(self.lexer, Level::Error, "Unknown field name '{id}'");
                    }
                } else {
                    diagnostic!(self.lexer, Level::Error, "Expected a field name");
                }
                if !self.lexer.has_token(",") {
                    break;
                }
            }
            self.lexer.token("]");
        }
    }

    pub(crate) fn parse_fields(&mut self, directions: bool, result: &mut Vec<(String, bool)>) {
        // A second type argument (`hash<integer, text>`) is a key and a value, which a keyed
        // collection does not have (@C110): it holds records keyed on a named field.
        if self.lexer.peek_token(",") {
            diagnostic!(
                self.lexer,
                Level::Error,
                "a keyed collection holds records keyed on a named field, not a key type and a \
                 value type — declare `struct Row {{ key: …, value: … }}` and write \
                 `hash<Row[key]>`; there is no `hash<K, V>`"
            );
            while !self.lexer.peek_token(">")
                && !self.lexer.peek_token(">>")
                && self.lexer.peek().has != crate::lexer::LexItem::None
            {
                self.lexer.cont();
            }
            self.lexer.closing_angle();
            return;
        }
        self.lexer.token("[");
        loop {
            let desc = self.lexer.has_token("-");
            if !directions && desc {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Structure doesn't support descending fields"
                );
            }
            if let Some(field) = self.lexer.has_identifier() {
                result.push((field, !desc));
            }
            if !self.lexer.has_token(",") {
                break;
            }
        }
        self.lexer.token("]");
        // @FR-Col-Hash / @FR-Col-Sorted / @FR-Col-Index / @FR-Col-Spatial — a keyed collection is
        // `kind<T[k…]>` with at least one key.  `[]` names none, so every record would share
        // the empty key and each insert would replace the last.
        if result.is_empty() {
            diagnostic!(
                self.lexer,
                Level::Error,
                "a keyed collection needs at least one key field — `[]` names none, so every \
                 record would share one key; name the field to key on, as in `hash<Row[id]>`, \
                 or hold the records in a `vector<…>`"
            );
        }
        self.lexer.closing_angle();
    }

    /// Does a declared `size(…)` agree with the range the same declaration promises?
    ///
    /// `@FR-L-Narrow` says a range-annotated integer stores in the SMALLEST width that HOLDS
    /// its range, and `@FR-L-Narrow-Decode` says the bytes carry `value - start`.  A
    /// `size(…)` that cannot hold the range satisfies neither: it is not the smallest such
    /// width because there is no such width below it, and the offset it would store does
    /// not fit.  The rule already decided this; what was missing is a site that asks.
    ///
    /// `limit(…)` says which values the type HOLDS and `size(…)` says how many bytes it gets,
    /// and nothing checked them against each other. A narrow integer stores the offset
    /// `value - min`, so `integer limit(0, 100000) size(1)` promises 100001 values and gives
    /// them 256 codes: `300` and `100000` both read back as `0`, in a struct field, a vector
    /// element, a vector literal and an element write, on both backends, with no diagnostic
    /// anywhere. The declaration is where that is decidable, and it is the only
    /// place the two halves are both in view.
    ///
    /// Only INTEGER types are judged. `size(12)` on the built-in `reference` alias is
    /// deliberate and `forced_size` is never consulted for it, so a non-integer annotation
    /// keeps the silence it had.
    fn check_declared_size(&mut self, d_nr: u32, width: Option<u64>) {
        // Through `base()` (`@FR-N-Shape`): the question is which FORMER this is, and a bare
        // `Type::Integer` match answers "no" for every `?` spelling of one.  No declaration
        // reaches here as an `Optional` today — `type T = integer? limit(0, 255) size(1)` does
        // not parse — so this is the shape the rule asks for rather than a case observed; the
        // reserved sentinel travels with it so the code COUNT stays right if it ever does.
        let declared = self.data.attr_type(d_nr, usize::MAX);
        let nullable = matches!(declared, Type::Optional(_));
        let Type::Integer(spec) = declared.base().clone() else {
            return;
        };
        let Some(width) = width.filter(|n| matches!(n, 1 | 2 | 4 | 8)) else {
            // Anything else is not a storage width. It used to be dropped in silence, so
            // `size(3)` laid the type out as the 8-byte default while the declaration said
            // three — one more way for a declaration to describe something the layout does
            // not do.
            diagnostic!(
                self.lexer,
                Level::Error,
                "a narrow integer is 1, 2, 4 or 8 bytes wide — `size(…)` names one of those"
            );
            return;
        };
        #[allow(clippy::cast_possible_truncation)]
        if spec.range_fits_width(width as u8, nullable) {
            if !spec.has_width_encoding(width as u8) {
                // `@FR-L-Narrow-Enc`: four bytes hold the count but neither 4-byte encoding
                // holds both signs past `i32::MAX`.
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`size(4)` stores a range inside -2147483647..2147483647 or one from 0 to \
                     4294967295, and `limit({}, {})` is neither — drop the `size(…)`, which \
                     stores it in 8 bytes, or narrow the limit",
                    spec.min,
                    spec.max
                );
            }
            return;
        }
        let codes = 1i64 << (8 * width);
        if spec.is_signed32_template() {
            // No `limit(…)` at all, so the range is the whole `integer` and no narrow width
            // can hold it. `i32` is the one alias that fits, because 4 bytes hold exactly its
            // range.
            diagnostic!(
                self.lexer,
                Level::Error,
                "`size({width})` holds {codes} values and a plain `integer` has more — say \
                 which values this type holds with `limit(lo, hi)`, or drop the `size(…)`"
            );
        } else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`size({width})` holds {codes} values and `limit({}, {})` needs {} — widen \
                 the size or narrow the limit",
                spec.min,
                spec.max,
                spec.range()
            );
        }
    }

    // <field_limit> ::= 'limit' '(' [ '-' ] <min-integer> ',' [ '-' ] <max-integer> ')'
    ///
    /// loft#1037 — a bound the spec cannot CARRY is refused here, not truncated.
    /// `IntegerSpec` holds `min: i32` / `max: u32`, so `limit(0, 5000000000)` used to
    /// store `5000000000 as u32` = `705032704`: the declaration silently became a
    /// range narrower than the one written, and the range guard then mapped every
    /// in-range value to the slot's default — `4999999995` read back as `0`, an
    /// ordinary value of the type, with nothing to distinguish it from a genuine
    /// out-of-range write.  A bound is the one thing in a declaration a program cannot
    /// check for itself, so an unrepresentable one is a compile error naming the
    /// representable edge and the type that does hold the value.
    pub(crate) fn parse_type_limit(&mut self, min: &mut i32, max: &mut i64) -> bool {
        if self.lexer.has_keyword("limit") {
            self.lexer.token("(");
            // A bound the type cannot carry is refused, and the declaration then RECOVERS as
            // the plain `integer` its message recommends: answering `true` with a defaulted
            // bound made the slot the narrow `integer(0, 2147483647)`, and the author's
            // in-range initialiser drew a second error about a type never written.
            let mut refused = false;
            let min_neg = self.lexer.has_token("-");
            if let Some(nr) = self.lexer.has_integer() {
                *min = if min_neg { -(nr as i32) } else { nr as i32 };
            } else if let Some(nr) = self.lexer.has_long() {
                // Beyond `i32`, so it tokenised as a Long and never reached the
                // branch above — which left `min` at its default and desynced the
                // parser into *"Expect token ,"*, an error about punctuation for a
                // bound that is simply too wide.  `i32::MIN` itself is reserved as the
                // null sentinel, so the lowest bound a declaration may name is
                // `i32::MIN + 1`.
                // Pass 2 only: a pass-1 diagnostic aborts before the second pass runs, so
                // reporting there would hide every other error in the file behind this
                // one.  The bound is read (and truncated) on both passes either way, and
                // pass 2 is where the program stops.
                let sign = if min_neg { "-" } else { "" };
                refused = true;
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "lower bound {sign}{nr} is outside the range `limit(...)` can carry \
                     ({} to {}); declare it plain `integer`, which holds the full 64-bit \
                     range, and check the bound in code",
                        i32::MIN + 1,
                        i32::MAX
                    );
                }
            }
            self.lexer.token(",");
            // The upper bound is signed: a range lying wholly below zero is
            // `value - start` in the smallest width that holds it, like any other
            // (`@FR-L-Narrow-Decode`).  It spans the same window the lower bound does at its
            // bottom and the wide template's `u32::MAX` at its top.
            let max_neg = self.lexer.has_token("-");
            let upper = if let Some(nr) = self.lexer.has_integer() {
                Some(i64::from(nr))
            } else {
                self.lexer
                    .has_long()
                    .map(|nr| i64::try_from(nr).unwrap_or(i64::MAX))
            };
            if let Some(nr) = upper {
                let v = if max_neg { -nr } else { nr };
                if (i64::from(i32::MIN) + 1..=i64::from(u32::MAX)).contains(&v) {
                    *max = v;
                } else {
                    refused = true;
                    if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "upper bound {v} is outside the range `limit(...)` can carry \
                             ({} to {}); declare it plain `integer`, which holds the full \
                             64-bit range, and check the bound in code",
                            i32::MIN + 1,
                            u32::MAX
                        );
                    }
                }
            }
            // An inverted range admits no value at all, so every store into it would be
            // refused with a message about narrowing rather than about the declaration.
            if !refused && i64::from(*min) > *max {
                refused = true;
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`limit({min}, {max})` holds no value: the lower bound is above the \
                         upper one; write the smaller bound first"
                    );
                }
            }
            self.lexer.token(")");
            self.limit_refused |= refused;
            !refused
        } else {
            false
        }
    }

    // <struct> = 'struct' <identifier> [ ':' <type> ] '{' <param-id> ':' <field> { ',' <param-id> ':' <field> } '}'
    /// @PLN86 P6.1 — a `capability <dotted.name>` top-level declaration.  Registers
    /// a namespaced capability group that functions + data members link to via the
    /// `group#right` notation (P6.2 / P6.4); the dotted name IS the namespace (matched
    /// hierarchically on the grant side, like the existing `fs.read` groups).  A
    /// capability has no code or type — it is a pure annotation target — so this only
    /// records the name; a `group#right` link to an UNDECLARED group is a load error,
    /// validated at admission once every declaration is registered.  `capability` is a
    /// contextual keyword (not reserved), so it never shadows an identifier.
    pub(crate) fn parse_capability(&mut self) -> bool {
        if !self.lexer.has_keyword("capability") {
            return false;
        }
        let Some(mut name) = self.lexer.has_identifier() else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Expect a capability name after `capability`"
            );
            return true;
        };
        // A dotted name (`cmd.move`) is the namespace, like the `fs.read` groups.
        while self.lexer.has_token(".") {
            let Some(seg) = self.lexer.has_identifier() else {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Expect an identifier after `.` in a capability name"
                );
                return true;
            };
            name.push('.');
            name.push_str(&seg);
        }
        self.declared_capabilities.insert(name);
        true
    }

    /// @PLN86 P6.2 — try to parse a `group#right` capability-link token in a position
    /// where one is OPTIONAL: a dotted group, `#`, then one of `read`/`update`/`append`.
    /// Returns the canonical `"group#right"` string; returns `None` **silently** when
    /// no link is present (the next token is not an identifier — e.g. the `;`/`{`
    /// terminator after a signature, or a field separator); errors only on a *malformed*
    /// link (a group with no `#right`).  The group's existence as a declared `capability`
    /// is validated at admission, so forward + cross-file declarations resolve.  Shared
    /// by the function call gate (P6.2, in the signature) and a struct-field link (P6.4).
    pub(crate) fn try_cap_link(&mut self) -> Option<String> {
        // NON-DESTRUCTIVE: in this optional position the next token might instead be
        // a separator, a default `=`, or a field-modifier keyword (`not`, `assert`)
        // — all of which lex as ordinary tokens/identifiers.  So consume nothing
        // unless this is really a link: save the cursor and revert on a miss.  Only
        // a real `#` followed by a bad right is a hard error.
        let saved = self.lexer.link();
        let Some(mut group) = self.lexer.has_identifier() else {
            return None; // no identifier consumed
        };
        while self.lexer.has_token(".") {
            let Some(seg) = self.lexer.has_identifier() else {
                self.lexer.revert(saved);
                return None;
            };
            group.push('.');
            group.push_str(&seg);
        }
        if !self.lexer.has_token("#") {
            // not a link (e.g. `not null`, `assert(...)`, the next field) — un-consume.
            self.lexer.revert(saved);
            return None;
        }
        let Some(right) = self.lexer.has_identifier() else {
            self.lexer.revert(saved);
            return None;
        };
        if crate::sandbox::Right::parse(&right).is_none() {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Unknown capability right `{right}` — expected read, update, or append"
            );
            return None;
        }
        Some(format!("{group}#{right}"))
    }

    /// @PLN86 P6.4 — consume zero-or-more `group#right` capability links after a
    /// struct field's type (`health: int stats#read stats#update`), recording each
    /// on `(struct, field)` for the admission walk.  Consumed every pass, recorded
    /// once (first pass) so the per-field link list does not double on re-parse.
    pub(crate) fn parse_field_links(&mut self, d_nr: u32, a_name: &str, a_type: &Type) {
        while let Some(token) = self.try_cap_link() {
            // `@FR-Cap-Write`: `r = append ⟹ m : collection`.  An `#append` link on a scalar
            // field names a right that cannot exist — a scalar `+=` is an update — and it was
            // accepted, then admitted that update under the append grant.
            if token.ends_with("#append")
                && !matches!(
                    a_type.base(),
                    Type::Vector(..)
                        | Type::Hash(..)
                        | Type::Sorted(..)
                        | Type::Index(..)
                        | Type::Radix(..)
                        | Type::Trie(..)
                        | Type::Unknown(_)
                )
            {
                if self.first_pass {
                    continue;
                }
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`{token}` on `{a_name}`: an append grows a collection, and `{a_name}` is `{}` \
                     — a `+=` on it changes the value in place, which is an update; link it \
                     `…#update`",
                    a_type.source_name(&self.data)
                );
                continue;
            }
            if self.first_pass {
                self.record_member_link(d_nr, a_name, token);
            }
        }
    }

    /// Refuse a SECOND `index` field over the same element type and the same key
    /// in one structure.
    ///
    /// Two keyed fields over one element type in one structure are two routes to
    /// ONE record set — the linked-collection group (@C113).
    ///
    /// It is refused rather than made to work because there is nothing to make
    /// work: a second index with the SAME key answers exactly what the first
    /// answers, in the same order. A different key is a different type with its
    /// own link triple, so `index<E[k]> + index<E[n]>` is untouched and correct.
    fn reject_duplicate_index(&mut self, d_nr: u32, a_name: &str, a_type: &Type) {
        // @FR-Col-Group — membership of a record set is not about whether a MEMBER is nullable,
        // and two `index` members over one element type are refused because an index keeps its
        // tree links in a field OF the record (DESIGN_DECISIONS.md, the two-index ruling).
        //
        // @FR-L-Null — `base()` on both sides: a `?` on a field is a compile-time bit over the
        // same storage, so `index<E[k]>?` is the same tree over the same records as
        // `index<E[k]>`.  Asked bare, a nullable spelling escaped this refusal on either side
        // and the two indexes then overwrote each other's links in the one field the record
        // has for them — a lookup answering null for a record its own `for` loop yields.
        let Type::Index(elem, keys, _) = a_type.base() else {
            return;
        };
        for a_nr in 0..self.data.attributes(d_nr) {
            let Type::Index(other_elem, other_keys, _) =
                self.data.attr_type(d_nr, a_nr).base().clone()
            else {
                continue;
            };
            if other_elem != *elem || other_keys != *keys {
                continue;
            }
            let earlier = self.data.attr_name(d_nr, a_nr);
            // The same NAME is the same field declared twice — a re-derivation
            // (generic instantiation, a stub refilled), not two indexes.
            if earlier == a_name {
                continue;
            }
            // Spelled the way the user wrote it — `Type::show` renders an index as
            // its debug pair (`index<E,[("k", true)]>`), which nothing reading the
            // error would recognise as their own declaration.
            let spelled = keys
                .iter()
                .map(|(k, asc)| if *asc { k.clone() } else { format!("-{k}") })
                .collect::<Vec<_>>()
                .join(",");
            let shown = format!("index<{}[{spelled}]>", self.data.def(*elem).name);
            diagnostic!(
                self.lexer,
                Level::Error,
                "'{a_name}' and '{earlier}' are both '{shown}' in the same structure — two \
                 indexes cannot share records, because an index keeps its tree links in a \
                 field of the record and one field of links cannot hold two trees. Give the \
                 second route a different kind ('hash' or 'sorted' over the same records), \
                 or index a different key"
            );
            return;
        }
    }

    // @F12 — struct records (fields, `= default`, `computed`, `limit`/`not null`/`assert`)
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_struct(&mut self) -> bool {
        // `D-Scope` — the previous function's header does not reach this declaration.
        self.cur_type_vars.clear();
        self.refused_header_vars.clear();
        // @PLN101 — optional `value` modifier: `value struct T {…}` marks T a value (copy,
        // inline, non-null) type. `value` is a plain IDENTIFIER (not a keyword), so peek it
        // (`has_token` only matches Token lexemes) and consume only the `value struct` prefix.
        let is_value = matches!(
            self.lexer.peek().has,
            crate::lexer::LexItem::Identifier(ref t) if t == "value"
        );
        if is_value {
            self.lexer.cont();
        }
        if !self.lexer.has_token("struct") {
            if is_value {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`value` must be followed by `struct`"
                );
                return true;
            }
            return false;
        }
        let Some(id) = self.lexer.has_identifier() else {
            diagnostic!(self.lexer, Level::Error, "Expect attribute");
            return true;
        };
        // @PLN165 D2 — a struct may declare type variables; it is then a TEMPLATE.
        let header = if self.lexer.peek_token("<") && crate::keys::generic_types_enabled() {
            self.parse_type_var_header()
        } else {
            self.refuse_type_var_header("a struct", &id);
            Vec::new()
        };
        let mut d_nr = self.data.def_nr(&id);
        // @PLN22 Phase 2 — shadow a prelude/import struct of the same key.  This
        // includes the stdlib's generic type-var marker (`<T>`): a user `struct T`
        // shadows it just like the enum path does, so `T` is a usable type name.
        // (A SAME-SOURCE clash — the user's own `struct T` plus their own `fn foo<T>`
        // — keeps `prelude_shadowed` false, so it still hits the "reserved" arm below.)
        // … and the same shadow where the parse SHARES the stdlib's source id: a REPL input,
        // a `<host>` string and the test harness all parse at source 0 on purpose (`parse_str`:
        // "the source stays the stdlib's"), so `prelude_shadowed` — which asks the source id —
        // answers no for every one of them and the same-source arm below fired on a stdlib
        // type variable.  `map<T, U>` and `reduce<T, U>` (@PLN165 E5–E7) made `U` such a
        // variable, and seven `struct U` tests stopped compiling with *"'U' is reserved as a
        // generic type variable"* — a name the SAME program compiles as a file.  The
        // definition's FILE is what says whose declaration it is, which is what
        // `Definition::position` is for ("only allow redefinitions within the same file").
        if self.prelude_shadowed(&id) || (self.first_pass && self.release_unseen_stub(d_nr, &id)) {
            d_nr = u32::MAX;
        }
        // A second definition of a taken name: its fields would land in the FIRST one, so
        // every shared field name would report again as "already declared".
        let mut conflict = false;
        if d_nr == u32::MAX {
            d_nr = self.data.add_def(&id, self.lexer.pos(), DefType::Struct);
            self.data.definitions[d_nr as usize].returned =
                Type::Reference(d_nr, crate::data::Deps::none());
        } else if self.first_pass {
            // A type variable's placeholder holds no spelling (@FR-G-Gen-Scope), so `d_nr`
            // here is a definition the program wrote.
            if self.data.def_type(d_nr) == DefType::Unknown
                && matches!(
                    self.data.definitions[d_nr as usize].returned,
                    Type::Unknown(_)
                )
            {
                // Adopt a genuine same-file forward-reference placeholder (an
                // `add_def(.., DefType::Unknown)` stub left by a use-before-def).
                // A reserved builtin type-keyword forward-declared in the stdlib
                // (e.g. `type iterator;`) is `DefType::Type` with an Unknown
                // returned type — it must NOT be adopted, or `struct iterator`
                // would silently shadow the builtin.  Without the def_type guard
                // it fell through here; now it lands in the conflict arm below.
                self.data.definitions[d_nr as usize].position = *self.lexer.pos();
                self.data.definitions[d_nr as usize].def_type = DefType::Struct;
                self.data.definitions[d_nr as usize].returned =
                    Type::Reference(d_nr, crate::data::Deps::none());
                self.data.note_stub_adopted(d_nr);
            } else {
                let prev_pos = *self.data.def(d_nr).position();
                let prev_kind = self.data.def(d_nr).def_type().described();
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "struct '{id}' conflicts with {prev_kind} of the same name \
                     already defined at {prev_pos} — pick a different name"
                );
                conflict = true;
            }
        }
        // `D-Template` — a struct with a header is a type template: its variables are types
        // in its fields, and the definition is its own kind, so no struct site lays it out.
        self.context_type_template = d_nr;
        if !header.is_empty() {
            self.bind_type_header(&header);
            self.data.definitions[d_nr as usize].def_type = DefType::TypeTemplate;
            self.note_walk_type(d_nr);
        }
        let context = self.context;
        self.context = d_nr;
        // @PLN101 — mark the value-struct kind now that d_nr is the confirmed struct def.
        if is_value {
            self.data.value_structs.insert(d_nr);
        }
        self.lexer.token("{");
        // Each field's NAME with the position it starts at — what a diagnostic about the
        // SHAPE of the declaration has to point at.
        let mut field_at: Vec<(String, crate::lexer::Position)> = Vec::new();
        let mut fills = FieldFills::default();
        loop {
            // @PLN187 (C140) — a field is private to its file; `pub` shows it.
            let is_pub = self.lexer.has_token("pub");
            // @PLN40 — a `const` field is write-once at construction.  Consume the
            // keyword (if present) and mark the field once it has parsed; see
            // doc/claude/plans/40-const-fields/.
            let is_const = self.has_const();
            // The field name is the current token, so this is its START.
            let field_pos = *self.lexer.peek_pos();
            let Some(a_name) = self.lexer.has_identifier() else {
                diagnostic!(self.lexer, Level::Error, "Expect attribute");
                self.context = context;
                return true;
            };
            if self.first_pass && !conflict && self.data.attr(d_nr, &a_name) != usize::MAX {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "field `{}` is already declared",
                    a_name
                );
            }
            self.lexer.token(":");
            field_at.push((a_name.clone(), field_pos));
            // `crate::limits`: a struct holds at most 300 fields.
            if field_at.len() == self.data.limits.count as usize + 1 && self.first_pass {
                self.lexer.pos_diagnostic(
                    Level::Error,
                    &field_pos,
                    &format!(
                        "a struct holds at most {} fields — `{a_name}` is one more; group some \
                         of them into a struct of their own",
                        self.data.limits.count
                    ),
                );
            }
            self.parse_ordered_field(d_nr, &a_name, field_pos, &mut fills);
            if is_pub {
                self.mark_pub_field(d_nr, &a_name);
            }
            if is_const {
                self.mark_const_field(d_nr, &a_name);
            }
            if !self.lexer.has_token(",") || self.lexer.peek_token("}") {
                break;
            }
        }
        self.read_late_defaults(d_nr, &mut fills);
        self.lexer.token("}");
        self.lexer.has_token(";");
        // @PLN165 D7 — an instance this declaration minted (`Tree<T>` in `kids:
        // vector<Tree<T>>`) copied only the fields parsed before it; and a template may
        // mention itself only regularly.
        if self.data.def_type(d_nr) == DefType::TypeTemplate
            && self.template_is_regular(d_nr, &field_at)
        {
            self.data.refresh_instances(&mut self.lexer, d_nr);
        } else if !self.first_pass {
            crate::typedef::lay_out_late(&mut self.data, &mut self.database, d_nr);
        }
        self.link_shared_nullable_views(d_nr);
        self.advise_group_apart(d_nr, &field_at);
        self.advise_group_same_key(d_nr, &field_at);
        self.check_field_fills(&fills);
        self.context = context;
        self.cur_type_vars.clear();
        true
    }

    /// Bind a TYPE template's header (@PLN165 D2): each variable to its placeholder, as a
    /// function's header binds them, and each bound set to the stubs its fields' methods
    /// will call.
    fn bind_type_header(&mut self, header: &[HeaderVar]) {
        for var in header {
            let holder = self.bind_header_var(var);
            if holder != u32::MAX {
                self.cur_type_vars.push((var.name.clone(), holder));
            }
        }
        // The variables in HEADER order: `Box<integer, text>` binds its arguments by position.
        let params: Vec<u32> = self.cur_type_vars.iter().map(|(_, h)| *h).collect();
        if params.len() == header.len() {
            self.data.definitions[self.context_type_template as usize].type_params = params;
        }
        for var in header {
            if var.bounds.is_empty() {
                continue;
            }
            let bounds = self.resolve_bound_names(&var.bounds);
            if let Some(&(_, holder)) = self.cur_type_vars.iter().find(|(n, _)| *n == var.name) {
                self.data.definitions[holder as usize]
                    .bounds
                    .clone_from(&bounds);
                self.create_bound_method_stubs(holder, &bounds);
            }
        }
    }

    /// @PLN25 Scope B — a keyed field that shares its record set with a sibling NULLABLE
    /// vector (the `other_indexes` "two views, one record set" pattern, e.g.
    /// `struct Db { entries: vector<S?>, lookup: hash<S[k]> }`) indexes the `Some`-wrapped
    /// records, not dense `S`.  Rewrite such a view's element from `S` to the sibling's
    /// `__nullable<S>` enum so the parser type, db storage, lookup type-id, and field-access all
    /// agree on ONE type: the db link then matches by content, `determine_keys` bakes the key at
    /// the payload offset, and `c.lookup[k].field` unwraps via the `Some` payload sub-ref — all
    /// reusing the kept nullable machinery.
    ///
    /// **Every keyed kind is a view on the same terms** (@FR-Col-Group) — `hash`, `sorted`,
    /// `index`, `spatial` and `trie` are the set `Stores::field` groups, so the rewrite covers
    /// exactly that set.
    /// Naming a subset does not refuse the pairing: the view's element type simply stays `S`
    /// while the vector's is `__nullable<S>`, the two no longer match by content, and the
    /// declaration silently builds a SECOND, independent collection that every insert through
    /// the vector misses.
    ///
    /// **The `?` a member carries on ITSELF is not part of the question.**  `Optional(τ)` is
    /// τ's slot plus a compile-time bit (@FR-L-Null), so `hash<S[k]>?` and `vector<S?>?` name
    /// the same element type their dense spellings do and belong to the same group.  Both
    /// halves below peel before they ask, and the rewrite restores the wrapper, so a member
    /// keeps the nullability its author wrote and still joins.
    ///
    /// A DENSE vector sibling's element is `Reference(S)`, not the `Enum`, so nothing matches
    /// and the rewrite is a no-op — which is also what makes it inert with the `LOFT_E2_SYNTH`
    /// gate off.  The trigger is the `?` the author wrote (`vector<S?>`), gate or no gate.
    /// Refuse a linked group whose members disagree about NULLABILITY — a dense `vector<S>`
    /// beside a `vector<S?>`, with a keyed member to group them.
    ///
    /// Two rules meet here and cannot both hold.  `@FR-Col-Group` says membership is "not about
    /// whether the element is dense (`vector<E>`) or nullable (`vector<E?>`)", so all three
    /// are ROUTES to one record set.  `@FR-N-Dense` says a `vector<E>` stores `E` and its
    /// elements are non-null unless the author wrote `vector<E?>`.  One record set that may
    /// hold absence cannot be read through a non-null element type: the records are not even
    /// the same shape, since a nullable element is the tagged `__nullable<E>` (a discriminant
    /// plus the payload) and a dense one is `E` itself.
    ///
    /// Measured both ways before choosing the refusal.  Left as it was, the dense member
    /// silently falls out of its own group — a write through it reaches nothing else, and
    /// `len` of the member that never received the record is a legal `0`.  Made to
    /// join by comparing the element through the nullable peel, it receives the record and
    /// MISREADS it: `a[0].n` answered `7` and `a[0].k` answered `2`, the `Some` discriminant
    /// — a zero turned into garbage, which is worse.
    ///
    /// So the declaration has no coherent meaning and is declined at the point the group would
    /// form, with a message naming the cure.  That is the direction `D-bind-17` took for `&τ?`
    /// and the direction the freeze axis wants: a refusal is loud, and both alternatives here
    /// are silent.  Rewriting the DENSE member to nullable is not open — it would give the
    /// author an element type they did not write and contradict `@FR-N-Dense`.
    ///
    /// Only fires where a group would actually form: two vectors with NO keyed member over
    /// that element type are independent (`@FR-Col-Group`'s last sentence), so a dense and a
    /// nullable vector alone keep compiling.
    ///
    /// @C117 — a linked group's members share one element layout; a dense and a nullable member are
    /// refused.
    fn refuse_mixed_nullability_group(
        &mut self,
        d_nr: u32,
        n: usize,
        nullable_of: &std::collections::HashMap<u32, u32>,
    ) {
        for a in 0..n {
            let declared = match self.data.attr_type(d_nr, a) {
                Type::Optional(inner) => *inner,
                other => other,
            };
            // A DENSE vector over a struct that also has a NULLABLE sibling in this struct.
            let Type::Vector(inner, _) = declared else {
                continue;
            };
            let Type::Reference(s, _) = *inner else {
                continue;
            };
            if !nullable_of.contains_key(&s) {
                continue;
            }
            // …and a KEYED member over the same struct, which is what makes them one group.
            let keyed = (0..n).any(|k| {
                let kt = match self.data.attr_type(d_nr, k) {
                    Type::Optional(i) => *i,
                    other => other,
                };
                matches!(kt,
                    Type::Hash(el, _, _)
                        | Type::Sorted(el, _, _)
                        | Type::Index(el, _, _)
                        | Type::Radix(el, _, _)
                        | Type::Trie(el, _, _) if el == s)
            });
            if !keyed {
                continue;
            }
            let dense = self.data.def(d_nr).attributes[a].name.clone();
            let elem = self.data.def(s).original_name().clone();
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{dense}` holds `{elem}` while another member of its record set holds `{elem}?` — one set cannot be read both ways, because a nullable element is stored behind a tag and a dense one is not. Write `{dense}: vector<{elem}?>` to join the group, or drop the keyed member that groups them"
            );
            return;
        }
    }

    fn link_shared_nullable_views(&mut self, d_nr: u32) {
        let n = self.data.definitions[d_nr as usize].attributes.len();
        // payload struct `S` -> its `__nullable<S>` enum, gathered from nullable vector siblings.
        let mut nullable_of: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
        for a in 0..n {
            // A nullable FIELD still has the element type the pairing is about: `?` is a
            // compile-time bit over the same slot (@FR-L-Null), so `vector<S?>?` carries the
            // `__nullable<S>` this gather looks for exactly as `vector<S?>` does.
            let declared = match self.data.attr_type(d_nr, a) {
                Type::Optional(inner) => *inner,
                other => other,
            };
            if let Type::Vector(inner, _) = declared
                && let Type::Enum(nd, true, _) = *inner
                // ONLY the synth `__nullable<S>` enum — not an arbitrary user struct-enum
                // element (`vector<Shape>`), whose `variant_of(.., "Some")` would be MAX.
                && self.data.def(nd).name().starts_with("__nullable<")
            {
                let some = self.data.variant_of(nd, "Some");
                let pa = self.data.attr(some, "payload");
                if pa != usize::MAX
                    && let Type::Reference(s, _) = self.data.attr_type(some, pa)
                {
                    nullable_of.insert(s, nd);
                }
            }
        }
        if nullable_of.is_empty() {
            return;
        }
        self.refuse_mixed_nullability_group(d_nr, n, &nullable_of);
        for a in 0..n {
            // Which record set a view indexes is a question about its ELEMENT, so it is asked
            // of the peeled type and the wrapper is restored below: a member declared
            // `hash<S[k]>?` is a collection over `S` in this struct and is therefore a member
            // of the group (@FR-Col-Group), and it keeps the nullability its author wrote.
            let (declared, nullable_field) = match self.data.attr_type(d_nr, a) {
                Type::Optional(inner) => (*inner, true),
                other => (other, false),
            };
            let rewritten = match declared {
                Type::Hash(el, keys, deps) => {
                    nullable_of.get(&el).map(|&nd| Type::Hash(nd, keys, deps))
                }
                Type::Sorted(el, keys, deps) => {
                    nullable_of.get(&el).map(|&nd| Type::Sorted(nd, keys, deps))
                }
                Type::Index(el, keys, deps) => {
                    nullable_of.get(&el).map(|&nd| Type::Index(nd, keys, deps))
                }
                Type::Radix(el, keys, deps) => {
                    nullable_of.get(&el).map(|&nd| Type::Radix(nd, keys, deps))
                }
                Type::Trie(el, key, deps) => {
                    nullable_of.get(&el).map(|&nd| Type::Trie(nd, key, deps))
                }
                _ => None,
            };
            if let Some(t) = rewritten {
                self.data.definitions[d_nr as usize].attributes[a].typedef =
                    if nullable_field { Type::optional(t) } else { t };
            }
        }
    }

    /// The kind and key a keyed collection field is written with — what two members of one
    /// linked group must share to index the same records the same way.  `index` is left out:
    /// a second same-key `index` is refused outright (`reject_duplicate_index`, @C113).
    fn same_key_signature(tp: &Type) -> Option<(&'static str, String)> {
        let spell = |keys: &[(String, bool)]| {
            keys.iter()
                .map(|(k, asc)| if *asc { k.clone() } else { format!("-{k}") })
                .collect::<Vec<_>>()
                .join(",")
        };
        match tp.base() {
            Type::Hash(_, keys, _) => Some(("hash", keys.join(","))),
            Type::Sorted(_, keys, _) => Some(("sorted", spell(keys))),
            Type::Radix(_, keys, _) => Some(("spatial", keys.join(","))),
            Type::Trie(_, key, _) => Some(("trie", key.clone())),
            _ => None,
        }
    }

    /// Advise when two members of one linked collection group are the SAME kind over the same
    /// key — @FR-Col-Group made legible where the group cannot be meant.
    ///
    /// Two collections over one element type in one struct are one record set, so a second
    /// `hash<E[k]>` beside the first holds exactly the records the first holds, under the
    /// same key: it answers nothing the first does not.  The group is legal and the language
    /// keeps it (a test may want two routes); what such a pair almost always is, though, is
    /// two tables meant to be separate that happen to share an element type — and adjacency,
    /// `advise_group_apart`'s signal, says nothing about that, because two tables are usually
    /// declared side by side.  Advice, as the group lints are: an intended group is never
    /// wrong.  The line points at the later member.
    fn advise_group_same_key(&mut self, d_nr: u32, field_at: &[(String, crate::lexer::Position)]) {
        if self.default || self.first_pass || !crate::keys::group_same_key_lint_enabled() {
            return;
        }
        for (elem, members) in self.collection_groups(d_nr) {
            for (j, later) in members.iter().enumerate() {
                let Some(sig) = Self::same_key_signature(&self.data.attr_type(d_nr, later.a_nr))
                else {
                    continue;
                };
                let Some(earlier) = members[..j].iter().find(|m| {
                    Self::same_key_signature(&self.data.attr_type(d_nr, m.a_nr)).as_ref()
                        == Some(&sig)
                }) else {
                    continue;
                };
                let Some((_, at)) = field_at.iter().find(|(nm, _)| *nm == later.name) else {
                    continue;
                };
                let elem_name = self.data.def(elem).name.clone();
                let elem_name = elem_name
                    .strip_prefix("__nullable<")
                    .and_then(|n| n.strip_suffix('>'))
                    .unwrap_or(&elem_name)
                    .to_string();
                let shown = format!("{}<{elem_name}[{}]>", sig.0, sig.1);
                diagnostic_at!(
                    self.lexer,
                    at,
                    Level::Advice,
                    code = "linked-group-same-key",
                    "`{}` and `{}` are both `{shown}` in one struct, so they are one record set \
                     — two collections over one element type in one struct are two routes to \
                     the same records — and `{}` holds exactly what `{}` holds",
                    later.name,
                    earlier.name,
                    later.name,
                    earlier.name
                );
                self.lexer.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Conditional,
                    title: format!(
                        "give `{}` its own element type so the two tables stay apart",
                        later.name
                    ),
                    condition: Some("they were meant to be separate tables".to_string()),
                    edit: None,
                    concept: "keyed collections",
                    concept_ref: "@F7",
                });
                self.lexer.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Conditional,
                    title: format!(
                        "remove `{}`: it answers what `{}` does",
                        later.name, earlier.name
                    ),
                    condition: Some("a second route to the same records was meant".to_string()),
                    edit: None,
                    concept: "keyed collections",
                    concept_ref: "@F7",
                });
            }
        }
    }

    /// Advise when a linked collection group's members are declared APART — @FR-Col-Group
    /// made legible at the one place it is decidable.
    ///
    /// Two collections over one element type in one struct are one record set, and the
    /// declaration is the only place that is decidable — by the time a `len` reads 0 the
    /// question looks like an empty collection instead. Nothing else in the source says
    /// which of the two you have.
    ///
    /// Fires only when an unrelated field sits BETWEEN two members, because that is the
    /// shape whose author was probably not thinking of them as a pair; see
    /// [`crate::keys::group_apart_lint_enabled`] for why adjacency is the signal and why
    /// this can only ever be advice.
    ///
    /// `field_at` pairs each DECLARED field's name with its position. Resolved by NAME, not
    /// by index: a struct-enum variant carries an implicit `enum` discriminator field that the
    /// source never wrote, so its attribute indices and its written fields do not line up.
    /// The line points at the member that JOINED — the later one, which is the field the
    /// author most likely added without knowing what it would join.
    fn advise_group_apart(&mut self, d_nr: u32, field_at: &[(String, crate::lexer::Position)]) {
        // No ownership test here: `Diagnostics::reaches_author` is the one home for who a
        // lint is addressed to.  This site used to ask `source_is_owned`, which
        // is `source == MAIN_SOURCE` — the ENTRY file, not the project — so the lint was
        // silent in a package's own `loft test`, where the entry is `tests/*.loft` and the
        // struct under review is in `src/*.loft`.  That is the one run it exists for.
        if self.default || self.first_pass || !crate::keys::group_apart_lint_enabled() {
            return;
        }
        for (_, members) in self.collection_groups(d_nr) {
            let (Some(first), Some(last)) = (members.first(), members.last()) else {
                continue;
            };
            // Contiguous in declaration order — the idiom, and quiet.
            if last.a_nr - first.a_nr + 1 == members.len() {
                continue;
            }
            let Some((_, at)) = field_at.iter().find(|(nm, _)| *nm == last.name) else {
                continue;
            };
            let earlier = members[..members.len() - 1]
                .iter()
                .map(|m| format!("`{}`", m.name))
                .collect::<Vec<_>>()
                .join(", ");
            let is_are = if members.len() > 2 { "are" } else { "is" };
            diagnostic_at!(
                self.lexer,
                at,
                Level::Advice,
                code = "linked-group-apart",
                "`{}` shares one record set with {earlier}, which {is_are} declared further \
                 up — two collections over one element type in one struct are two routes to \
                 the same records, so filling either fills both",
                last.name
            );
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!(
                    "give `{}` its own element type so the two stay independent",
                    last.name
                ),
                condition: Some("they were meant to be separate collections".to_string()),
                edit: None,
                concept: "keyed collections",
                concept_ref: "@F7",
            });
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "declare them next to each other so the pairing reads as deliberate"
                    .to_string(),
                condition: Some("they were meant as two routes to one record set".to_string()),
                edit: None,
                concept: "keyed collections",
                concept_ref: "@F7",
            });
        }
    }

    /// The key that identifies a generic header's BOUND SET — the bound names as written,
    /// ordered and de-duplicated so `<T: A + B>` and `<T: B + A>` are one set.
    ///
    /// Deliberately the spellings and not the resolved `def_nr`s: an interface may still be
    /// a forward reference on the first pass, and the key has to answer the same on both.
    fn type_var_bounds_key(bounds: &[String]) -> String {
        let mut names: Vec<&str> = bounds.iter().map(String::as_str).collect();
        names.sort_unstable();
        names.dedup();
        names.join("+")
    }

    /// I7/I8.1: build the `t_<LEN><Holder>_<method>` stubs that let a body call a bound
    /// interface's methods on a value whose type is not concrete yet.
    ///
    /// `holder_name` names the type standing in for the concrete one — a generic's type
    /// variable (`<T: Printable>`), or an interface's associated type (`type Rows: Cursor`,
    /// named `Source.Rows`).  Both are the same thing seen from two places: a name with
    /// declared bounds and no definition yet, so a method call on it has to resolve against
    /// the bounds.  The body parser emits `Value::Call(stub, …)` at the stub, and
    /// `re_resolve_call` re-points it at the concrete implementation once the monomorph
    /// knows what the holder is.
    ///
    /// A stub stands in for the method it will be replaced by, so **its ABI must equal that
    /// method's ABI** — including the hidden parameters a `text` / heap return carries.
    /// The pair `(stub, interface method)` is recorded as it is built, because on the FIRST
    /// pass the interface method's return type can still be an unresolved forward
    /// reference: [`Parser::refresh_bound_method_stubs`] re-derives the signature between
    /// the passes, where every type IS resolved.
    pub(super) fn create_bound_method_stubs(&mut self, holder_nr: u32, bounds: &[u32]) {
        if holder_nr == u32::MAX || self.data.def_nr("Self") == u32::MAX {
            return;
        }
        let holder_name = self.data.def(holder_nr).name().to_string();
        let holder_name = holder_name.as_str();
        if holder_name.is_empty() {
            return;
        }
        // `@FR-G-Gen-Scope` — this is the ONE place that knows a definition is a bound HOLDER,
        // so it is where the durable flag is set.  Every method key for it then takes the stub
        // spelling, on both passes, whatever its structure looks like at the moment it is asked.
        self.data.mark_bound_holder(holder_nr);
        let expanded_bounds = self.data.expand_interface_bounds(bounds);
        for iface_nr in expanded_bounds {
            let children: Vec<u32> = self.data.children_of(iface_nr).collect();
            for child_nr in children {
                // Only a METHOD becomes a callable stub. An interface's children are its
                // method stubs AND its associated-type placeholders; without this the
                // placeholder `type Rows` minted a bogus `t_1D_Source.Rows` that native
                // emitted as a `todo!()`.
                let Some(method_suffix) = Self::interface_method_name(&self.data, child_nr) else {
                    continue;
                };
                // The stub is keyed per SIGNATURE, so the arity is part of the name.  Two
                // requirements of one name at different arities are two stubs, which is what
                // lets `Numeric` declare unary negation beside binary subtraction — both
                // desugar to `OpMin` (`@FR-G-Sat`: a bound is met per signature).
                let t_stub_name = crate::data::Data::bound_stub_name(
                    holder_name,
                    &method_suffix,
                    self.data.attributes(child_nr),
                );
                let existing_stub = self.data.def_nr(&t_stub_name);
                // Two arities of one NAMED method cannot both be reached, and this is the only
                // place that can say so.  An OPERATOR's arity is fixed by its syntax — `-a` is
                // one operand and `a - b` is two — so `call_op` asks for the exact stub and
                // both are usable.  A method call resolves
                // its RECEIVER before its arguments are parsed, so `x.sizer()` has no arity to
                // ask with; `find_fn` answers "ambiguous" and the caller can only report a
                // field it could not resolve.  Refusing at the DECLARATION names both arities
                // and the cure instead.
                if self.first_pass
                    && existing_stub == u32::MAX
                    && !crate::parser::is_op(&method_suffix)
                    && let Some(other) = (1..=crate::data::Data::MAX_BOUND_ARITY)
                        .filter(|a| *a != self.data.attributes(child_nr))
                        .find(|a| {
                            self.data.def_nr(&crate::data::Data::bound_stub_name(
                                holder_name,
                                &method_suffix,
                                *a,
                            )) != u32::MAX
                        })
                {
                    let spelling = crate::data::Data::type_var_spelling(holder_name);
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "the bounds on '{spelling}' require two different '{method_suffix}' — \
                         one taking {} parameter(s) and one taking {} — and a method call \
                         resolves its receiver before its arguments, so only one of them can \
                         be reached. Bound '{spelling}' by the interface that declares the one \
                         this body calls, and give the other its own generic",
                        other,
                        self.data.attributes(child_nr),
                    );
                }
                if existing_stub != u32::MAX {
                    // Sharing one stub is the NORM and now the only case that reaches here:
                    // two bounds declaring the same method the SAME way, or the same header
                    // seen again on the second pass, want the same stub.  A pair that
                    // disagreed on ARITY used to land here too and had to be refused, because
                    // one name could hold only one signature; the key carries the arity now,
                    // so they are two stubs and never meet.
                    //
                    // Two bounds agreeing on the arity and disagreeing on the parameter TYPES
                    // still share, and still silently take the first.  That was true before
                    // this change as well — the check it replaces compared arities only — so
                    // it is an unclosed gap and not a regression.
                    continue;
                }
                let t_stub_nr =
                    self.data
                        .add_def(&t_stub_name, self.lexer.pos(), DefType::Function);
                self.bound_method_stubs
                    .push((t_stub_nr, child_nr, holder_nr));
                // Durable, unlike the vec above, which `refresh_bound_method_stubs` takes
                // between the passes — leaving nothing for the conflict check to compare.
                self.stub_origin.insert(t_stub_nr, child_nr);
                self.set_bound_stub_signature(t_stub_nr, child_nr, holder_nr);
                // `@FR-Op-Iface` — the holder's stub stands for the member, mark included, so
                // a generic handing its own `U: Printable` to another meets `operator to_text`.
                self.data.definitions[t_stub_nr as usize].operator_form =
                    self.data.def(child_nr).operator_form();
            }
        }
    }

    /// Give a bound-method stub the signature of the interface method it stands in for,
    /// with `Self` replaced by the holder.  Split out of [`Self::create_bound_method_stubs`]
    /// so the between-passes refresh can re-derive it against resolved types.
    pub(crate) fn set_bound_stub_signature(
        &mut self,
        t_stub_nr: u32,
        child_nr: u32,
        holder_nr: u32,
    ) {
        let self_nr = self.data.def_nr("Self");
        if self_nr == u32::MAX {
            return;
        }
        let holder = crate::data::Type::Reference(holder_nr, crate::data::Deps::none());
        // `add_attribute` appends, so a re-derivation starts from an empty list.
        self.data.clear_attributes(t_stub_nr);
        let attrs_count = self.data.def(child_nr).attributes().len();
        for a_nr in 0..attrs_count {
            let a_name = self.data.attr_name(child_nr, a_nr);
            let a_type = self.data.attr_type(child_nr, a_nr);
            let a_const = self.data.def(child_nr).attributes()[a_nr].value_const;
            let a_val = self.data.def(child_nr).attributes()[a_nr].value.clone();
            let new_type = Self::substitute_type(a_type, self_nr, &holder);
            let stub_a = self
                .data
                .add_attribute(&mut self.lexer, t_stub_nr, &a_name, new_type);
            self.data.set_attr_value(t_stub_nr, stub_a, a_val);
            // C124 — the stub stands in for the interface method at a call through a bound, so
            // it carries that method's `const` (a `self: const Self` answered a plain `self`).
            self.data.definitions[t_stub_nr as usize].attributes[stub_a].value_const = a_const;
        }
        let child_ret_ref = self.data.def(child_nr).returned_ref;
        let child_ret_const = self.data.def(child_nr).returned_const;
        self.data.definitions[t_stub_nr as usize].returned_ref = child_ret_ref;
        self.data.definitions[t_stub_nr as usize].returned_const = child_ret_const;
        if child_ret_ref {
            self.data.definitions[t_stub_nr as usize].returned_ref_param = 0;
        }
        let ret_type = self.data.def(child_nr).returned().clone();
        let mut t_ret_type = Self::substitute_type(ret_type, self_nr, &holder);
        if child_ret_ref && attrs_count > 0 {
            t_ret_type = t_ret_type.rewrap_deps(&crate::data::Deps::attrs(vec![0]));
        }
        // `set_returned` asserts the slot is still unknown (it guards the signature-time
        // write), so a re-derivation writes the field directly.
        self.data.definitions[t_stub_nr as usize].returned = t_ret_type.clone();
        if !child_ret_ref && matches!(t_ret_type.base(), crate::data::Type::Text(_)) {
            let a = self.data.add_attribute(
                &mut self.lexer,
                t_stub_nr,
                "__work_1",
                crate::data::Type::RefVar(Box::new(crate::data::Type::Text(
                    crate::data::Deps::none(),
                ))),
            );
            self.data.definitions[t_stub_nr as usize].attributes[a].hidden = true;
            self.data.definitions[t_stub_nr as usize].attributes[a].name_made = true;
        }
        let buf_tp = t_ret_type.ret_promo_base().clone();
        if !child_ret_ref
            && matches!(
                buf_tp,
                crate::data::Type::Reference(_, _)
                    | crate::data::Type::Vector(_, _)
                    | crate::data::Type::Enum(_, true, _)
            )
        {
            let a = self
                .data
                .add_attribute(&mut self.lexer, t_stub_nr, "__retbuf", buf_tp.clone());
            self.data.definitions[t_stub_nr as usize].attributes[a].hidden = true;
            self.data.definitions[t_stub_nr as usize].attributes[a].name_made = true;
            // Mirror ref_return's finalisation on concrete
            // implementations ("returned = {__retbuf}"): the
            // stub RETURNS its retbuf, so the returned type's
            // deps must name the retbuf attribute.  The call
            // site then binds the result as a BORROW of the
            // caller-side buffer (one free at scope end).
            // Without it the bind was owned — the buffer's
            // store was freed twice-in-name and the second
            // local vector's store never freed (#482, one
            // main_vector leaked per call).
            let dep = crate::data::Deps::attrs(vec![a as u16]);
            let dep_ret = match buf_tp {
                crate::data::Type::Reference(d, _) => crate::data::Type::Reference(d, dep),
                crate::data::Type::Vector(e, _) => crate::data::Type::Vector(e, dep),
                crate::data::Type::Enum(d, m, _) => crate::data::Type::Enum(d, m, dep),
                other => other,
            };
            self.data.definitions[t_stub_nr as usize].returned = if t_ret_type.ret_promo_peels() {
                crate::data::Type::optional(dep_ret)
            } else {
                dep_ret
            };
        }
    }

    /// Parse an `interface` declaration and register it as `DefType::Interface`.
    ///
    /// Enforces @FR-G-Iface and @FR-G-Default: an interface declares method members taking
    /// `self: Self` (`fn` signatures with optional `{ … }` default bodies, plus signature-only
    /// `operator` members and `type` companions).
    ///
    /// Syntax: `interface Name { fn method(params) -> type [; | { body }] ... }`
    ///
    /// Signatures are parsed for syntactic correctness only, with param/return types
    /// resolved against the current scope.  Whether a type SATISFIES the interface is a
    /// separate question asked at the use site, never here — see
    /// `Parser::check_satisfaction` (@FR-G-Sat).
    #[expect(clippy::too_many_lines, reason = "inherited")]
    // @F26 — interfaces & bounded generics (<T: A + B>, operator interfaces)
    pub(crate) fn parse_interface(&mut self) -> bool {
        // `D-Scope` — the previous function's header does not reach this declaration.
        self.cur_type_vars.clear();
        self.refused_header_vars.clear();
        if !self.lexer.has_token("interface") {
            return false;
        }
        let Some(id) = self.lexer.has_identifier() else {
            diagnostic!(self.lexer, Level::Error, "Expect interface name");
            return true;
        };
        if !is_camel(&id) && !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Interface name '{}' must be CamelCase",
                id
            );
        }
        // Register or locate the interface definition.
        let mut d_nr = self.data.def_nr(&id);
        if d_nr == u32::MAX {
            if self.first_pass {
                d_nr = self.data.add_def(&id, self.lexer.pos(), DefType::Interface);
            }
        } else if self.first_pass {
            diagnostic!(self.lexer, Level::Error, "Cannot redefine interface '{id}'");
        }
        // I3: register 'Self' as a type placeholder for method signature parsing.
        // 'Self' resolves to its own definition (like a generic type variable) so
        // that parse_type_full succeeds.  I6 substitutes the concrete satisfying type.
        if self.first_pass && self.data.def_nr("Self") == u32::MAX {
            let self_nr = self.data.add_def("Self", self.lexer.pos(), DefType::Struct);
            self.data
                .set_returned(self_nr, Type::Reference(self_nr, crate::data::Deps::none()));
        }
        let context = self.context;
        if d_nr != u32::MAX {
            self.context = d_nr;
        }
        self.parse_interface_superbounds(d_nr, &id);
        if !self.lexer.token("{") {
            self.context = context;
            return true;
        }
        // Parse zero or more method/operator signatures.
        while !self.lexer.peek_token("}") {
            if self.lexer.peek().has == crate::lexer::LexItem::None {
                break;
            }
            // @PLN125 arc A — an ASSOCIATED TYPE declaration: the interface names a
            // COMPANION type rather than only a set of methods.
            //
            //   interface SqlDb {
            //     type Rows: SqlRows          // <- here
            //     fn select(self: Self, sql: text) -> Self.Rows
            //   }
            //
            // An associated type is a type variable owned by the INTERFACE. Inside a
            // generic it dispatches through its declared bounds exactly as `<T: I>`
            // does (the stubs built below), and at instantiation it binds to the one
            // concrete type the implementor's methods agree on
            // (`Parser::associated_bindings`), which must satisfy those bounds.
            //
            // `type` is a reserved token (the typedef keyword), so it arrives as
            // `Token`, not `Identifier` — `has_token`, like `parse_typedef`.
            if self.lexer.has_token("type") {
                let assoc_name = self.lexer.has_identifier();
                if assoc_name.is_none() && !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Expect an associated type name after 'type' in interface body"
                    );
                }
                // The name is a TYPE name and is enforced like every other one. It is
                // also load-bearing: it becomes the `t_<LEN><Interface>.<Name>_<method>`
                // stub whose LEN prefix `re_resolve_call` parses back to find the method,
                // and an underscore in it would split that name in the wrong place.
                if let Some(name) = &assoc_name
                    && !is_camel(name)
                    && !self.first_pass
                {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Associated type '{name}' must be CamelCase"
                    );
                }
                // `: Bound [+ Bound]*` — the same shape a bounded generic uses.
                let mut bounds: Vec<String> = Vec::new();
                if self.lexer.has_token(":") {
                    loop {
                        match self.lexer.has_identifier() {
                            Some(b) => bounds.push(b),
                            None => {
                                if !self.first_pass {
                                    diagnostic!(
                                        self.lexer,
                                        Level::Error,
                                        "Expect an interface name after ':' in an associated \
                                         type bound"
                                    );
                                }
                            }
                        }
                        if !self.lexer.has_token("+") {
                            break;
                        }
                    }
                }
                // RECORD the declaration, so `Self.X` in a signature below has something to
                // resolve against, and so the monomorph has something to bind.
                //
                // Held as a CHILD definition rather than a new `Definition` field, because
                // that is what an interface's methods already are: `children_of` enumerates
                // them, and it needs no IR-store schema change to survive a cached parse.
                // `check_satisfaction` walks the same children looking for METHODS, and
                // tells them apart by `DefType` — a method stub is a `Function`, this is a
                // `Struct`.
                //
                // Named `<Interface>.<Name>`, which is both interface-scoped (two
                // interfaces may declare the same associated type) and what the author
                // wrote, so a diagnostic naming this type reads back as source.  A `.`
                // cannot occur in a user identifier, so the name cannot collide with one.
                //
                // Its `returned` points at ITSELF, exactly as `Self` does — that is what
                // makes it usable as a type before any concrete type is known.
                if let Some(name) = assoc_name
                    && d_nr != u32::MAX
                {
                    let assoc_def = format!("{}.{name}", self.data.def(d_nr).name());
                    let mut a_nr = self.data.def_nr(&assoc_def);
                    if a_nr == u32::MAX && self.first_pass {
                        a_nr = self
                            .data
                            .add_def(&assoc_def, self.lexer.pos(), DefType::Struct);
                        self.data
                            .set_returned(a_nr, Type::Reference(a_nr, crate::data::Deps::none()));
                        self.data.set_parent(a_nr, d_nr);
                    }
                    if a_nr != u32::MAX {
                        if self.first_pass && !bounds.is_empty() {
                            self.assoc_bound_names.insert(a_nr, bounds.clone());
                        }
                        // The declared bounds ride on the placeholder's own `bounds`, the
                        // same list a bounded generic carries, so `check_satisfaction` takes
                        // them without a second representation.
                        //
                        // Re-resolved on BOTH passes, and REPLACED rather than appended: an
                        // interface named here may itself be declared further down the file,
                        // and the first pass then resolves nothing.  A bound that silently
                        // stayed empty would be worse than no bound at all — it reads as a
                        // promise in the source while letting every companion through.
                        let mut resolved: Vec<u32> = Vec::new();
                        for b in &bounds {
                            let b_nr = self.data.def_nr(b);
                            if b_nr == u32::MAX {
                                if !self.first_pass {
                                    diagnostic!(
                                        self.lexer,
                                        Level::Error,
                                        "'{b}' is not a known interface"
                                    );
                                }
                            } else if !matches!(self.data.def_type(b_nr), DefType::Interface) {
                                if !self.first_pass {
                                    diagnostic!(
                                        self.lexer,
                                        Level::Error,
                                        "'{b}' is not an interface — an associated type's \
                                         bounds must be interface names"
                                    );
                                }
                            } else {
                                resolved.push(b_nr);
                            }
                        }
                        self.data.definitions[a_nr as usize]
                            .bounds
                            .clone_from(&resolved);
                        // The bound is what lets a generic CALL those methods on a value of
                        // the associated type, so it needs the same dispatch stubs a bounded
                        // type variable gets.  This is the whole of "an associated type is a
                        // type variable owned by the interface".
                        let assoc_nr = self.data.def_nr(&assoc_def);
                        self.create_bound_method_stubs(assoc_nr, &resolved);
                    }
                }
                self.lexer.has_token(";");
                continue;
            }
            // `@FR-Op-Iface` (@PLN182) — a member written `operator` is met only by an
            // `operator` definition of the type.
            let mut member_is_operator = false;
            let mut member_is_op_syntax = false;
            // I3.1: `op <token> (params) -> type` desugars to an `OpCamelCase` method stub.
            let method_name = if self.lexer.has_keyword("op") {
                member_is_op_syntax = true;
                if let crate::lexer::LexItem::Token(tok) = self.lexer.peek().has.clone() {
                    self.lexer.cont();
                    // @PLN125 arc C — subscripting is spelled `op [] (self: Self, i: τ)`.
                    // The lexer has no `[]` token (the two brackets are separate, as they
                    // must be for `v[i]`), so the pair is recognised here, where an `op`
                    // has just been read and a `[` can be nothing else.
                    if tok == "[" {
                        self.lexer.token("]");
                        // C132 (@PLN182 Q10) — `[…]` belongs to the built-in collections and no
                        // type defines it, so no type could meet the member.
                        if !self.first_pass {
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                "an interface cannot require `[…]`: it belongs to the built-in \
                                 collections, and no type defines it — require a method that \
                                 reads an element (`fn at(self: Self, i: integer) -> τ`)"
                            );
                        }
                        "OpIndex".to_string()
                    } else {
                        // C132, Q13 (@PLN182) — a member is spelled as the definition that
                        // meets it: `op ⊕` is refused, naming the `operator` member to write.
                        if !self.first_pass && !self.default {
                            let cure = match tok {
                                "<" | "<=" | ">" | ">=" => {
                                    "`operator compare(self: Self, other: Self) -> Ordering`"
                                }
                                "+" => "`operator plus(self: Self, other: Self) -> Self`",
                                "-" => {
                                    "`operator minus(self: Self, other: Self) -> Self`, or \
                                     `operator negate(self: Self) -> Self` for the unary `-`"
                                }
                                "*" => "`operator times(self: Self, other: Self) -> Self`",
                                "/" => "`operator divided_by(self: Self, other: Self) -> Self`",
                                "%" => "`operator remainder(self: Self, other: Self) -> Self`",
                                "==" | "!=" => {
                                    "nothing: `==` is structural for every type, and every type \
                                     meets `Equatable`"
                                }
                                _ => "a method a type can define; this operator is reserved",
                            };
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                "an interface names the definition that meets it: `op {tok}` \
                                 is spelled {cure}"
                            );
                        }
                        format!("Op{}", rename(tok))
                    }
                } else {
                    if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Expected operator symbol after 'op' in interface body"
                        );
                    }
                    self.lexer.cont();
                    continue;
                }
            } else {
                if self.lexer.has_token("operator") {
                    member_is_operator = true;
                } else if !self.lexer.has_token("fn") {
                    if !self.first_pass {
                        diagnostic!(self.lexer, Level::Error, "Expected 'fn' in interface body");
                    }
                    self.lexer.cont();
                    continue;
                }
                let Some(name) = self.lexer.has_identifier().map(|n| {
                    if member_is_operator {
                        crate::data::Data::op_key(&n)
                    } else {
                        n
                    }
                }) else {
                    if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Expected method name in interface"
                        );
                    }
                    break;
                };
                name
            };
            let mut args = Vec::new();
            if self.lexer.token("(") {
                self.parse_arguments(&method_name, &mut args);
                self.lexer.token(")");
            }
            let (return_tp, ret_ref, ret_const, ret_not_null) = if self.lexer.has_token("->") {
                let (tp, rr, rc, rnn) = self.parse_def_return_type(d_nr);
                (Some(tp), rr, rc, rnn)
            } else {
                (None, false, false, false)
            };
            // I6/I9-stub: register method stubs as children of the interface.
            // Use interface-scoped names (`__iface_{d_nr}_{method}`) to avoid
            // collision when multiple interfaces declare the same operator.
            // `children_of(d_nr)` enumerates them for satisfaction checking;
            // T-stub creation strips the prefix to extract the method name.
            if self.first_pass && d_nr != u32::MAX {
                // The arity is part of the name for the same reason it keys a BOUND stub:
                // `(G-Iface)` calls an interface a set of SIGNATURES, and a name is not one.
                // Without it a second `op -` — binary subtraction beside unary negation, both
                // spelled `OpMin` — collided with the first and the `def_nr` guard below
                // silently dropped it, so the interface never carried two requirements and no
                // bound could offer `a - b`.
                let stub_name = format!("__iface_{d_nr}#{}_{method_name}", args.len());
                if self.data.def_nr(&stub_name) == u32::MAX {
                    let stub_nr =
                        self.data
                            .add_def(&stub_name, self.lexer.pos(), DefType::Function);
                    for a in &args {
                        let a_nr = self.data.add_attribute(
                            &mut self.lexer,
                            stub_nr,
                            &a.name,
                            a.typedef.clone(),
                        );
                        self.data.set_attr_value(stub_nr, a_nr, a.default.clone());
                        // C124 — the interface method's `const` is part of the signature a
                        // call through a bound is judged by.
                        self.data.definitions[stub_nr as usize].attributes[a_nr].value_const =
                            a.constant;
                    }
                    self.data.set_parent(stub_nr, d_nr);
                    self.data.definitions[stub_nr as usize].operator_form = member_is_operator;
                    self.data.definitions[stub_nr as usize].returned_ref = ret_ref;
                    self.data.definitions[stub_nr as usize].returned_const = ret_const;
                    if ret_ref && !args.is_empty() {
                        self.data.definitions[stub_nr as usize].returned_ref_param = 0;
                    }
                    // loft#734 — a method with NO `->` returns Void, and the stub
                    // has to say so. Leaving it unset kept the definition's
                    // default `Unknown`, which the native generator renders as
                    // `??` — `fn __iface_N_shut(…) -> ?? {`, invalid Rust, so any
                    // interface with a `close`/`shut`/`flush` method could not be
                    // compiled at all. `--interpret` never asked for the type and
                    // ran correctly, which is what kept it hidden.
                    self.data
                        .set_returned(stub_nr, return_tp.clone().unwrap_or(Type::Void));
                }
                // `@FR-Op-Bound` — an `operator` member stands for its SYMBOL too: `operator
                // compare` brings `OpLt(self: Self, other: Self) -> boolean`, `operator plus`
                // brings `OpAdd`, and so on.  A generic body's `a < b` reaches the symbolic stub
                // exactly as it did before, so the four order forms keep deriving from it, a
                // built-in type keeps its native operator in the monomorph, and a program's type
                // reaches its `operator` method there (`substitute_type_in_value`).
                if member_is_operator
                    && let Some((symbolic, boolean)) =
                        Self::symbolic_member(&method_name, args.len())
                {
                    let alias = format!("__iface_{d_nr}#{}_{symbolic}", args.len());
                    if self.data.def_nr(&alias) == u32::MAX {
                        let alias_nr =
                            self.data
                                .add_def(&alias, self.lexer.pos(), DefType::Function);
                        for a in &args {
                            self.data.add_attribute(
                                &mut self.lexer,
                                alias_nr,
                                &a.name,
                                a.typedef.clone(),
                            );
                        }
                        self.data.set_parent(alias_nr, d_nr);
                        let answers = if boolean {
                            Type::Boolean
                        } else {
                            return_tp.clone().unwrap_or(Type::Void)
                        };
                        self.data.set_returned(alias_nr, answers);
                    }
                }
            }
            // I5 (phase 1): factory methods (Self in return without self: Self first param)
            // are not yet supported.  Emit a clear diagnostic rather than silently producing
            // wrong code when I6 lands.
            if !self.first_pass {
                let self_nr = self.data.def_nr("Self");
                if self_nr != u32::MAX
                    && let Some(Type::Reference(ret_nr, _)) = &return_tp
                    && *ret_nr == self_nr
                {
                    let has_self_param = args.first().is_some_and(|a| {
                        a.name == "self"
                            && matches!(&a.typedef, Type::Reference(nr, _) if *nr == self_nr)
                    });
                    if !has_self_param {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "'{}' returns Self without a 'self: Self' first parameter, and that parameter is what names the type Self stands for — take the starting value as a parameter instead (`fn f<T: I>(…, start: T) -> T`)",
                            method_name
                        );
                    }
                }
            }
            // `@FR-G-Default` — optional `{ … }` default body on `fn` members; refused on
            // `operator` / `op` members (`@C132`, `@C134`).
            if self.lexer.peek_token("{") {
                if member_is_operator || member_is_op_syntax {
                    if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "an 'operator' member in an interface cannot have a default body — \
                             operators belong to the type that declares them; put the default on \
                             a 'fn' method instead"
                        );
                    }
                    self.skip_brace_block();
                } else if d_nr != u32::MAX {
                    self.parse_interface_default_body(
                        d_nr,
                        &id,
                        &method_name,
                        &args,
                        return_tp.clone(),
                        (ret_ref, ret_const, ret_not_null),
                    );
                } else {
                    self.skip_brace_block();
                }
            } else {
                self.pending_param_locks.clear();
                self.pending_param_facts.clear();
                self.pending_param_positions.clear();
            }
            self.lexer.has_token(";");
        }
        self.lexer.token("}");
        self.lexer.has_token(";");
        // @C134 (owner) — `Equatable` declares nothing: `==` is structural for every type, so
        // every type meets it.  A generic body's `a == b` still reaches the `OpEq` member the
        // monomorph lowers to that structural comparison, so the stdlib's `Equatable` carries
        // it as the compiler's own, never written.
        if self.default && self.first_pass && id == "Equatable" && d_nr != u32::MAX {
            let self_nr = self.data.def_nr("Self");
            let stub = format!("__iface_{d_nr}#2_OpEq");
            if self_nr != u32::MAX && self.data.def_nr(&stub) == u32::MAX {
                let stub_nr = self
                    .data
                    .add_def(&stub, self.lexer.pos(), DefType::Function);
                let me = Type::Reference(self_nr, crate::data::Deps::none());
                self.data
                    .add_attribute(&mut self.lexer, stub_nr, "self", me.clone());
                self.data
                    .add_attribute(&mut self.lexer, stub_nr, "other", me);
                self.data.set_parent(stub_nr, d_nr);
                self.data.set_returned(stub_nr, Type::Boolean);
            }
        }
        self.context = context;
        true
    }

    fn parse_interface_superbounds(&mut self, d_nr: u32, id: &str) {
        if !self.lexer.has_token(":") {
            return;
        }
        let mut super_names: Vec<(String, crate::lexer::Position)> = Vec::new();
        loop {
            let at = *self.lexer.peek_pos();
            match self.lexer.has_identifier() {
                Some(b) => super_names.push((b, at)),
                None => {
                    if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Expect an interface name after ':' in interface header"
                        );
                    }
                }
            }
            if !self.lexer.has_token("+") {
                break;
            }
        }
        if d_nr == u32::MAX {
            return;
        }
        if self.first_pass {
            self.iface_super_names.insert(d_nr, super_names.clone());
        }
        let mut resolved = Vec::new();
        for (b, at) in &super_names {
            let b_nr = self.data.def_nr(b);
            if b_nr == u32::MAX {
                if !self.first_pass {
                    crate::diagnostic_at!(
                        self.lexer,
                        at,
                        Level::Error,
                        "'{b}' is not a known interface"
                    );
                }
            } else if !matches!(self.data.def_type(b_nr), DefType::Interface) {
                if !self.first_pass {
                    crate::diagnostic_at!(
                        self.lexer,
                        at,
                        Level::Error,
                        "'{b}' is not an interface — superbounds must be interface names"
                    );
                }
            } else if b_nr == d_nr || self.data.interface_extends(b_nr, d_nr) {
                if !self.first_pass {
                    crate::diagnostic_at!(
                        self.lexer,
                        at,
                        Level::Error,
                        "interface '{id}' cannot extend '{b}': superinterface cycle"
                    );
                }
            } else if !resolved.contains(&b_nr) {
                resolved.push(b_nr);
            }
        }
        self.data.definitions[d_nr as usize].bounds = resolved;
    }

    /// `@FR-F-Return` (`@C80`) — warn when a braced function with a non-`void`, non-`iterator<T>`
    /// return type has an empty `{ }` body so accidental silent default returns (`0`, `0.0`, `""`)
    /// surface under `--deny-warnings` while keeping `@C80`'s runtime default semantics.
    fn warn_empty_body_return(&mut self, def_nr: u32, body_had_errors: bool) {
        if self.default || body_had_errors || def_nr == u32::MAX {
            return;
        }
        let def = &self.data.definitions[def_nr as usize];
        let def_body = &self.data.bodies[def_nr as usize];
        if def.returned_ref
            || !matches!(def_body.code(), Value::Block(bl) if bl.operators.is_empty())
        {
            return;
        }
        let ret = def.returned().clone();
        if matches!(
            ret.base(),
            Type::Void | Type::Never | Type::Unknown(_) | Type::Iterator(..)
        ) {
            return;
        }
        let pos = *def.position();
        let raw_name = def.name();
        let shown_fn = crate::data::Data::parse_iface_default_fn(raw_name)
            .map(|(_, _, m)| m)
            .or_else(|| crate::data::Data::split_key(raw_name).map(|k| k.rest))
            .or_else(|| raw_name.strip_prefix("n_"))
            .unwrap_or(raw_name)
            .to_string();
        let ret_name = ret.source_name(&self.data);
        let cure = self.empty_body_default_cure(&ret);
        crate::diagnostic_at!(
            self.lexer,
            &pos,
            Level::Warning,
            code = "empty-body-return",
            "empty body on `{shown_fn}` implicitly returns the default `{ret_name}`"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("return `{shown_fn}`'s `{ret_name}` result"),
            condition: Some("the function is meant to compute a result".to_string()),
            edit: None,
            concept: "functions",
            concept_ref: "@F16",
        });
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("write {cure} as the body"),
            condition: Some("answering the type's default is intended".to_string()),
            edit: None,
            concept: "functions",
            concept_ref: "@F16",
        });
    }

    fn empty_body_default_cure(&self, ret: &Type) -> String {
        if ret.link_nullable() || matches!(ret, Type::Optional(_)) {
            return "`{ null }`".to_string();
        }
        match ret.base() {
            Type::Float | Type::Single => "`{ 0.0 }`".to_string(),
            Type::Integer(_) => "`{ 0 }`".to_string(),
            Type::Boolean => "`{ false }`".to_string(),
            Type::Text(_) => "`{ \"\" }`".to_string(),
            Type::Vector(_, _)
            | Type::Sorted(_, _, _)
            | Type::Hash(_, _, _)
            | Type::Index(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _) => "`{ [] }`".to_string(),
            Type::Reference(d, _)
                if self.data.def_type(*d) == DefType::Struct
                    && !self.data.is_type_var_placeholder(*d)
                    && !self.data.is_tuple_def(*d) =>
            {
                format!("`{{ {} {{}} }}`", self.data.def(*d).name())
            }
            _ => "an explicit return value".to_string(),
        }
    }

    fn skip_brace_block(&mut self) {
        self.pending_param_locks.clear();
        self.pending_param_facts.clear();
        self.pending_param_positions.clear();
        if !self.lexer.has_token("{") {
            return;
        }
        let mut depth = 1usize;
        while depth > 0 {
            if self.lexer.peek().has == crate::lexer::LexItem::None {
                break;
            }
            if self.lexer.has_token("{") {
                depth += 1;
            } else if self.lexer.has_token("}") {
                depth -= 1;
            } else {
                self.lexer.cont();
            }
        }
    }

    /// `@FR-F-ParamTuple`, `@FR-F-ParamValue` (@C198), `@FR-F-ParamScalar` — every by-value
    /// parameter of a body is its own value, whichever body it is: a named function, a lambda
    /// or an interface's default.  The one home for the two steps that make it so.
    ///
    /// On PASS 1 a tuple parameter with a heap member, and a plain value-struct parameter
    /// (`self` included), takes an owned shadow `__tp_<name>` before the body is read, so both
    /// passes parse the body against the same local and agree on the signature its returns
    /// imply; a parameter declared below as a stub gets it between the passes
    /// (`promote_forward_value_params`).  `LOFT_NO_TUPLE_PARAM_COPY=1` leaves the parameter
    /// the caller's.  On PASS 2 every shadow pass 1 made — these, and a written text's
    /// (`@FR-F-ParamScalar`) — is bound to the parameter's name again; a tuple shadow takes
    /// the whole-tuple bind's copy as its seed and that copy's type, as a user's `u = t`
    /// would, so its members name the frame-local backings that own them.  The shadow is
    /// seeded at entry (`promoted_arg_seed`), so it is defined from the first statement on.
    pub(crate) fn shadow_by_value_params(&mut self) {
        if self.first_pass
            && !crate::env_once!(std::env::var_os("LOFT_NO_TUPLE_PARAM_COPY").is_some())
        {
            for v in 0..self.vars.count() {
                if self.vars.is_argument(v)
                    && !self.vars.label(v).starts_with("__")
                    && !matches!(self.vars.tp(v), Type::RefVar(_))
                    && !self.hook_self(v)
                    && (Self::tuple_carries_heap(self.vars.tp(v))
                        || self.is_value_param(self.vars.tp(v)))
                {
                    let name = self.vars.name(v).to_string();
                    let tp = self.vars.tp(v).clone();
                    let shadow = self.vars.add_variable(
                        VarName::made(&format!("__tp_{name}")),
                        &tp,
                        &mut self.lexer,
                    );
                    self.vars.set_promoted_from(shadow, v);
                    if self.vars.is_value_const(v) {
                        self.vars.set_value_const(shadow);
                    }
                    if self.vars.is_const_binding(v) {
                        self.vars.set_const_binding(shadow);
                    }
                    self.vars.remap_name(
                        crate::variables::VarName::new(&name, self.vars.name_kind(v)),
                        shadow,
                    );
                    self.vars.defined(shadow);
                }
            }
        }
        if !self.first_pass {
            self.tuple_param_seeds.clear();
            for (shadow, original) in self.vars.promoted_text_args() {
                let orig_name = self.vars.name(original).to_string();
                self.vars.remap_name(
                    crate::variables::VarName::new(&orig_name, self.vars.name_kind(original)),
                    shadow,
                );
                if let Type::Tuple(elems) = self.vars.tp(original).base().clone()
                    && Self::tuple_carries_heap(self.vars.tp(original))
                {
                    let (seed, owned) = self.tuple_whole_bind_copy(original, &elems);
                    self.vars.set_type(shadow, owned);
                    self.tuple_param_seeds.push((shadow, seed));
                }
                self.vars.defined(shadow);
                // The parameter is read by the seed: no unused warning.
                self.vars.mark_used(original);
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "mirrors parse_function's two-pass body pipeline"
    )]
    /// `@FR-G-Default` — lower `fn m(self: Self, p̄) -> R { body }` inside `interface I` to the
    /// synthesised `DefType::Generic` template `n___iface_dflt_<LEN><I>_<arity>_<m>` over a
    /// bounded `Self` type-variable placeholder (`Self#N: I`).
    fn parse_interface_default_body(
        &mut self,
        iface_nr: u32,
        iface_name: &str,
        method_name: &str,
        args: &[Argument],
        return_tp: Option<Type>,
        (returned_ref, returned_const, returned_not_null): (bool, bool, bool),
    ) {
        let header_var = HeaderVar {
            name: "Self".to_string(),
            bounds: vec![iface_name.to_string()],
            at: *self.lexer.pos(),
        };
        let holder = self.bind_header_var(&header_var);
        if holder == u32::MAX {
            self.skip_brace_block();
            return;
        }
        self.data.definitions[holder as usize].bounds = vec![iface_nr];
        self.create_bound_method_stubs(holder, &[iface_nr]);
        let self_nr = self.data.def_nr("Self");
        let holder_tp = Type::Reference(holder, crate::data::Deps::none());
        let sub_args: Vec<Argument> = args
            .iter()
            .map(|a| Argument {
                name: a.name.clone(),
                typedef: if self_nr == u32::MAX {
                    a.typedef.clone()
                } else {
                    Self::substitute_type(a.typedef.clone(), self_nr, &holder_tp)
                },
                default: a.default.clone(),
                constant: a.constant,
                ref_pos: a.ref_pos,
                const_pos: a.const_pos,
                name_made: a.name_made,
            })
            .collect();
        let raw_ret = return_tp.unwrap_or(Type::Void);
        let mut result = if self_nr == u32::MAX {
            raw_ret
        } else {
            Self::substitute_type(raw_ret, self_nr, &holder_tp)
        };
        let key = crate::data::Data::iface_default_fn_name(iface_name, sub_args.len(), method_name);
        let tmpl_nr = if self.first_pass {
            let d = self
                .data
                .add_made_def(&key, self.lexer.pos(), DefType::Generic);
            self.data.definitions[d as usize].bounds = vec![iface_nr];
            for a in &sub_args {
                let a_nr = self
                    .data
                    .add_attribute(&mut self.lexer, d, &a.name, a.typedef.clone());
                self.data.set_attr_value(d, a_nr, a.default.clone());
                self.data.definitions[d as usize].attributes[a_nr].value_const = a.constant;
            }
            for (idx, token) in std::mem::take(&mut self.pending_param_locks) {
                self.param_locks.insert((d, idx as u32), token);
            }
            let attrs = &mut self.data.definitions[d as usize].attributes;
            for (a, fact) in attrs.iter_mut().zip(self.pending_param_facts.drain(..)) {
                a.fact = fact;
            }
            self.pending_param_facts.clear();
            d
        } else {
            let made = crate::data::made_key(&key, true);
            let d = match self.data.source_nr(self.data.source, &made) {
                u32::MAX => self.data.any_source_nr(&made),
                found => found,
            };
            if d != u32::MAX {
                for (idx, pos, len) in std::mem::take(&mut self.pending_param_positions) {
                    self.record_decl(
                        &pos,
                        len,
                        crate::resolution::Resolution::Local {
                            fn_def: d,
                            var_nr: idx,
                        },
                    );
                }
            }
            d
        };
        if tmpl_nr == u32::MAX {
            self.skip_brace_block();
            return;
        }
        let saved_context = self.context;
        let saved_vars = std::mem::replace(
            &mut self.vars,
            Function::new(method_name, self.lexer.pos().file.as_str()),
        );
        let saved_type_vars =
            std::mem::replace(&mut self.cur_type_vars, vec![("Self".to_string(), holder)]);
        let saved_fn_has_body = self.fn_has_body;
        self.context = tmpl_nr;
        self.fn_has_body = true;
        self.parse_depth = 0;
        self.depth_overflowed = false;
        self.depth_trip_mark = None;

        let needs_tuple_rewrite = matches!(result.base(), crate::data::Type::Tuple(elems)
            if elems.iter().any(crate::data::has_lifetime_concern));
        let generic_return_promotable = !self.return_shape_depends_on_type_var(&result);
        if generic_return_promotable && needs_tuple_rewrite {
            result = self.boxed_tuple_return(result);
        }
        let returned_fact = std::mem::take(&mut self.type_fact);
        self.vars
            .append(&mut self.data.bodies[tmpl_nr as usize].variables);
        if !self.first_pass {
            self.vars.strip_carried_deps();
        }
        if self.first_pass {
            self.data.set_returned(tmpl_nr, result);
            self.data.definitions[tmpl_nr as usize].returned_not_null = returned_not_null;
            self.data.definitions[tmpl_nr as usize].returned_fact = returned_fact;
            self.data.definitions[tmpl_nr as usize].returned_const = returned_const;
            self.data.definitions[tmpl_nr as usize].returned_ref = returned_ref;
        } else if self
            .data
            .names_unresolved(self.data.def(tmpl_nr).returned())
            && !self.data.names_unresolved(&result)
        {
            self.data.set_returned(tmpl_nr, result);
        }
        for (a_nr, a) in sub_args.iter().enumerate() {
            if self.first_pass {
                let v_nr = self.create_var(a.var_name(), &a.typedef);
                if v_nr != u16::MAX {
                    self.vars.become_argument(v_nr);
                    self.var_usages(v_nr, false);
                    if a.constant {
                        self.vars.set_value_const(v_nr);
                    }
                }
            } else {
                let ctx = tmpl_nr as usize;
                if a_nr < self.data.definitions[ctx].attributes.len()
                    && self
                        .data
                        .names_unresolved(&self.data.definitions[ctx].attributes[a_nr].typedef)
                    && !self.data.names_unresolved(&a.typedef)
                {
                    self.data.definitions[ctx].attributes[a_nr].typedef = a.typedef.clone();
                    self.vars.set_type(a_nr as u16, a.typedef.clone());
                }
                self.change_var_type(a_nr as u16, &a.typedef);
                if a.constant {
                    self.vars.set_value_const(a_nr as u16);
                }
            }
        }
        self.seed_abstract_params();
        if self.first_pass
            && generic_return_promotable
            && self.data.def(tmpl_nr).rust().is_empty()
            && !self.data.def(tmpl_nr).returned_ref
            && self.data.def(tmpl_nr).returned().takes_ret_buffer()
        {
            let ret = self.data.def(tmpl_nr).returned().ret_promo_base().clone();
            let a = self
                .data
                .add_attribute(&mut self.lexer, tmpl_nr, "__retbuf", ret.clone());
            self.data.definitions[tmpl_nr as usize].attributes[a].hidden = true;
            self.data.definitions[tmpl_nr as usize].attributes[a].name_made = true;
            let v = self.create_var(VarName::made("__retbuf"), &ret);
            if v != u16::MAX {
                self.vars.become_argument(v);
                self.var_usages(v, false);
                self.vars.mark_used(v);
            }
        }
        self.shadow_by_value_params();
        if !self.first_pass {
            self.flip_scalars_to_box_types();
        }
        self.vars.mark_declared_parameters(&self.data, tmpl_nr);
        let errors_before_body = self.lexer.diagnostics().error_count();
        self.parse_code();
        self.refuse_too_many_variables();
        if let Some(mark) = self.depth_trip_mark.take() {
            self.lexer.rewind_diagnostics(mark);
        }
        self.literal_body_constant();
        self.refuse_unmarked_foreign_return();
        self.warn_exposed_writes();
        if self.first_pass {
            self.finalize_capture_storage(tmpl_nr);
            self.add_capture_owner_slots(tmpl_nr);
            self.box_nested_capture_attrs(tmpl_nr);
            self.reject_shared_mutable_scalar_captures(tmpl_nr);
        }
        self.last_closure_work_var = u16::MAX;
        if !self.first_pass {
            let body_had_errors = self.lexer.diagnostics().error_count() > errors_before_body;
            self.check_ref_mutations(&sub_args, body_had_errors);
            self.warn_empty_body_return(tmpl_nr, body_had_errors);
            let is_stub = {
                let def = &self.data.definitions[tmpl_nr as usize];
                let def_body = &self.data.bodies[tmpl_nr as usize];
                let body_empty =
                    matches!(def_body.code(), Value::Block(bl) if bl.operators.is_empty());
                let first_is_self = def.attributes().first().is_some_and(|a| a.name == "self");
                body_empty && first_is_self
            };
            let warn_pos = self.lexer.at();
            let ctx = tmpl_nr as usize;
            if !is_stub {
                if self.lexer.diagnostics().error_count() == 0 {
                    self.vars.refuse_untyped_members(
                        &mut self.lexer,
                        &self.data,
                        &self.data.bodies[ctx].code,
                    );
                }
                self.vars.test_used(
                    &mut self.lexer,
                    &self.data,
                    &self.data.bodies[ctx].code,
                    tmpl_nr,
                );
            }
            self.vars
                .warn_upper_case_locals(&mut self.lexer, &self.data.bodies[ctx].code);
            self.warn_undefended_fault_sites();
            self.warn_redundant_amp();
            self.infer_function_null_safe();
            self.lexer.to(warn_pos);
        }
        self.data.op_code(tmpl_nr);
        self.data.bodies[tmpl_nr as usize]
            .variables
            .append(&mut self.vars);
        self.vars = saved_vars;
        self.cur_type_vars = saved_type_vars;
        self.fn_has_body = saved_fn_has_body;
        self.context = saved_context;
    }

    /// The symbolic member an `operator` interface member stands for, and whether that member
    /// answers `boolean` (the order and equality forms) rather than the form's own result.
    fn symbolic_member(form: &str, arity: usize) -> Option<(&'static str, bool)> {
        match (form.trim_start_matches('#'), arity) {
            ("compare", 2) => Some(("OpLt", true)),
            ("plus", 2) => Some(("OpAdd", false)),
            ("minus", 2) => Some(("OpMin", false)),
            ("times", 2) => Some(("OpMul", false)),
            ("divided_by", 2) => Some(("OpDiv", false)),
            ("remainder", 2) => Some(("OpRem", false)),
            ("negate", 1) => Some(("OpMin", false)),
            _ => None,
        }
    }

    /// `parse_field`, noting in `fills` what fills the field and the fields its expression reads
    /// through `$`.
    fn parse_ordered_field(
        &mut self,
        d_nr: u32,
        a_name: &String,
        at: Position,
        fills: &mut FieldFills,
    ) {
        self.init_field_deps.clear();
        self.init_dollar_uses = 0;
        self.init_dollar_field_reads = 0;
        self.parse_field(d_nr, a_name);
        self.default_reads_later = false;
        let fill = self.field_fill(d_nr, a_name, at);
        fills.fills.push(fill);
    }

    /// What fills the field just read, and what that reads.
    fn field_fill(&self, d_nr: u32, a_name: &str, at: Position) -> FieldFill {
        let a = self.data.attr(d_nr, a_name);
        let fill = if a == usize::MAX {
            Fill::Written
        } else {
            let attr = &self.data.def(d_nr).attributes()[a];
            if attr.constant {
                Fill::Computed
            } else if attr.init || attr.value != Value::Null {
                Fill::Default
            } else {
                Fill::Written
            }
        };
        FieldFill {
            name: a_name.to_string(),
            at,
            fill,
            reads: self.init_field_deps.clone(),
            whole: self.init_dollar_uses > self.init_dollar_field_reads,
        }
    }

    /// Every field of the declaration is read: read the defaults that waited for a later one
    /// ([`LateDefault`]).  Both passes do so, in the order the first found them.
    fn read_late_defaults(&mut self, d_nr: u32, fills: &mut FieldFills) {
        let waiting = std::mem::take(&mut self.late_defaults);
        if waiting.is_empty() {
            return;
        }
        let end = self.lexer.link();
        self.reading_late_defaults = true;
        for late in waiting {
            self.lexer.revert(late.value);
            self.init_field_deps.clear();
            self.init_dollar_uses = 0;
            self.init_dollar_field_reads = 0;
            let around = std::mem::replace(&mut self.field_table, FieldTable::Pending);
            let mut a_type = late.a_type;
            let mut value = Value::Null;
            self.read_stored_default(d_nr, &late.field, &mut a_type, &mut value);
            if let FieldTable::Built(outer) = std::mem::replace(&mut self.field_table, around) {
                self.vars = *outer;
            }
            let a = self.data.attr(d_nr, &late.field);
            if a != usize::MAX && value != Value::Null {
                self.data.set_attr_value(d_nr, a, value);
            }
            if let Some(f) = fills.fills.iter_mut().find(|f| f.name == late.field) {
                *f = self.field_fill(d_nr, &late.field, f.at);
            }
        }
        self.reading_late_defaults = false;
        self.default_reads_later = false;
        self.lexer.revert(end);
    }

    /// The default at `value` is read once every field is known, for it reads one declared
    /// further down.  The second pass is told where it ends, and how many lambda ordinals the
    /// reading that found this out took.
    fn read_default_late(
        &mut self,
        a_name: &str,
        a_type: &Type,
        value: crate::lexer::Link,
        at: (u16, u32, u32),
        named_before: u32,
    ) {
        let end = self.lexer.peek_pos();
        let end = (end.line, end.pos);
        let taken = self.drop_lambdas_named_since(named_before);
        self.late_default_ends.insert(at, (end, taken));
        self.late_defaults.push(LateDefault {
            field: a_name.to_string(),
            a_type: a_type.clone(),
            value,
        });
    }

    /// The order and the cycles of a declaration's defaults (`@FR-F-Default-Field`): asked on the
    /// second pass, when every field is known, and said at the field, not at the closing `}`.
    fn check_field_fills(&mut self, fills: &FieldFills) {
        if !self.first_pass {
            let init_deps: Vec<(String, Vec<String>, Position)> = fills
                .fills
                .iter()
                .filter(|f| !f.reads.is_empty() && f.fill != Fill::Computed)
                .map(|f| (f.name.clone(), f.reads.clone(), f.at))
                .collect();
            let circular = self.check_circular_init(&init_deps);
            self.check_default_order(&fills.fills, &circular);
        }
    }

    /// #91: DFS cycle detection on init field dependencies.  Answers the fields it reported.
    fn check_circular_init(
        &mut self,
        init_deps: &[(String, Vec<String>, Position)],
    ) -> HashSet<String> {
        let names: HashSet<String> = init_deps.iter().map(|(n, _, _)| n.clone()).collect();
        let mut reported = HashSet::new();
        for (start, deps, start_pos) in init_deps {
            let mut visited: Vec<String> = vec![start.clone()];
            let mut stack = deps.clone();
            while let Some(dep) = stack.pop() {
                if dep == *start {
                    visited.push(start.clone());
                    let path = visited.join(" -> ");
                    // Each cycle is reported at the field it STARTS from, which is the
                    // field the message names first — so two cycles through the same
                    // fields land on two different lines, as they read.
                    self.lexer.pos_diagnostic(
                        Level::Error,
                        start_pos,
                        &format!("circular init dependency: {path}"),
                    );
                    reported.insert(start.clone());
                    break;
                }
                if names.contains(&dep) && !visited.contains(&dep) {
                    visited.push(dep.clone());
                    if let Some((_, subdeps, _)) = init_deps.iter().find(|(n, _, _)| *n == dep) {
                        stack.extend(subdeps.clone());
                    }
                }
            }
        }
        reported
    }

    /// `@FR-F-Default-Field` — defaults fill in declaration order, so a default reads,
    /// directly or through a computed field, only a field declared above it or a field with
    /// no default; any other read sees a field not filled yet, and is refused here, at the
    /// field whose default reads it.  A `$` used whole reads every field, the field itself
    /// among them.  A field the cycle check already reported is left to that message.
    fn check_default_order(&mut self, fills: &[FieldFill], circular: &HashSet<String>) {
        let index = |name: &str| fills.iter().position(|f| f.name == name);
        for (i, f) in fills.iter().enumerate() {
            if f.fill != Fill::Default || circular.contains(&f.name) {
                continue;
            }
            // Walk the reads, through computed fields declared above, to the first that is
            // not filled yet; `via` is the computed fields the walk passed.
            let mut seen: Vec<usize> = vec![i];
            let mut todo: Vec<(usize, Vec<String>)> = vec![(i, Vec::new())];
            let mut found: Option<String> = None;
            while let Some((k, via)) = todo.pop() {
                let through = if via.is_empty() {
                    String::new()
                } else {
                    format!(" through `{}`", via.join("` and `"))
                };
                if fills[k].whole {
                    found = Some(format!(
                        "passes `$` whole{through}, which reads `{}` itself before it is filled \
                         — read the fields it needs, `$.field`",
                        f.name
                    ));
                    break;
                }
                for r in &fills[k].reads {
                    let Some(j) = index(r) else { continue };
                    let g = &fills[j];
                    if g.fill == Fill::Written || seen.contains(&j) && j != i {
                        continue;
                    }
                    if j == i {
                        found = Some(format!("reads `{r}` itself{through}, before it is filled"));
                    } else if j > i && g.fill == Fill::Default {
                        found = Some(format!(
                            "reads `{r}`{through}, whose own default is declared below it — \
                             declare `{r}` above `{}`: defaults fill in declaration order",
                            f.name
                        ));
                    } else if j > i {
                        found = Some(format!(
                            "reads `{r}`{through}, a computed field declared below it — declare \
                             `{r}` above `{}`: a default reads only fields declared above it, or \
                             fields with no default",
                            f.name
                        ));
                    } else if g.fill == Fill::Computed {
                        seen.push(j);
                        let mut v = via.clone();
                        v.push(r.clone());
                        todo.push((j, v));
                        continue;
                    } else {
                        continue;
                    }
                    break;
                }
                if found.is_some() {
                    break;
                }
            }
            if let Some(what) = found {
                self.lexer.pos_diagnostic(
                    Level::Error,
                    &f.at,
                    &format!("the default of `{}` {what}", f.name),
                );
            }
        }
    }

    /// Mark a just-parsed field as `const` (write-once at construction).  Call
    /// after [`Self::parse_field`], once the field's attribute exists.  Rejects
    /// `const virtual(…)`: a virtual field is already computed and read-only, so
    /// `const` on it is redundant.  See doc/claude/plans/40-const-fields/.
    /// @PLN187 (@C140, @FR-F-Visible) — `pub` on a field: readable and writable wherever its type is visible.
    fn mark_pub_field(&mut self, on_d: u32, a_name: &str) {
        let idx = self.data.attr(on_d, a_name);
        if idx != usize::MAX {
            self.data.definitions[on_d as usize].attributes[idx].pub_field = true;
        }
    }

    fn mark_const_field(&mut self, on_d: u32, a_name: &str) {
        let idx = self.data.attr(on_d, a_name);
        if idx == usize::MAX {
            return;
        }
        if self.data.def(on_d).attributes()[idx].constant {
            // `const v: const T virtual(…)` is one mistake: `parse_field` has said it at the
            // value position.
            if self.data.def(on_d).attributes()[idx].value_const {
                return;
            }
            diagnostic!(
                self.lexer,
                Level::Error,
                "`const virtual(…)` is redundant — a virtual field is already computed and read-only; drop `const`"
            );
        } else {
            self.data.definitions[on_d as usize].attributes[idx].const_field = true;
        }
    }

    /// Parse one field of struct or variant `d_nr`.  Its default's own variables (the
    /// work-ref a variant default builds in) are numbered in a table of the field's own,
    /// where `Var(0)` stays the record `$` reads: a construction site re-homes them
    /// ([`Self::rehome_variant_default`]), so the number is the field's alone and reads the
    /// same whichever functions were parsed before it, or were placed from a header instead.
    ///
    /// The table is built when the field first reads an expression (a default, an `init`, a
    /// computed value or a check), never for a field that has none, which is most of them.
    pub(crate) fn parse_field(&mut self, d_nr: u32, a_name: &String) {
        let around = std::mem::replace(&mut self.field_table, FieldTable::Pending);
        let declared = self.vars.count();
        self.parse_field_in(d_nr, a_name);
        match std::mem::replace(&mut self.field_table, around) {
            FieldTable::Built(outer) => self.vars = *outer,
            // A field that read no expression declared no variable: one that did reached its
            // expression without `enter_field_table`, and numbered it in the table around it.
            _ => debug_assert_eq!(
                self.vars.count(),
                declared,
                "field {a_name} declared a variable outside a table of its own"
            ),
        }
    }

    /// Give the field being parsed its own table, `Var(0)` the record `$` reads, before its
    /// first expression: each clause that reads one calls this once its keyword matched.
    fn enter_field_table(&mut self, d_nr: u32, a_name: &str) {
        if !matches!(self.field_table, FieldTable::Pending) {
            return;
        }
        let mut table = Function::new(a_name, self.lexer.pos().file.as_str());
        table.add_unique(
            "record",
            &Type::Reference(d_nr, crate::data::Deps::none()),
            0,
        );
        self.field_table = FieldTable::Built(Box::new(std::mem::replace(&mut self.vars, table)));
    }

    /// Is the default of a field of `d_nr` being read while more of its fields may follow?  A name
    /// `d_nr` does not have is then one declared further down, or none (`@FR-F-Default-Field`):
    /// the reading once every field is known tells.
    pub(super) fn default_awaits_field_of(&self, d_nr: u32) -> bool {
        self.first_pass
            && self.init_field_tracking
            && !self.reading_late_defaults
            && matches!(self.field_table, FieldTable::Built(_))
            && matches!(self.vars.tp(0).base(), Type::Reference(d, _) if *d == d_nr)
    }

    // <field> ::= { <field_limit> | 'not' 'null' | <field_default> | 'check' '(' <expr> ')' | <type-id> [ '[' ['-'] <field> { ',' ['-'] <field> } ']' ] } }
    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn parse_field_in(&mut self, d_nr: u32, a_name: &String) {
        let mut a_type: Type = Type::Unknown(0);
        let mut defined = false;
        let mut value = Value::Null;
        let mut check = Value::Null;
        let mut check_message = Value::Null;
        let mut nullable = true;
        let mut is_computed = false;
        let mut is_init = false;
        // @PLN40 Phase 2 — VALUE-const on the field (`v: const T`): a `const`
        // keyword before the field TYPE marks the field's contents read-only
        // (deep-frozen), distinct from the binding-const PREFIX (`const v: T`)
        // the caller consumes.  Combined as `const v: const T` = fully frozen.
        let mut value_const = false;
        // Post-2c: remember the integer alias name the user typed (e.g. `i32`)
        // so `fill_database` / codegen can consult `forced_size(alias)` even
        // though the resolved Type::Integer collapses the alias info.
        let mut alias_d_nr: u32 = u32::MAX;
        let mut field_fact = AliasFact::Plain; // @PLN187
        loop {
            // @PLN40 Phase 2 — consume a `const` before the field type (`v: const T`).
            // Runs on BOTH passes so the lexer position stays aligned; the flag is
            // recorded onto the attribute below.  Was previously a parse error
            // ("Undefined type const"), so this is purely additive.
            if self.has_const() {
                value_const = true;
            }
            // @PLN25 F2 — `not null` is RETIRED but still ACCEPTED as a no-op (a scalar field
            // is non-null by DEFAULT now; `is_optional` below sets the attribute non-null and
            // the `not_null` flag is stamped for the range). `has_deprecated_not_null` consumes
            // it and emits the deprecation warning; the hard "retired" error stays blocked on
            // the registry republish.
            if self.has_deprecated_not_null() {
                nullable = false;
            }
            {
                let (comp, init) =
                    self.parse_field_default(&mut value, &mut a_type, d_nr, a_name, &mut defined);
                is_computed |= comp;
                is_init |= init;
            }
            if self.parse_field_assert(d_nr, a_name, &mut check, &mut check_message) {
            } else if let Some(id) = self.lexer.has_identifier() {
                if id == "CHECK" {
                    // Legacy CHECK syntax — parse and discard for backward compat
                    self.enter_field_table(d_nr, a_name);
                    self.lexer.token("(");
                    let mut p = Value::Null;
                    self.expression(&mut p);
                    if self.lexer.has_token(",") {
                        let mut q = Value::Null;
                        self.expression(&mut q);
                    }
                    self.lexer.token(")");
                } else if let Some(tp) = {
                    self.type_fact = AliasFact::Plain;
                    self.pending_forward_return.clear();
                    self.keeps_forward_args = true;
                    let tp = self.parse_type(d_nr, &id, false);
                    self.keeps_forward_args = false;
                    self.note_forward_field(d_nr, a_name);
                    tp
                } {
                    field_fact = self.type_fact.clone();
                    defined = true;
                    // If the type carries a not-null flag (e.g. integer not null),
                    // propagate it to the field's nullable flag so is_null and
                    // redundant-null-check warnings work correctly.
                    if let Type::Integer(IntegerSpec { not_null: true, .. }) = &tp {
                        nullable = false;
                    }
                    // Capture the alias def_nr for size(N) routing.  Only
                    // real aliases (i32, u8, etc.) — "integer" is the base type
                    // and its forced_size is 8, which would override the narrow
                    // limit()-based heuristic for `integer limit(0, 255)`.
                    // @PLN25: peel `Optional(τ)` so a nullable narrow field (`u8?`)
                    // captures its alias and stores at the narrow width like `u8`.
                    // A QUALIFIED alias (`units::Coord`) reads its library's name as `id`: the
                    // alias the type resolved to is the one recorded (@PLN187).
                    if matches!(tp.base(), Type::Integer(_)) && id != "integer" {
                        alias_d_nr = match &field_fact {
                            AliasFact::Alias(a) => *a,
                            _ => self.data.def_nr(&id),
                        };
                    }
                    a_type = tp;
                    // '= expr' shorthand for a field default value
                    self.parse_stored_default(d_nr, a_name, &mut a_type, &mut value);
                    // @PLN86 P6.4 — links after a scalar/named field type.
                    self.parse_field_links(d_nr, a_name, &a_type.clone());
                }
            } else if let Some(tp) = {
                self.type_fact = AliasFact::Plain;
                self.pending_forward_return.clear();
                self.keeps_forward_args = true;
                let tp = self.parse_type_full(d_nr, false);
                self.keeps_forward_args = false;
                self.note_forward_field(d_nr, a_name);
                tp
            } {
                field_fact = self.type_fact.clone();
                // Plan-06 phase 4d: tuple-typed struct fields are now
                // accepted.  Storage layout uses the synthetic
                // `__tuple<…>` struct's positions (registered via
                // `tuple_def`); set/get codegen routes element access
                // through the same OpInt variants used for ordinary
                // struct fields.  See `parser/mod.rs::set_field_check`
                // and `get_val` for the per-element write/read paths.
                defined = true;
                a_type = tp;
                // ⚠ This branch ENDS the field: it breaks out of the loop instead of
                // falling back into it, so every capability a field carries AFTER its
                // type has to be asked for here by name.  The identifier branch above
                // collects them by looping, which is why a capability added there does
                // not appear here on its own.  Each one has a single home, called from
                // both, so the two spellings of a field type stay in step.
                self.parse_stored_default(d_nr, a_name, &mut a_type, &mut value);
                // @PLN86 P6.4 — links after a vector/generic/tuple field type.
                self.parse_field_links(d_nr, a_name, &a_type.clone());
                self.parse_field_assert(d_nr, a_name, &mut check, &mut check_message);
                break;
            } else {
                break;
            }
        }
        if !defined {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Attribute {a_name} needs type or definition"
            );
        }
        if self.first_pass {
            // @PLN25 F2: a scalar field's nullability is carried by its `Optional` wrapper (DN1's
            // single source of truth), NOT the pre-DN1 parser default (`nullable = true`) or the
            // `not null` keyword.  So a plain scalar field is NON-null (an Integer field also gets
            // the FULL range — no reserved sentinel; only a `u8?` field reserves the top value),
            // and `not null` is redundant on EVERY scalar field — the prerequisite for retiring
            // it.  Now covers all scalars (Integer/Text/Boolean/Float/Single/Character): the
            // attribute flag was the last place a plain non-Integer scalar field still read as
            // nullable (inconsistently — `(N-Store)` already rejected a `null` store into it).
            // loft#995 — asked of EVERY field kind, not only the scalars the DN1 rollout
            // reached first.  A record, an enum, a vector and a keyed collection kept the
            // pre-DN1 parser default (`true`), so `FieldInfo.nullable` — documented as
            // "was the field DECLARED nullable" and named as the fact a generated
            // `CREATE TABLE` needs for `NOT NULL` — answered a constant `true` for all
            // four, and a serialiser dropped a `NOT NULL` the declaration had asked for.
            // The two spellings genuinely differ (`r: At107` cannot hold null, `rq:
            // At107?` can), so this was a fact being LOST, not two things that are one.
            // The synthetic tuple attributes have derived it this way from every element
            // type since @PLN114; a declared field now agrees with them.
            //
            // The ONE kind where the `?` is not the question is `reference<T>` in field
            // position: #328 made that the documented POINTER, and a pointer holds null
            // whatever it is spelled — `n.next = null` is legal on it and an omitted one
            // DEFAULTS to null, both pinned by `issue_328_reference_field_pointer_
            // semantics`.  Deriving from the wrapper there reported a field non-null that
            // the same test then compares against null, and the redundant-null-check
            // warning said so.  The pointer marker (`u16::MAX` dep) is what the parse
            // stamps to select that layout, so it is the exact discriminator: a by-VALUE
            // `r: At107` is `Reference` too and genuinely cannot hold null.
            let is_pointer_field = matches!(&a_type, Type::Reference(_, deps)
                if deps.is_pointer_marker());
            if crate::keys::pln25_f2_enabled() && !is_pointer_field {
                nullable = matches!(a_type, Type::Optional(_));
            }
            // H6: stamp the field's nullability onto its integer spec so the
            // STORED attribute type is self-describing.  The alias path
            // (`u8 not null`) otherwise leaves `not_null` at the alias default
            // (`false`), and the literal range-check (`int_value_fits`) reads the
            // usable bounds off `not_null` — so a NOT-NULL `u8` field must report
            // `not_null:true` or its `255` would be wrongly rejected.  `nullable`
            // here is exactly what `set_attr_nullable` records, so the spec flag
            // and the attribute flag cannot disagree.
            if let Type::Integer(ref mut spec) = a_type {
                spec.not_null = !nullable;
            }
            self.reject_duplicate_index(d_nr, a_name, &a_type);
            let a = self
                .data
                .add_attribute(&mut self.lexer, d_nr, a_name, a_type);
            if value_const {
                self.data.definitions[d_nr as usize].attributes[a].value_const = true;
            }
            self.data.set_attr_nullable(d_nr, a, nullable);
            self.data.set_attr_value(d_nr, a, value);
            if alias_d_nr != u32::MAX {
                self.data.definitions[d_nr as usize].attributes[a].alias_d_nr = alias_d_nr;
            }
            self.data.definitions[d_nr as usize].attributes[a].fact = field_fact;
            if is_computed {
                self.data.definitions[d_nr as usize].attributes[a].constant = true;
                // @FR-Const-VirtualReject — `const` at the VALUE position
                // (`v: const T virtual(…)`) is as redundant as at the binding position, which
                // `mark_const_field` refuses: a computed field has nothing to freeze on either axis.
                if value_const {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`const virtual(…)` is redundant — a virtual field is already computed and read-only; drop `const`"
                    );
                }
            }
            if is_init {
                self.data.definitions[d_nr as usize].attributes[a].init = true;
            }
            if check != Value::Null {
                self.data.definitions[d_nr as usize].attributes[a].check = check;
                self.data.definitions[d_nr as usize].attributes[a].check_message = check_message;
            }
        } else {
            let a = self.data.attr(d_nr, a_name);
            // A field that named a generic struct declared BELOW was a stub on pass 1
            // (`skip_forward_type_args`); now it is the instance it names.  Upgrading the stub
            // in place — what a concrete forward reference takes — would give the bare
            // template rather than `B<T>` (@PLN165 D7).
            if a != usize::MAX
                && self.data.names_unresolved(&self.data.attr_type(d_nr, a))
                && !self.data.names_unresolved(&a_type)
            {
                // Written directly: `set_attr_type` refuses a second write, and pass 1 may
                // already have resolved the stub — to the bare template, which is the point.
                self.data.definitions[d_nr as usize].attributes[a].typedef = a_type.clone();
            }
            if value_const {
                self.data.definitions[d_nr as usize].attributes[a].value_const = true;
            }
            if is_computed {
                self.data.definitions[d_nr as usize].attributes[a].constant = true;
            }
            if is_init {
                self.data.definitions[d_nr as usize].attributes[a].init = true;
            }
            if value != Value::Null {
                self.data.set_attr_value(d_nr, a, value);
            }
            if check != Value::Null {
                self.data.definitions[d_nr as usize].attributes[a].check = check;
                self.data.definitions[d_nr as usize].attributes[a].check_message = check_message;
            }
        }
    }

    // <field_default> ::= 'virtual' <value-expr> | 'init' '(' <value-expr> ')'
    //                   | 'default' '(' <value-expr> ')'
    // Returns (is_computed, is_init).
    /// Parse a field's `assert(condition)` / `assert(condition, message)` check.
    ///
    /// One home for both field-type branches of `parse_field`.  Answers whether a check
    /// was consumed, so the identifier branch can keep using it as the head of its
    /// if-chain while the tuple branch, which ends the field itself, calls it directly.
    /// @PLN165 D7 — `D-Regular` (@FR-G-Regular): a generic struct or enum may name itself in its fields only at its
    /// own type variables, unchanged (`kids: vector<Tree<T>>`), for then every instance is a
    /// finite type.  At other arguments (`Bad<vector<T>>` inside `Bad<T>`) it has no finite
    /// set of instances: refused here, on the pass that parses it first, and marked so no
    /// instance of it is ever minted — closing its fields would descend forever.  (An INLINE
    /// self field is each instance's own cycle, reported by the layout in the instance's words,
    /// as its twin's is.)  Answers whether the declaration is regular.
    fn template_is_regular(
        &mut self,
        d_nr: u32,
        field_at: &[(String, crate::lexer::Position)],
    ) -> bool {
        let own: Vec<u32> = self.data.def(d_nr).type_params.clone();
        // An enum's fields are its variants': `Cons { t: vector<Lst<vector<T>>> }`
        // names `Lst` irregularly as surely as a struct field would.
        let is_enum = matches!(self.data.def(d_nr).returned().base(), Type::Enum(..));
        let mut owners = vec![d_nr];
        if is_enum {
            owners.extend(
                self.data
                    .children_of(d_nr)
                    .filter(|&c| self.data.def_type(c) == DefType::EnumValue),
            );
        }
        let mut fields: Vec<(u32, String, Type)> = Vec::new();
        for &owner in &owners {
            for a in self.data.def(owner).attributes() {
                if !matches!(a.typedef.base(), Type::Routine(_)) {
                    fields.push((owner, a.name.clone(), a.typedef.clone()));
                }
            }
        }
        for (owner, name, tp) in fields {
            let mut irregular: Option<u32> = None;
            tp.any_node(&mut |t| {
                if let Type::Reference(r, _) | Type::Enum(r, _, _) = t.base()
                    && self.data.def(*r).instance_of == d_nr
                    && irregular.is_none()
                {
                    let args = &self.data.def(*r).instance_args;
                    let is_own = args.len() == own.len()
                        && args
                            .iter()
                            .zip(&own)
                            .all(|(a, p)| matches!(a.base(), Type::Reference(ad, _) if ad == p));
                    if !is_own {
                        irregular = Some(*r);
                    }
                }
                false
            });
            let Some(r) = irregular else {
                continue;
            };
            self.data.refused_type_templates.insert(d_nr);
            let tname = self.data.def(d_nr).name().to_string();
            let vars: Vec<String> = own
                .iter()
                .map(|p| crate::data::Data::type_var_spelling(self.data.def(*p).name()).to_string())
                .collect();
            let regular = format!("{tname}<{}>", vars.join(", "));
            let shown = Type::Reference(r, crate::data::Deps::none()).source_name(&self.data);
            let at = if owner == d_nr {
                field_at
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map_or_else(|| *self.lexer.pos(), |(_, p)| *p)
            } else {
                *self.data.def(owner).position()
            };
            let kind = if is_enum { "an enum" } else { "a struct" };
            diagnostic_at!(
                self.lexer,
                &at,
                Level::Error,
                "`{shown}` inside `{regular}` has no finite set of instances — {kind} may \
                 name itself only at its own type variables, unchanged: `{regular}`"
            );
            return false;
        }
        true
    }

    /// A forward reference to a generic struct declared BELOW (`b: B<T>?` above `struct
    /// B<T>`): its name is still a stub, so its argument list is read and set aside — pass 2,
    /// where the name is a template, parses it as the instance (@PLN165 D7).
    fn skip_forward_type_args(&mut self, on_d: u32) -> Vec<Type> {
        let mut args = Vec::new();
        if !self.lexer.has_token("<") {
            return args;
        }
        self.forward_template_args = true;
        while let Some(t) = self.parse_type_full(on_d, false) {
            args.push(t);
            if !self.lexer.has_token(",") {
                break;
            }
        }
        self.lexer.closing_angle();
        args
    }

    /// A RETURN type naming a generic struct declared below keeps its arguments until the
    /// declaration is seen: between the passes it becomes the instance (`between_passes`),
    /// early enough for the record return's `__retbuf` to be reserved there (@PLN165 D7).
    /// So does one inside the return type (`-> vector<Box<T>>`, loft#3510).
    fn note_forward_return(&mut self, returned: bool, stub: u32, args: Vec<Type>) {
        if (returned || self.keeps_forward_args) && self.first_pass && !args.is_empty() {
            self.pending_forward_return.push((stub, args));
        }
    }

    /// The forward generic structs the type just read names, each with its arguments.  The type
    /// holds one stub per name, so a name written with two argument lists
    /// (`(Box<integer>, Box<text>)`) has no single instance to become.
    fn take_forward_args(&mut self) -> Vec<(u32, Vec<Type>)> {
        let named = std::mem::take(&mut self.pending_forward_return);
        named
            .iter()
            .filter(|(stub, args)| named.iter().all(|(s, a)| s != stub || a == args))
            .cloned()
            .collect()
    }

    /// The type of `d_nr`'s field `a_name` was read: keep the arguments of a generic struct
    /// declared below, as a return type's are kept (`resolve_forward_generic_fields`).
    fn note_forward_field(&mut self, d_nr: u32, a_name: &str) {
        for (stub, args) in self.take_forward_args() {
            self.forward_generic_fields
                .push((d_nr, a_name.to_string(), stub, args));
        }
    }

    pub(crate) fn parse_field_assert(
        &mut self,
        d_nr: u32,
        a_name: &str,
        check: &mut Value,
        message: &mut Value,
    ) -> bool {
        if !self.lexer.has_token("assert") {
            return false;
        }
        self.enter_field_table(d_nr, a_name);
        self.lexer.token("(");
        self.expression(check);
        if self.lexer.has_token(",") {
            self.expression(message);
        }
        self.lexer.token(")");
        true
    }

    /// Parse the `= expr` shorthand that gives a struct field a stored default.
    ///
    /// One home for every field type former.  A field whose type is written as an
    /// IDENTIFIER (`integer`, `text`, `vector<T>`, a struct name) and one written as a
    /// TUPLE (`(text, text)`) reach `parse_field` down different branches, and a default
    /// means the same thing in both: an expression lowered in the STRUCT's context, which
    /// has no frame, and replayed at every construction site.
    ///
    /// Answers whether a default was consumed.
    /// `@FR-L-Upgrade-Source` — keep the stored fields field `a_name` of `d_nr`'s default
    /// reads (`Data::default_sources`): the paths the parse of the default met, less any that
    /// is only the way to a longer one.  Pass 2's answer replaces pass 1's.
    fn record_default_sources(&mut self, d_nr: u32, a_name: &str) {
        let paths = std::mem::take(&mut self.default_paths);
        self.default_path_reads.clear();
        let mut leaves: Vec<String> = paths
            .iter()
            .filter(|p| !paths.iter().any(|q| q.starts_with(&format!("{p}."))))
            .cloned()
            .collect();
        leaves.sort();
        let key = (self.data.def(d_nr).name().to_string(), a_name.to_string());
        if leaves.is_empty() {
            self.data.default_sources.remove(&key);
        } else {
            self.data.default_sources.insert(key, leaves);
        }
    }

    /// `@FR-F-Default-Field` — give each function field whose default names a function declared
    /// below that function, before a body above the type is read against it.
    pub(super) fn settle_named_defaults(&mut self) {
        for (d_nr, field, source, name) in std::mem::take(&mut self.named_below) {
            let f = self.data.source_nr(source, &name);
            let a = self.data.attr(d_nr, &field);
            if f != u32::MAX && a != usize::MAX && self.data.def_type(f) == DefType::Function {
                self.data.set_attr_value(d_nr, a, Value::Int(f as i32));
            }
        }
    }

    pub(crate) fn parse_stored_default(
        &mut self,
        d_nr: u32,
        a_name: &str,
        a_type: &mut Type,
        value: &mut Value,
    ) -> bool {
        if !self.lexer.has_token("=") {
            return false;
        }
        let at = *self.lexer.peek_pos();
        let key = (self.data.source, at.line, at.pos);
        if self.first_pass {
            self.late_default_ends.remove(&key);
        } else if let Some(&(end, taken)) = self.late_default_ends.get(&key) {
            self.late_defaults.push(LateDefault {
                field: a_name.to_string(),
                a_type: a_type.clone(),
                value: self.lexer.link(),
            });
            self.skip_tokens(Some(end), None);
            let root = format!("{}:{}", self.data.source, self.lambda_root());
            *self.lambda_counters.entry(root).or_insert(0) += taken;
            return true;
        }
        self.read_stored_default(d_nr, a_name, a_type, value)
    }

    /// The default itself, its `=` read.
    fn read_stored_default(
        &mut self,
        d_nr: u32,
        a_name: &str,
        a_type: &mut Type,
        value: &mut Value,
    ) -> bool {
        self.enter_field_table(d_nr, a_name);
        let first = *self.lexer.peek_pos();
        self.default_reads_later = false;
        self.begin_default_reading(a_type);
        // `@FR-F-Default-Field` — where the default's value is BUILT decides whether it
        // can be replayed.  Mark the source position first: a default that
        // turns out to need a temporary is re-parsed from here into a
        // function of its own (`default_value_fn`).
        let value_start = self.lexer.link();
        let unresolved_before = (self.unresolved_names, self.unresolved_types);
        let open_calls_before = self.open_calls;
        let loops_before = self.vars.loops_opened();
        let said = self.lexer.diagnostics().mark();
        let null_literal = self.lexer.peek_token("null");
        let start = *self.lexer.pos();
        let dflt_fn = self.field_default_fn_name(d_nr, a_name);
        // `@FR-F-Default-Field` — a default that reads `$` AND builds a value becomes a function
        // OF THE RECORD: its one parameter is what `$` names inside it.  In a generic
        // struct that is `G<T>`, and the function is a generic one: each instance's default
        // calls its own copy (`Parser::instance_default`).
        let record_nr = self.record_in_scope(d_nr);
        let record = self.record_argument(record_nr);
        if !matches!(a_type.base(), Type::Unknown(0)) {
            let again = self.field_default_again(&dflt_fn, record_nr, &record, a_type, &start);
            if let Some(call) = again {
                *value = call;
                self.expected = Type::Unknown(0);
                self.init_field_tracking = false;
                self.record_default_sources(d_nr, a_name);
                return true;
            }
        }
        let named_before = self.lambdas_named;
        // (A struct is the place its fields are read in; a variant is not, and is named here.)
        let variant = self.data.def_type(d_nr) == DefType::EnumValue;
        let outer = self.dollar_record;
        if variant {
            self.dollar_record = Some(record_nr);
        }
        let tp = self.expression(value);
        self.dollar_record = outer;
        // `@FR-F-Default-Field` — a field declared further down is read like any other, and has
        // its type once every field is read.
        if std::mem::take(&mut self.default_reads_later)
            && !self.reading_late_defaults
            && !matches!(a_type.base(), Type::Unknown(0))
            && self.lexer.diagnostics().mark() == said
        {
            self.expected = Type::Unknown(0);
            self.init_field_tracking = false;
            let at = (self.data.source, first.line, first.pos);
            self.read_default_late(a_name, a_type, value_start, at, named_before);
            *value = Value::Null;
            return true;
        }
        // A call pass 1 cannot instantiate (`= sum([1, 2])`) builds nothing it could be read off.
        let built_nothing = self.first_pass && matches!(value, Value::Null) && !null_literal;
        let calls_open = self.open_calls != open_calls_before;
        // A loop holds its counters in variables, and pass 1 lowers a comprehension to nothing
        // `default_replayable_in_place` could read them off.
        let loops = self.vars.loops_opened() != loops_before;
        // A bare call to a function declared below moves neither counter: its name resolves
        // and only its type is missing.
        let forward_reference = self.first_pass
            && (tp.is_unknown()
                || (self.unresolved_names, self.unresolved_types) != unresolved_before);
        self.expected = Type::Unknown(0);
        self.init_field_tracking = false;
        self.record_default_sources(d_nr, a_name);
        // (A named type declared below is unknown yet, and stays the field's.)
        if matches!(a_type.base(), Type::Unknown(0)) {
            *a_type = tp.clone();
        }
        self.convert_stored_default(value, &tp, a_type);
        // A default is lowered HERE, in the STRUCT's context, which has no
        // frame, and replayed at every construction site inside some
        // FUNCTION.  So it may reference only the record being built
        // (`Var(0)`, the `$` placeholder); any other variable is an index
        // into this struct's variable table, which is discarded before
        // replay.  The indices then resolved against whatever locals the
        // construction site happened to have, and the default's own
        // `OpDatabase` re-allocated one of them mid-construction — `= [1, 2]`
        // hung, `text = "a" + "b"` SIGSEGV'd.
        //
        // Every default that needs no temporary needs no help: a scalar, a
        // text literal, arithmetic, a struct literal, `= []`.  One that DOES
        // is re-parsed into a function of its own, and the stored default
        // becomes the var-free call to it — so nothing crosses tables.
        //
        // A default reading `$` is the one shape that cannot move: it needs
        // the record, which the function it would move into does not have.
        // Needing BOTH `$` and a temporary stays refused, and says so.
        // `$` is `Var(0)`, and so is the first temporary the struct's empty
        // table hands out — the dep tracking above is what tells the two
        // apart, so the replay question cannot be asked without it.
        // (A reading that met an error stopped there: what follows may read the record.)
        let reads_record = self.init_reads_record || self.lexer.diagnostics().mark() != said;
        let site = Self::field_default_site(reads_record, a_type);
        // The checked narrowing `convert` gives a nullable narrow field is pass 2's alone, so
        // pass 1 asks the same TYPE question to mint the function it will be hoisted into.
        // A default reading a function declared further down has no type yet in pass 1
        // (`c: u8? = later(7)`), and pass 2 — where it reads `integer` — then hoisted it into
        // a function pass 1 never minted: the re-parse found nothing and the struct stopped
        // parsing at the call.  So a forward reference is asked as the integer it will be,
        // as the parameter default's forward reference is hoisted (`@FR-F-Order`).
        let checked_narrow = self.first_pass
            && (Self::takes_checked_narrow(&tp, a_type)
                || (forward_reference && Self::takes_checked_narrow(&crate::data::I32, a_type)));
        // `@FR-F-Order` — what a function declared below needs from its caller, such as a buffer
        // for the value it answers, is known on pass 2 alone, and pass 2 would then hold it in a
        // variable of the STRUCT's table: the construction's local of that number was written
        // over.  Lowered, it is a variable of the default's own function.
        let calls_below = forward_reference && !matches!(a_type.base(), Type::Unknown(0));
        // (A value of type `vector<T>` names its `T` through the record.)
        let mut open = self.type_vars_in(a_type);
        // (A struct whose first field is being read has no field yet, as a type variable has none.)
        open.retain(|tv| *tv != d_nr);
        let takes_record = reads_record || !open.is_empty();
        let params = &std::slice::from_ref(&record)[..usize::from(takes_record)];
        // As a parameter's default: the walk that declares the field decides, and every later
        // reading follows it — finding the function that walk minted under the key its
        // parameters gave it.  Decided again, the readings disagree both ways: a name declared
        // further down reads as a fresh variable in the declaring walk ("needs a temporary")
        // and as a literal later ("replayable"), which left the minted function holding a
        // variable no frame allocated; and a callee whose body grew a hidden parameter after
        // the declaring walk read the default made a later reading want a function nobody
        // minted, which left the struct unread from the call on (`@FR-F-Order`).
        let builds = loops
            // Each instance of a generic enum lays its variants out for itself.
            || (variant && self.init_reads_record && record_nr != d_nr)
            || built_nothing
            || calls_open
            || self.lexer.diagnostics().mark() != said
            || !default_replayable_in_place(value, site)
            || self.calls_an_unread_text_body(value);
        // `@FR-F-Default-Field` — a function field's default that only NAMES a function declared
        // below builds nothing: the walk that knows the name reads it as that function, and this
        // one has no value to give yet.  Minted, it was a call that answers a function, which a
        // field cannot tell from one that answers a closure.
        let names_one_below = forward_reference
            && matches!(a_type.base(), Type::Function(..))
            && matches!(value.unspan(), Value::Var(_))
            && !reads_record;
        let mint = if names_one_below {
            self.note_named_below(d_nr, a_name, value);
            *value = Value::Null;
            false
        } else if self.declares() {
            checked_narrow || calls_below || builds
        } else {
            self.minted_default_nr(&dflt_fn, params) != u32::MAX
        };
        if mint {
            self.lexer.rewind_diagnostics_to_reread(said);
            self.note_default_lambdas(&start, named_before);
            self.lexer.revert(value_start);
            *value = self.hoist_stored_default(&dflt_fn, record, record_nr, takes_record, a_type);
            self.lexer.drop_repeated_diagnostics(said);
            self.record_default_sources(d_nr, a_name);
        } else {
            // A tuple's member read off the record is read where the field is filled, and the
            // write copies it: the literal's own copy has no frame to stand in.
            self.drop_member_copies(value);
        }
        true
    }

    /// The place a field's default is read at: may it read the record, and is the field a record.
    fn field_default_site(reads_record: bool, a_type: &Type) -> DefaultSite {
        DefaultSite::Field {
            reads_record,
            // A struct enum's variant literal builds at the VARIANT's offsets as a nested
            // struct's does at its own (`@FR-F-Default-Field`): `d: Node = NdInt { n: 7 }`
            // replayed in place wrote its tag and `n` over the record's first fields.
            struct_typed: matches!(
                a_type.base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            ),
        }
    }

    /// What the reading of a field's default starts from, the field of type `a_type`.
    fn begin_default_reading(&mut self, a_type: &Type) {
        // #91: enable dep tracking so $.field accesses are recorded
        // for circular-init detection (same as init(expr) path).
        self.init_field_tracking = true;
        self.init_field_deps.clear();
        self.default_paths.clear();
        self.default_path_reads.clear();
        self.init_reads_record = false;
        // @PLN22 Phase 1 — hint the field's enum so a bare variant
        // default (`level: Level = Warning`) resolves against the
        // declared field type.
        // `@FR-T-Chk` — a DEFAULT is checked against the declared type, so
        // `fn takes(f: fn(integer) -> integer = |x| { x * 2 })` infers `x`
        // exactly as a caller passing the same lambda would.
        // A field default is the same position as a parameter's (`argument_hint`): a bare
        // `vector<E>` literal default resolves its variants against `E` as well.
        if let Some(h) = self.argument_hint(a_type.clone()) {
            self.expected = h;
        }
    }

    /// The call of the function an earlier reading of this default made of it, if one did.
    fn field_default_again(
        &mut self,
        dflt_fn: &str,
        record_nr: u32,
        record: &Argument,
        a_type: &Type,
        start: &Position,
    ) -> Option<Value> {
        // (Only a function that takes the record reads its fields: `Var(0)` is a local else.)
        self.init_field_tracking = self
            .hoisted_default_signature(dflt_fn, std::slice::from_ref(record))
            .is_none_or(|(params, _)| !params.is_empty());
        let outer = self.dollar_record.replace(record_nr);
        let again = self.minted_default_again(dflt_fn, std::slice::from_ref(record), a_type, start);
        self.dollar_record = outer;
        again
    }

    /// The default `value` of a function field names a function declared below: it is that function
    /// once every name is known.
    fn note_named_below(&mut self, d_nr: u32, a_name: &str, value: &Value) {
        if let Value::Var(v) = value.unspan() {
            let named = format!("n_{}", self.vars.name(*v));
            self.named_below
                .push((d_nr, a_name.to_string(), self.data.source, named));
        }
    }

    /// The name of the function that the default of `d_nr`'s field `a_name` becomes.
    pub(super) fn field_default_fn_name(&self, d_nr: u32, a_name: &str) -> String {
        match self.data.def(d_nr) {
            // Two enums may each have a variant of this name.
            v if v.def_type() == DefType::EnumValue && v.parent != u32::MAX => {
                let owner = self.data.def(v.parent).name();
                format!("__dflt_{owner}_{}_{a_name}", v.name())
            }
            s => format!("__dflt_{}_{a_name}", s.name()),
        }
    }

    /// The one parameter of a default that reads `$`: the record `record_nr`.
    fn record_argument(&self, record_nr: u32) -> Argument {
        Argument {
            name: Self::RECORD_PARAM.to_string(),
            typedef: self.record_param_type(record_nr),
            default: Value::Null,
            constant: false,
            ref_pos: (0, 0),
            const_pos: (0, 0),
            name_made: false,
        }
    }

    /// A field default is a store into the field, so it meets the field's conversion
    /// the way a parameter default and a struct literal's field do — through `convert`
    /// (`@FR-C-Num`, `@FR-C-Tuple`).  It met nothing: `f: u8 = 256` read 0 with no
    /// diagnostic, and `p: float = 7` stored the integer's BITS, so the field read
    /// 3.5e-323 on the interpreter and did not compile natively.  A collection is not
    /// asked here: a keyed collection's default is a `vector` literal until the function
    /// it is hoisted into delivers it at the field's type (loft#703), and that function
    /// converts its own result.
    fn convert_stored_default(&mut self, value: &mut Value, tp: &Type, a_type: &Type) {
        let dtype_concrete = tp.peel_rewritten();
        if !self.first_pass
            && !a_type.is_unknown()
            && !dtype_concrete.is_unknown()
            && !crate::parser::vectors::is_collection(a_type)
            && !matches!(value, Value::Null)
            && !self.convert(value, tp, a_type)
        {
            let at = *self.lexer.pos();
            self.validate_convert("default value", tp, a_type, &at);
        }
    }

    /// The default read again as the body of the function `dflt_fn`, and the call that the field
    /// stores.  The lexer stands at the default's first token; what is wrong with the default is
    /// reported here, and not by the first reading, where no local can live (`{ q = 4; q }`).
    ///
    /// A non-empty KEYED default is lowered like any other that needs a temporary: `[K { … }]` is a
    /// value, which the function returns.
    fn hoist_stored_default(
        &mut self,
        dflt_fn: &str,
        record: Argument,
        record_nr: u32,
        takes_record: bool,
        a_type: &Type,
    ) -> Value {
        // The fields it reads are read again too: read in place, a local named as a field is
        // (`y = 3`) was taken for that field.
        self.init_field_deps.clear();
        self.default_paths.clear();
        self.default_path_reads.clear();
        self.init_dollar_uses = 0;
        self.init_dollar_field_reads = 0;
        if !takes_record {
            return self.default_value_fn(dflt_fn, &[], a_type, Vec::new());
        }
        self.init_field_tracking = true;
        // The stored default is the call with `Var(0)` — the placeholder every construction site
        // rewrites to the record it builds — so each construction calls it with its own record, as
        // it stands at that moment (declaration order).  This is also the function a store upgrade
        // calls to fill an added field (@PLN196).
        let outer = self.dollar_record.replace(record_nr);
        let call = self.default_value_fn(dflt_fn, &[record], a_type, vec![Value::Var(0)]);
        self.dollar_record = outer;
        self.init_field_tracking = false;
        call
    }

    /// Replace each member of the tuple literal `value` that copies a value by the value it copies.
    fn drop_member_copies(&self, value: &mut Value) {
        let Value::Tuple(items) = value.unspan_mut() else {
            return;
        };
        for item in items {
            let source = match item.unspan() {
                // A text is written whole into its work text: `w = source; w`.
                Value::Block(b) if matches!(b.result.base(), Type::Text(_)) => {
                    match b.operators.as_slice() {
                        [Value::Set(w, source), Value::Var(read)] if w == read => {
                            Some((**source).clone())
                        }
                        _ => None,
                    }
                }
                _ => self.tuple_member_copy_source(item),
            };
            if let Some(source) = source {
                *item = source;
            }
            self.drop_member_copies(item);
        }
    }

    /// The record a default of `d_nr` reads through `$`: a generic struct `G<T>` names itself at
    /// its own variables, as `g: G<T>` does in a function's header.
    fn record_in_scope(&mut self, d_nr: u32) -> u32 {
        let def = self.data.def(d_nr);
        let variant = def.def_type() == DefType::EnumValue;
        let template = if variant { def.parent } else { d_nr };
        if template == u32::MAX || self.data.def_type(template) != DefType::TypeTemplate {
            return d_nr;
        }
        let name = def.name().to_string();
        let own: Vec<Type> = self
            .data
            .def(template)
            .type_params
            .iter()
            .map(|tv| Type::Reference(*tv, crate::data::Deps::none()))
            .collect();
        let open = match self.instance_def(template, &own) {
            open if variant => self.data.variant_of(open, &name),
            open => open,
        };
        if open == u32::MAX { d_nr } else { open }
    }

    /// The type a default's function takes the record `d` at.  A variant of a generic enum's
    /// instance is taken as that enum, whose arguments bind the function's type variables.
    pub(crate) fn record_param_type(&self, d: u32) -> Type {
        let def = self.data.def(d);
        if def.def_type() == DefType::EnumValue
            && def.parent != u32::MAX
            && self.data.def(def.parent).instance_of != u32::MAX
        {
            return Type::Enum(def.parent, true, crate::data::Deps::none());
        }
        Type::Reference(d, crate::data::Deps::none())
    }

    /// `@FR-G-Mono` — the stored default of a template's field or parameter, for an instance
    /// whose record or parameters are of the types `own`: a default that became a function is a
    /// generic function there, and the instance calls that function at its own types.
    pub(crate) fn instance_default(&mut self, default: Value, own: &[Type]) -> Value {
        let Value::Call(g_nr, args) = &default else {
            return default;
        };
        if self.data.def_type(*g_nr) != DefType::Generic {
            return default;
        }
        let types: Vec<Type> = args
            .iter()
            .map(|a| match a.unspan() {
                Value::Var(v) => own.get(usize::from(*v)).cloned(),
                _ => None,
            })
            .map(|t| t.unwrap_or(Type::Unknown(0)))
            .collect();
        let name = self.data.def(*g_nr).label().to_string();
        match self.instantiate_template(*g_nr, &name, &types) {
            u32::MAX => Value::Null,
            inst => Value::Call(inst, args.clone()),
        }
    }

    pub(crate) fn parse_field_default(
        &mut self,
        value: &mut Value,
        a_type: &mut Type,
        d_nr: u32,
        a_name: &str,
        defined: &mut bool,
    ) -> (bool, bool) {
        let mut is_computed = false;
        let mut is_init = false;
        if self.lexer.has_keyword("computed") || self.lexer.has_keyword("virtual") {
            self.enter_field_table(d_nr, a_name);
            is_computed = true;
            // Computed field: calculate on every access, no store space.  Its `$` reads are
            // tracked: a default that reads it reads them (`check_default_order`).
            self.init_field_tracking = true;
            self.init_field_deps.clear();
            self.lexer.token("(");
            let tp = self.expression(value);
            if a_type.is_unknown() {
                *a_type = tp;
                *defined = true;
            } else {
                self.convert(value, &tp, a_type);
            }
            self.lexer.token(")");
            self.init_field_tracking = false;
        }
        if self.lexer.has_keyword("init") {
            self.enter_field_table(d_nr, a_name);
            is_init = true;
            // L7: init(expr) — stored at creation, writable after. $ allowed.
            // #91: enable dep tracking for circular-init detection.
            self.init_field_tracking = true;
            self.init_field_deps.clear();
            self.init_reads_record = false;
            self.lexer.token("(");
            let tp = self.expression(value);
            if a_type.is_unknown() {
                *a_type = tp;
                *defined = true;
            } else {
                self.convert(value, &tp, a_type);
            }
            self.lexer.token(")");
            self.init_field_tracking = false;
        }
        if self.lexer.has_keyword("default") {
            self.enter_field_table(d_nr, a_name);
            diagnostic!(
                self.lexer,
                Level::Error,
                "default(expr) is removed; use 'computed(expr)' for calculated fields or '= expr' for stored defaults"
            );
            self.lexer.token("(");
            self.expression(value);
            self.lexer.token(")");
        }
        (is_computed, is_init)
    }

    /// `@FR-F-Default` — the name of the function a parameter default is lowered into.
    ///
    /// Keyed by the RECEIVER type as well as the method name, exactly as `add_fn` mangles
    /// the method itself: a type's methods are global but two types may each carry a
    /// `scale`, and their generated defaults would otherwise collide under one name.
    fn default_fn_name(&self, fn_name: &str, arguments: &[Argument], a_name: &str) -> String {
        let owner = match arguments.first() {
            Some(a) if a.name == "self" || a.name == "both" => {
                let tn = self.data.referent_def_nr(&a.typedef);
                if tn == u32::MAX {
                    String::new()
                } else {
                    format!("{}_", self.data.def(tn).name())
                }
            }
            _ => String::new(),
        };
        format!("__dflt_{owner}{fn_name}_{a_name}")
    }

    /// The definition pass 1 minted for this default, under either key it could carry.
    ///
    /// A minted default takes the earlier parameters it reads, so one inside a METHOD
    /// that reads `self` is registered under the receiver key rather than `n_<name>`.
    /// Which of the two pass 1 used depends on the tree pass 1 parsed, and pass 2 does
    /// not have that tree — so try both.
    fn minted_default_nr(&self, dflt_fn: &str, arguments: &[Argument]) -> u32 {
        let plain = self.data.made_nr(&format!("n_{dflt_fn}"));
        if plain != u32::MAX {
            return plain;
        }
        let Some(key) = self.data.fn_key(dflt_fn, arguments) else {
            return u32::MAX;
        };
        self.data.made_nr(&key)
    }

    /// A default pass 1 gave a function of its own, read again on pass 2: the call of that
    /// function, whose body is read here (`@FR-F-Default`).  `None` where pass 1 left the default
    /// to be read in place.  Read in place once more it is read where no local can live, and a
    /// lambda in it is a second one, over captures nobody holds.
    fn minted_default_again(
        &mut self,
        dflt_fn: &str,
        arguments: &[Argument],
        a_type: &Type,
        at: &Position,
    ) -> Option<Value> {
        if self.first_pass {
            return None;
        }
        let (params, call_args) = self.hoisted_default_signature(dflt_fn, arguments)?;
        // The lambdas pass 1 read in place took ordinals here; the ones after them keep theirs.
        let key = (self.data.source, at.line, at.pos);
        if let Some(&taken) = self.default_lambdas.get(&key) {
            let root = format!("{}:{}", self.data.source, self.lambda_root());
            *self.lambda_counters.entry(root).or_insert(0) += taken;
        }
        Some(self.default_value_fn(dflt_fn, &params, a_type, call_args))
    }

    /// Note how many lambdas the reading in place of the default at `at` numbered.  Nothing calls
    /// them, for the default's own function reads its lambdas as its own, and no later reading
    /// gives them a body over captures that hold: so they have none.
    fn note_default_lambdas(&mut self, at: &Position, named_before: u32) {
        if !self.first_pass {
            return;
        }
        let taken = self.drop_lambdas_named_since(named_before);
        if taken > 0 {
            self.default_lambdas
                .insert((self.data.source, at.line, at.pos), taken);
        }
    }

    /// The lambdas named since `named_before` are of a reading nothing keeps: they have no body.
    /// Answers how many they are.
    fn drop_lambdas_named_since(&mut self, named_before: u32) -> u32 {
        let taken = self.lambdas_named - named_before;
        if taken == 0 {
            return 0;
        }
        let root = self.lambda_root();
        let next = self.lambda_counters[&format!("{}:{root}", self.data.source)];
        for k in next - taken..next {
            let d_nr = self.data.made_nr(&Self::lambda_key(&root, k));
            if d_nr != u32::MAX {
                self.data.bodies[d_nr as usize].code = Value::Null;
            }
        }
        taken
    }

    /// The signature pass 1 gave this default's function, as `(parameters, call
    /// arguments)`, or `None` when pass 1 minted nothing.
    ///
    /// A minted function is created once, in pass 1, and pass 2 re-parses its body into
    /// the same definition — so pass 2 must hand it the parameters it already has.
    /// Recomputing them from the pass-2 tree gives a different list whenever pass 1
    /// resolved fewer names, and the body is then parsed against parameters the
    /// definition does not carry: the name reads back as an unknown variable
    /// (`@FR-F-Order`).
    fn hoisted_default_signature(
        &self,
        fn_name: &str,
        arguments: &[Argument],
    ) -> Option<(Vec<Argument>, Vec<Value>)> {
        if self.declares() {
            return None;
        }
        let d_nr = self.minted_default_nr(fn_name, arguments);
        if d_nr == u32::MAX {
            return None;
        }
        // The HIDDEN attributes are the return mechanism `ref_return` / `text_return` added to
        // the minted function (its return buffer, a work buffer) — not parameters the default
        // was parsed with.  Read back as parameters they widened pass 2's signature past pass
        // 1's, and the re-type of "parameter" 1 landed on the body's first local: a record
        // `match` default was refused as "'_match_subj_1' cannot change type from integer to
        // P" (`@FR-T-Syn` — one signature on both passes).
        let params: Vec<Argument> = self
            .data
            .def(d_nr)
            .attributes()
            .iter()
            .filter(|a| !a.hidden)
            .map(|a| Argument {
                name: a.name.clone(),
                typedef: a.typedef.clone(),
                default: Value::Null,
                // C124 — the minted default function's parameters keep the `const` the
                // enclosing signature gave them, so a const argument still reaches it.
                constant: a.value_const,
                ref_pos: (0, 0),
                const_pos: (0, 0),
                name_made: a.name_made,
            })
            .collect();
        // Each parameter by NAME, because the call passes the caller's argument at that
        // index and the two lists are ordered independently.
        let call_args = params
            .iter()
            .map(|p| {
                let at = arguments.iter().position(|a| a.name == p.name);
                #[allow(clippy::cast_possible_truncation)]
                Value::Var(at.map_or(u16::MAX, |i| i as u16))
            })
            .collect();
        Some((params, call_args))
    }

    /// `@FR-F-Default` — the parameters the function a default is lowered into must take, and
    /// the arguments the stored call passes them.
    ///
    /// Only the EARLIER parameters the default actually references: passing the rest
    /// would borrow heap arguments the body never reads.  When the tree holds a shape
    /// `visit_constant_vars` cannot enumerate, fall back to every earlier parameter that
    /// was in scope for the parse — the body must be able to resolve any name it used,
    /// and an over-wide signature is merely wasteful where a short one fails to compile.
    /// `named` are the earlier parameters the default's parse read by name: a node the parse
    /// lost still named its parameter.
    fn default_fn_params(
        val: &Value,
        arguments: &[Argument],
        injected: &[(String, u16, u16)],
        named: &[u16],
    ) -> (Vec<Argument>, Vec<Value>) {
        let count = arguments.len() as u16;
        let mut used: Vec<u16> = named.to_vec();
        let mut probe = val.clone();
        let complete = visit_constant_vars(&mut probe, &mut |v| {
            if *v < count {
                used.push(*v);
            }
        });
        if complete {
            used.sort_unstable();
            used.dedup();
        } else {
            used = injected.iter().map(|(_, _, arg_idx)| *arg_idx).collect();
        }
        let params = used
            .iter()
            .map(|i| Argument {
                name: arguments[*i as usize].name.clone(),
                typedef: arguments[*i as usize].typedef.clone(),
                default: Value::Null,
                // C124 — the enclosing parameter's `const`, which its own argument may need.
                constant: arguments[*i as usize].constant,
                ref_pos: (0, 0),
                const_pos: (0, 0),
                name_made: arguments[*i as usize].name_made,
            })
            .collect();
        let call_args = used.iter().map(|i| Value::Var(*i)).collect();
        (params, call_args)
    }

    /// `@FR-F-Default`, `@FR-F-Default-Field` — lower a default that needs a temporary into a function of
    /// its own, and return the call that stands in for it.
    ///
    /// The lexer must sit at the start of the default's expression: it is parsed HERE,
    /// in the new function's context, so every temporary it needs is numbered in that
    /// function's variable table and never leaves it.  What gets stored is then a `Call`
    /// naming only `params` — the one shape every replay site can already handle, and
    /// the shape `default_replayable_in_place` already calls safe.
    ///
    /// The value comes back BY RETURN rather than being written in place.  That is what
    /// keeps an INLINE nested struct working: the caller writes the field, so it applies
    /// its own `pos + fld` offset — a function writing through the record could only bake
    /// offsets that are right at the top level.  It also means the whole class is covered
    /// by one mechanism, because "a value returned from a call" is what a replay site
    /// already handles for a supplied `S { v: build() }` / `f(1, build())`, on both
    /// backends.
    ///
    /// A FIELD default takes no parameters — the record is the only thing it could name,
    /// and one that names it cannot move at all.  A PARAMETER default takes the earlier
    /// parameters it references, and `call_args` names them by ARGUMENT INDEX so
    /// `substitute_param_refs` transplants each into the caller's actual argument.
    ///
    /// The definition is minted on BOTH passes.  `default_replayable_in_place` reads the same
    /// on each (a `[1, 2]` default is a `Vector` block in pass 1 as well), so the decision
    /// cannot diverge — which it must not, because H5 rejects any definition that first
    /// appears in pass 2.
    fn default_value_fn(
        &mut self,
        fn_name: &str,
        params: &[Argument],
        a_type: &Type,
        call_args: Vec<Value>,
    ) -> Value {
        // The key `add_fn` registered it under in pass 1, derived from the same
        // parameters — a default inside a method that reads `self` is itself a method,
        // and `n_<name>` does not find it.
        let stored_name = self
            .data
            .fn_key(fn_name, params)
            .unwrap_or_else(|| format!("n_{fn_name}"));
        let outer_context = self.context;
        let outer_vars = std::mem::replace(
            &mut self.vars,
            Function::new(fn_name, self.lexer.pos().file.as_str()),
        );
        let outer_loop = self.in_loop;
        self.in_loop = false;
        // The default was read once already, in place: this body says its own lines again.
        let outer_line = std::mem::take(&mut self.line);
        self.context = if self.first_pass {
            self.data.add_made_fn(&mut self.lexer, fn_name, params)
        } else {
            self.data.made_nr(&stored_name)
        };
        if self.context == u32::MAX {
            self.context = outer_context;
            self.vars = outer_vars;
            self.in_loop = outer_loop;
            self.line = outer_line;
            return Value::Null;
        }
        let d_nr = self.context;
        // (A struct whose first field is being read has no field yet, as a type variable has none.)
        let mut open = Self::template_vars(&self.data, d_nr);
        open.retain(|tv| Some(*tv) != self.dollar_record);
        if self.first_pass && !open.is_empty() {
            // `@FR-G-Gen` — over a type variable of the header it stands in.
            self.data.definitions[d_nr as usize].def_type = DefType::Generic;
        }
        if self.first_pass {
            // `@FR-F-Ret` — a lifetime-bearing tuple is returned BOXED, exactly as a
            // declared `-> (text, integer)` is: handed back bare, a text member viewed a record
            // the minted frame freed on exit.  The caller unboxes it where the default becomes
            // the argument (`add_defaults`), as it does for `f(k, mk(k))`.
            let returned = if self.return_shape_depends_on_type_var(a_type) {
                a_type.clone()
            } else {
                self.boxed_tuple_return(a_type.clone())
            };
            self.data.set_returned(d_nr, returned);
        }
        self.vars
            .append(&mut self.data.bodies[d_nr as usize].variables);
        // The referenced earlier parameters, as this function's own arguments — in the
        // order `call_args` passes them, so index `k` here is `call_args[k]` there.
        for (a_nr, a) in params.iter().enumerate() {
            if self.first_pass {
                let v_nr = self.create_var(a.var_name(), &a.typedef);
                if v_nr != u16::MAX {
                    self.vars.become_argument(v_nr);
                    self.var_usages(v_nr, false);
                    self.vars.mark_used(v_nr);
                }
            } else {
                self.change_var_type(a_nr as u16, &a.typedef);
            }
        }
        // The declared field type is the hint the default was already parsed under, and
        // the collection kinds NEED it: `= [K { … }]` is a `vector<K>` literal until the
        // expected type says the field is a `hash<K[k]>`.
        let result = self.data.def(d_nr).returned().clone();
        let mut expr = Value::Null;
        self.expected = result.clone();
        let start = *self.lexer.pos();
        let mut tp = self.expression(&mut expr);
        self.expected = Type::Unknown(0);
        if !self.first_pass && !result.is_unknown() {
            if self.convert(&mut expr, &tp, &result) {
                // (The delivery below converts what is not the result's type yet: a number once.)
                if matches!(result.base(), Type::Float | Type::Single) {
                    tp = result.clone();
                } else if !result.is_optional() {
                    // (What a null means in this slot is said; the delivery would say it again.)
                    tp = tp.base().clone();
                }
            } else if !tp.is_unknown()
                && !matches!(expr, Value::Null)
                && !crate::parser::vectors::is_collection(a_type)
            {
                self.validate_convert("default value", &tp, a_type, &start);
            }
        }
        // The tail still has to be DELIVERED, which for a body read from source is what
        // `parse_block`'s "return from block" context does — it binds the value to the
        // function's return buffer (threading that buffer into a tail call, so the callee
        // writes straight into it) and wraps the tail in a `Return`.  Skipped, a heap
        // value belonged to nobody: it was freed at scope exit and the function returned
        // null, so the caller read a freed store — invisible in a normal run, a SIGSEGV
        // under the POISON gate.
        let mut ops = vec![expr];
        let pos = *self.lexer.pos();
        let tail = self.block_result("return from block", &result, &tp, &mut ops, &pos);
        self.finish_body(v_block(ops, tail, "block"), Type::Void);
        self.body_end(d_nr);
        self.data.bodies[d_nr as usize]
            .variables
            .append(&mut self.vars);
        self.context = outer_context;
        self.vars = outer_vars;
        self.in_loop = outer_loop;
        self.line = outer_line;
        self.data.def_used(d_nr);
        Value::Call(d_nr, call_args)
    }

    /// The mangled name of a type's synthesized drop CASCADE — `t_<LEN><Type>_OpDropAll`.
    ///
    /// Keyed exactly like the hook itself (`Data::drop_hook_nr`), so a cascade for a
    /// library's type resolves through that library's source the same way its hook does.
    /// The `_OpDropAll` suffix is deliberately not `_OpDrop`: `check_drop_signature` keys on
    /// the latter, and a synthesized function must not be validated as a user declaration.
    ///
    /// The spelling is [`Data::drop_cascade_key`](crate::data::Data::drop_cascade_key)'s, the
    /// one home every lookup reads, so the name this mints is the name they find.
    pub(crate) fn drop_cascade_name(data: &crate::data::Data, type_def: u32) -> String {
        data.drop_cascade_key(type_def, "OpDropAll")
    }

    /// @PLN139 stage B — give every type that OWNS a droppable through a field a function
    /// that releases what it owns, so a container's death releases its members.
    ///
    /// The cascade is a synthesized loft function rather than IR emitted at each free site,
    /// because the free sites live in `scopes.rs`, which holds `Data` and NOT the schema —
    /// and a field cascade is nothing but field offsets. Here both are in hand, one function
    /// per type serves every site that drops one, and nesting falls out of each cascade
    /// calling the next.
    ///
    /// Body order is **the container's own hook first, then its fields in reverse
    /// declaration order**. The container runs before the things it owns for the reason
    /// RAII always gives: a wrapper's own release may still need the resource it wraps (a
    /// connection says goodbye over the socket it is about to close). Reverse declaration
    /// order among the fields matches the scope-exit free order a reader already knows.
    ///
    /// Runs at the end of pass 2, where every type and every `OpDrop` are known, and is
    /// IDEMPOTENT — a type whose cascade already exists is skipped, so the several parse
    /// tails that call it cost nothing after the first.
    ///
    /// **Stage B is fields only.** A droppable reachable only through an enum payload or a
    /// collection element is deliberately NOT cascaded yet (stages D and E): emitting half a
    /// cascade would be worse than none, because a partial release reads as a working one.
    /// So the members walked here are exactly the members emitted here.
    /// Does `hook` reach definition `d`: a droppable for `OpDrop`, a type that declares `OpCopy`
    /// somewhere inside it for `OpCopy`?
    fn hook_wants_def(&self, hook: Hook, d: u32) -> bool {
        match hook {
            Hook::Drop => self.data.owns_droppable(d),
            Hook::Copy => {
                crate::lease::copy_reach(&self.data, &Type::Reference(d, crate::data::Deps::none()))
                    .leases
            }
        }
    }

    /// [`Self::hook_wants_def`] for a member's TYPE.
    fn hook_wants_type(&self, hook: Hook, t: &Type) -> bool {
        match hook {
            Hook::Drop => self.data.type_owns_droppable_anywhere(t),
            Hook::Copy => crate::lease::copy_reach(&self.data, t).leases,
        }
    }

    /// The function a member of type `d` is handed to: its cascade, else its own hook.
    fn hook_cascade_nr(&self, hook: Hook, d: u32) -> u32 {
        match hook {
            Hook::Drop => self.data.drop_cascade_nr(d),
            Hook::Copy => crate::lease::copy_cascade_nr(&self.data, d),
        }
    }

    /// Is the synthesized function `name` of type `t` declared in `t`'s OWN source — where
    /// every lookup of it (`Data::drop_cascade_nr`, `lease::copy_cascade_nr`) finds it?
    /// One the scope pass retired as releasing nothing (`capture_adoption`, a closure record
    /// whose captures it found borrowed) is declared too: a file placed from its header brings
    /// its cascades in already decided, by the bodies that file's own build read.
    fn cascade_declared(&self, t: u32, name: &str) -> bool {
        let src = self.data.def(t).source;
        self.data.source_nr(src, name) != u32::MAX
            || self
                .data
                .source_nr(src, &format!("{name}{}", crate::data::RETIRED))
                != u32::MAX
    }

    /// Declare the synthesized function `name` of type `t` in `t`'s own source.  The passes run
    /// once, at the end of pass 2, with the PROGRAM current, and a cascade's key is its type's
    /// name — so a library's `vector<Pair>` and the program's `vector<lib::Pair>` (two defs of
    /// one name, each in its own source) both declared `t_12vector<Pair>_OpDropAll` in the
    /// program and the second was a "Dual definition" (loft#2436).  Keyed to the type's
    /// source, as the lookups already are, each lives beside its type.
    fn declare_cascade(&mut self, t: u32, name: &str) -> u32 {
        let pos = *self.data.def(t).position();
        let src = self.data.def(t).source;
        let current = self.data.source;
        if src != u16::MAX {
            self.data.source = src;
        }
        let c_nr = self.data.add_def(name, &pos, DefType::Function);
        self.data.source = current;
        c_nr
    }

    /// The type's own hook — `OpDrop` or `OpCopy` — or `u32::MAX`.
    fn hook_own_nr(&self, hook: Hook, t: u32) -> u32 {
        match hook {
            Hook::Drop => self.data.drop_hook_nr(t),
            Hook::Copy => crate::lease::copy_hook_nr(&self.data, t),
        }
    }

    /// The key of the type's synthesized cascade for `hook`.
    fn hook_cascade_name(&self, hook: Hook, t: u32) -> String {
        match hook {
            Hook::Drop => Self::drop_cascade_name(&self.data, t),
            Hook::Copy => self.data.drop_cascade_key(t, "OpCopyAll"),
        }
    }

    /// `(H-Copy-Lease)` — give every type whose MEMBERS declare `OpCopy` a function that runs the
    /// hooks of a structure a copy just made: `t_<LEN><Type>_OpCopyAll(self)`, the mirror of the
    /// drop cascade.  Its own `OpCopy` first, then each member's, in declaration order — the
    /// container fixes itself up before the things it owns, as its drop releases before them.
    ///
    /// A type whose only hook is its own gets no cascade: a copy site calls the hook directly,
    /// as a drop site does ([`crate::lease::copy_cascade_nr`]).  Keyed collections are left out
    /// as they are for drops (`@FR-H-Drop-Not`), and so is a generator handle, which cannot be
    /// copied at all.  Enforces @FR-H-Copy-Lease (the cascade half).
    fn synth_copy_cascades(&mut self) {
        if !(0..self.data.definitions()).any(|d| {
            self.data.def(d).def_type == DefType::Function
                && self
                    .data
                    .def(d)
                    .name()
                    .ends_with(crate::data::Data::COPY_SUFFIX)
        }) {
            return;
        }
        let mut targets: Vec<u32> = Vec::new();
        for d_nr in 0..self.data.definitions() {
            if self.cascade_declared(d_nr, &self.hook_cascade_name(Hook::Copy, d_nr)) {
                continue;
            }
            let wanted = match self.data.def_type(d_nr) {
                DefType::Struct | DefType::EnumValue => {
                    self.data.def(d_nr).known_type() != u16::MAX
                        && (!self.cascade_fields_for(Hook::Copy, d_nr).is_empty()
                            || !self.cascade_vectors_for(Hook::Copy, d_nr).is_empty())
                }
                DefType::Enum => !self.cascade_variants_for(Hook::Copy, d_nr).is_empty(),
                DefType::Vector => self.collection_elem_cascade_for(Hook::Copy, d_nr).is_some(),
                _ => false,
            };
            if wanted {
                targets.push(d_nr);
            }
        }
        let mut made: Vec<(u32, u32)> = Vec::new();
        for &t in &targets {
            let name = self.hook_cascade_name(Hook::Copy, t);
            let c_nr = self.declare_cascade(t, &name);
            self.data.set_returned(c_nr, Type::Void);
            let self_tp = self.cascade_self_type(t);
            let _ = self
                .data
                .add_attribute(&mut self.lexer, c_nr, "self", self_tp);
            made.push((t, c_nr));
        }
        for (t, c_nr) in made {
            if self.data.def_type(t) == DefType::Enum {
                self.fill_enum_cascade(Hook::Copy, t, c_nr);
            } else {
                self.fill_copy_cascade(t, c_nr);
            }
        }
        // A collection's TAIL walk, for a copy APPENDED to a collection that already holds
        // elements: `t_<LEN><vector<T>>_OpCopyTail(self, n)` leases the last `n` elements only,
        // which are the ones the append made.  The pass after the scope pass cannot mint a loop
        // counter of its own — the slots are assigned by then — so the walk is a function.
        for d_nr in 0..self.data.definitions() {
            let name = self.data.drop_cascade_key(d_nr, "OpCopyTail");
            if self.data.def_type(d_nr) != DefType::Vector || self.cascade_declared(d_nr, &name) {
                continue;
            }
            let Some((elem_tp, ed)) = self.collection_elem_cascade_for(Hook::Copy, d_nr) else {
                continue;
            };
            let target = self.hook_cascade_nr(Hook::Copy, ed);
            if target == u32::MAX {
                continue;
            }
            let c_nr = self.declare_cascade(d_nr, &name);
            self.data.set_returned(c_nr, Type::Void);
            let self_tp = self.cascade_self_type(d_nr);
            let int_tp = self
                .data
                .def(self.data.def_nr("integer"))
                .returned()
                .clone();
            let _ = self
                .data
                .add_attribute(&mut self.lexer, c_nr, "self", self_tp.clone());
            let _ = self
                .data
                .add_attribute(&mut self.lexer, c_nr, "n", int_tp.clone());
            let file = self.data.def(d_nr).position().file;
            let mut vars = Function::new(&name, file.as_str());
            let self_var = vars.add_variable(VarName::written("self"), &self_tp, &mut self.lexer);
            vars.become_argument(self_var);
            vars.defined(self_var);
            let n_var = vars.add_variable(VarName::written("n"), &int_tp, &mut self.lexer);
            vars.become_argument(n_var);
            vars.defined(n_var);
            let outer_vars = std::mem::replace(&mut self.vars, vars);
            let outer_context = self.context;
            self.context = c_nr;
            let len = self.cl("OpLengthVector", &[Value::Var(self_var)]);
            let start = self.cl("OpMinInt", &[len, Value::Var(n_var)]);
            let walk =
                self.elements_loop_from(&Value::Var(self_var), 0, &elem_tp, target, start, None);
            self.finish_drop_cascade(c_nr, vec![walk], outer_vars, outer_context);
        }
    }

    /// The body of a record's or a collection's copy cascade — see [`Self::synth_copy_cascades`].
    fn fill_copy_cascade(&mut self, t: u32, c_nr: u32) {
        let name = self.hook_cascade_name(Hook::Copy, t);
        let file = self.data.def(t).position().file;
        let mut vars = Function::new(&name, file.as_str());
        let self_tp = self.cascade_self_type(t);
        let self_var = vars.add_variable(VarName::written("self"), &self_tp, &mut self.lexer);
        vars.become_argument(self_var);
        vars.defined(self_var);
        let outer_vars = std::mem::replace(&mut self.vars, vars);
        let outer_context = self.context;
        self.context = c_nr;
        let mut ops: Vec<Value> = Vec::new();
        if let Some((elem_tp, ed)) = self.collection_elem_cascade_for(Hook::Copy, t) {
            let target = self.hook_cascade_nr(Hook::Copy, ed);
            if target != u32::MAX {
                ops.push(self.drop_elements_loop(&Value::Var(self_var), 0, &elem_tp, target));
            }
            self.finish_drop_cascade(c_nr, ops, outer_vars, outer_context);
            return;
        }
        let own = self.hook_own_nr(Hook::Copy, t);
        if own != u32::MAX {
            ops.push(Value::Call(own, vec![Value::Var(self_var)]));
        }
        for (n, (off, vec_tp, elem_tp, ed)) in self
            .cascade_vectors_for(Hook::Copy, t)
            .into_iter()
            .enumerate()
        {
            let target = self.hook_cascade_nr(Hook::Copy, ed);
            if target == u32::MAX {
                continue;
            }
            let field = self.get_val(
                &vec_tp,
                false,
                u32::from(off),
                Value::Var(self_var),
                u32::MAX,
            );
            ops.push(self.drop_elements_loop(&field, n, &elem_tp, target));
        }
        for (off, ftype, fd, out_of_line) in self.cascade_fields_for(Hook::Copy, t) {
            let target = self.hook_cascade_nr(Hook::Copy, fd);
            if target == u32::MAX {
                continue;
            }
            let field = self.cascade_member(&ftype, off, self_var, out_of_line);
            // An absent member (a nullable field holding nothing) has no structure to fix up.
            let live = self.cl("OpConvBoolFromRef", std::slice::from_ref(&field));
            ops.push(v_if(live, Value::Call(target, vec![field]), Value::Null));
        }
        self.finish_drop_cascade(c_nr, ops, outer_vars, outer_context);
    }

    /// `@FR-H-DropOnce` — a droppable value is released once.  The OUTERMOST release of a user
    /// struct with an `OpDrop` is bracketed — its synthesized cascade where it has one (which
    /// runs the hook and then releases the fields, reading them from the record), the hook
    /// otherwise: `OpDropEnter(self, tp)` first ends the run when the record is already
    /// released, and `OpDropLeave(self, tp)` last marks it released.  Only a value that is the
    /// root record of a store of its own type is marked: one held inline or as an element has
    /// no record of its own, and can share the position of the record that holds it.  Not in a
    /// production run (`--production`) nor a shipped build (`--ship`): a development and test
    /// check, never a cost of the program that ships.
    fn arm_drop_marks(&mut self) {
        if std::env::var_os("LOFT_PRODUCTION").is_some() || crate::ship_tier::shipped_units() {
            return;
        }
        let (enter, leave) = (
            self.data.def_nr("OpDropEnter"),
            self.data.def_nr("OpDropLeave"),
        );
        if enter == u32::MAX || leave == u32::MAX {
            return;
        }
        for t in 0..self.data.definitions() {
            let hook = self.data.drop_hook_nr(t);
            let kt = self.data.def(t).known_type();
            if hook == u32::MAX
                || kt == u16::MAX
                || self.data.def_type(t) != DefType::Struct
                || self.data.def(t).name.starts_with("__")
            {
                continue;
            }
            let cascade = self.data.drop_cascade_nr(t);
            let target = if cascade == u32::MAX { hook } else { cascade };
            // The except cascade is the outermost release of a record whose store a closure
            // took over through one member (`capture_takeover`): bracketed the same.
            let except = self.data.drop_cascade_except_nr(t);
            for target in [target, except] {
                if target == u32::MAX {
                    continue;
                }
                let self_var = self
                    .data
                    .body(target)
                    .variables
                    .var(VarName::written("self"));
                let code = &mut self.data.bodies[target as usize].code;
                let armed = matches!(code, Value::Block(bl)
                    if matches!(bl.operators.first(), Some(Value::Call(d, _)) if *d == enter));
                if armed || self_var == u16::MAX {
                    continue;
                }
                let tp = Value::Int(i32::from(kt));
                let first = Value::Call(enter, vec![Value::Var(self_var), tp.clone()]);
                let last = Value::Call(leave, vec![Value::Var(self_var), tp]);
                match code {
                    Value::Block(bl) if matches!(bl.result.base(), Type::Void) => {
                        bl.operators.insert(0, first);
                        // A cascade that ends releasing a child of its own type (released last
                        // for `@FR-R-TailSelf`) marks THIS record released before it: the child
                        // is a record of its own with its own bracket, and the self-call stays
                        // the cascade's tail.
                        let tail_self = matches!(bl.operators.last(), Some(Value::If(_, call, _))
                            if matches!(call.unspan(), Value::Call(d, _) if *d == target));
                        if tail_self {
                            let at = bl.operators.len() - 1;
                            bl.operators.insert(at, last);
                        } else {
                            bl.operators.push(last);
                        }
                    }
                    _ => {
                        let body = std::mem::replace(code, Value::Null);
                        *code = v_block(vec![first, body, last], Type::Void, "drop_once");
                    }
                }
            }
        }
    }

    pub(crate) fn synth_drop_cascades(&mut self) {
        // The parse unit is finished: what every fn field holds is known from here on.
        self.data.fn_fields_settled = self.data.definitions();
        self.name_functions();
        // `(H-Copy-Lease)`'s cascades are independent of the drop ones and can exist in a program
        // that declares no `OpDrop`, so they are made before the drop pass's early return.
        self.synth_copy_cascades();
        // @PLN196 — likewise the fill functions a store upgrade calls, when asked for, and the
        // drain after every whole-image load, which calls them for a converting load.  A
        // per-file build always makes them: whether any file of the program loads a store is
        // no fact of the file that declares the struct (@PLN249 B10).
        if self.upgrade_fills || self.data.per_file {
            self.synth_upgrade_fills();
            self.synth_upgrade_routines();
        }
        self.synth_upgrade_drain();
        // Cheap exit for the overwhelmingly common program: no `OpDrop` anywhere means no
        // type can own a droppable, so nothing below can fire.
        // …and a generator handle held by a record or a collection (loft#1585), which its
        // container releases although the program declares no hook.
        let generators = self.data.any_generator_member();
        // …and a closure record that holds a captured store, which its cascade releases.
        let captures = (0..self.data.definitions()).any(|d| !self.cascade_captures(d).is_empty());
        if !self.data.any_drop_hook() && !generators && !captures {
            return;
        }
        let mut targets: Vec<u32> = Vec::new();
        for d_nr in 0..self.data.definitions() {
            if self.cascade_declared(d_nr, &Self::drop_cascade_name(&self.data, d_nr)) {
                continue; // already synthesized — the several parse tails share this pass
            }
            let wanted = match self.data.def_type(d_nr) {
                // A STRUCT, and an enum VARIANT, both release their own droppable fields —
                // a variant is a record whose attributes are its payload.
                DefType::Struct | DefType::EnumValue => self.record_releases_members(d_nr),
                // An ENUM releases through whichever variant it currently holds.
                DefType::Enum => !self.cascade_variants(d_nr).is_empty(),
                // `@FR-H-Drop` / D-heap-13 — a bare `vector<T>` gets a cascade of its own, for
                // the binding whose backing is a call's return buffer rather than a wrapper
                // record.  The WRAPPER's cascade cannot serve it: reaching the elements
                // through `main_vector<T>` needs the wrapper's address, which a collection
                // binding holds on native alone.  This one walks `self`, so the same IR
                // releases on both backends.
                DefType::Vector => self.collection_elem_cascade(d_nr).is_some(),
                // The stdlib's `type iterator`: its "cascade" frees the handle a slot holds, so
                // a field and an element of one release through the same call as any member.
                DefType::Type => generators && d_nr == self.data.iterator_def(),
                _ => false,
            };
            if wanted {
                targets.push(d_nr);
            }
        }
        // loft#1601 — the frames walk of each KEYED collection type whose records hold a
        // generator, declared ahead of the cascades that call it for a keyed field, and
        // filled once every walk is declared, since a record may hold another keyed field.
        let mut walks: Vec<(u32, Type)> = Vec::new();
        if generators {
            for tp in self.keyed_generator_types() {
                let name = self.data.keyed_frames_name(&tp);
                if self.data.def_nr(&name) != u32::MAX {
                    continue;
                }
                let pos = *self.lexer.pos();
                let w_nr = self.data.add_def(&name, &pos, DefType::Function);
                self.data.set_returned(w_nr, Type::Void);
                let _ = self
                    .data
                    .add_attribute(&mut self.lexer, w_nr, "self", tp.clone());
                walks.push((w_nr, tp));
            }
            for (w_nr, tp) in walks {
                self.fill_keyed_frames(w_nr, &tp);
            }
        }
        // Two phases, because a cascade body CALLS the cascade of each droppable field and
        // each droppable variant, and a nested chain would otherwise depend on definition
        // order: declare them all, then fill the bodies once every name resolves.
        let mut made: Vec<(u32, u32)> = Vec::new();
        for &t in &targets {
            let name = Self::drop_cascade_name(&self.data, t);
            let c_nr = self.declare_cascade(t, &name);
            self.data.set_returned(c_nr, Type::Void);
            let self_tp = self.cascade_self_type(t);
            let _ = self
                .data
                .add_attribute(&mut self.lexer, c_nr, "self", self_tp);
            made.push((t, c_nr));
        }
        self.synth_drop_excepts(&targets);
        for (t, c_nr) in made {
            if t == self.data.iterator_def() {
                self.fill_handle_release(t, c_nr);
            } else if self.data.def_type(t) == DefType::Enum {
                self.fill_enum_drop_cascade(t, c_nr);
            } else {
                self.fill_drop_cascade(t, c_nr, false);
            }
        }
        // After the cascades exist: the bracket goes around the outermost release.
        self.arm_drop_marks();
    }

    /// `@FR-L-CapOwn`, @C180 — give each struct among `targets` whose cascade releases a member
    /// its `OpDropAllExcept(self, skip, depth, at)`: what a record's end runs when a closure took
    /// over its store through one member, whose hooks the closure then runs
    /// (`capture_takeover`).  Declared with the cascades, before any body is filled, because an
    /// except body calls the except of the embedded record the path runs through.
    fn synth_drop_excepts(&mut self, targets: &[u32]) {
        let mut excepts: Vec<(u32, u32)> = Vec::new();
        for &t in targets {
            if self.data.def_type(t) != DefType::Struct
                || self.data.def(t).label().starts_with("__closure_")
                || (self.cascade_fields(t).is_empty()
                    && self.cascade_vectors(t).is_empty()
                    && self.cascade_shared_vectors(t).is_empty()
                    && self.cascade_keyed(t).is_empty()
                    && self.cascade_fn_fields(t).is_empty())
            {
                continue;
            }
            let name = self.data.drop_cascade_key(t, "OpDropAllExcept");
            let x_nr = self.declare_cascade(t, &name);
            self.data.set_returned(x_nr, Type::Void);
            let self_tp = self.cascade_self_type(t);
            for (arg, tp) in [
                ("self", self_tp),
                ("skip", crate::data::I32.clone()),
                ("depth", crate::data::I32.clone()),
                ("at", Self::except_at_type(&self.data)),
            ] {
                let _ = self.data.add_attribute(&mut self.lexer, x_nr, arg, tp);
            }
            excepts.push((t, x_nr));
        }
        for (t, x_nr) in excepts {
            self.fill_drop_cascade(t, x_nr, true);
        }
    }

    /// The type of an except cascade's `at` argument: the untyped `reference` an `OpEqRef`
    /// compares, taken from that operator's own signature so the two cannot drift.
    fn except_at_type(data: &crate::data::Data) -> Type {
        data.def(data.def_nr("OpEqRef")).attributes()[0]
            .typedef
            .clone()
    }

    /// Is `d_nr` a record whose computed defaults a store upgrade runs: a struct, or a variant with
    /// fields of an enum the program declares?
    #[must_use]
    pub fn has_upgrade_fills(data: &crate::data::Data, d_nr: u32) -> bool {
        let def = data.def(d_nr);
        match def.def_type() {
            DefType::Struct => !def.name().starts_with("__"),
            DefType::EnumValue => {
                def.parent != u32::MAX && !data.def(def.parent).name().starts_with("__")
            }
            _ => false,
        }
    }

    /// Every upgrade fill function ([`crate::upgrade_names::fill_name`]) and routine wrapper
    /// ([`crate::upgrade_names::routine_name`]) the program holds.  Only the upgrade drain calls one,
    /// and the drain is the program's (@PLN249 B10: the link unit), so a per-file build writes
    /// each with the file that declares its struct or its routine.
    #[must_use]
    pub fn upgrade_fill_defs(data: &crate::data::Data) -> Vec<u32> {
        let mut out = Vec::new();
        for d_nr in 0..data.definitions() {
            if !Self::has_upgrade_fills(data, d_nr) {
                continue;
            }
            for a_nr in 0..data.def(d_nr).attributes().len() {
                let name = crate::upgrade_names::fill_name(data, d_nr, a_nr);
                let f = data.def_nr(&format!("n_{name}"));
                if f != u32::MAX {
                    out.push(f);
                }
            }
        }
        for r in Self::upgrade_routine_defs(data) {
            let f = data.def_nr(&format!(
                "n_{}",
                crate::upgrade_names::routine_name(data, r.item)
            ));
            if f != u32::MAX {
                out.push(f);
            }
        }
        out
    }

    /// `@FR-F-Default-Field`, @PLN196 step 5 — give every stored field whose default is NOT a constant a function
    /// that writes that default into a record, exactly as a construction site writes it for
    /// an omitted field: `fn __fill_<T>__<f>(self: T)`.  A store upgrade fills an added field
    /// by calling it on each upgraded record, after the fields the record carried, so the
    /// default reads `$` as a constructor's does.  A constant default needs none: the store
    /// layer writes it directly (`Stores::write_absent_value`).
    pub(crate) fn synth_upgrade_fills(&mut self) {
        for (d_nr, a_nr) in self.computed_defaults() {
            self.synth_upgrade_fill(d_nr, a_nr);
        }
    }

    /// Every field whose declared default the program computes, by definition and attribute.
    fn computed_defaults(&self) -> Vec<(u32, usize)> {
        let mut todo: Vec<(u32, usize)> = Vec::new();
        for d_nr in 0..self.data.definitions() {
            // An instance whose arguments still name a type variable is never a record a store
            // holds: a per-file build is handed one by a library's header.
            if !Self::has_upgrade_fills(&self.data, d_nr)
                || self.data.def(d_nr).known_type() == u16::MAX
                || self.data.is_open_instance(d_nr)
            {
                continue;
            }
            for (a_nr, a) in self.data.def(d_nr).attributes().iter().enumerate() {
                if a.constant
                    || matches!(a.value.unspan(), Value::Null)
                    || crate::typedef::fold_declared_default(&self.data, &a.value).is_some()
                {
                    continue;
                }
                todo.push((d_nr, a_nr));
            }
        }
        todo
    }

    /// One fill function — see [`Self::synth_upgrade_fills`].
    fn synth_upgrade_fill(&mut self, d_nr: u32, a_nr: usize) {
        let name = crate::upgrade_names::fill_name(&self.data, d_nr, a_nr);
        let key = format!("n_{name}");
        if self.data.def_nr(&key) != u32::MAX {
            return;
        }
        let pos = *self.data.def(d_nr).position();
        let f_nr = self.data.add_def(&key, &pos, DefType::Function);
        self.data.set_returned(f_nr, Type::Void);
        let self_tp = Type::Reference(d_nr, crate::data::Deps::none());
        let _ = self
            .data
            .add_attribute(&mut self.lexer, f_nr, "self", self_tp.clone());
        let mut vars = Function::new(&name, pos.file.as_str());
        let self_var = vars.add_variable(VarName::written("self"), &self_tp, &mut self.lexer);
        vars.become_argument(self_var);
        vars.defined(self_var);
        let outer_vars = std::mem::replace(&mut self.vars, vars);
        let outer_context = self.context;
        self.context = f_nr;
        let a_type = self.data.def(d_nr).attributes()[a_nr].typedef.clone();
        // An instance of a generic struct reads its own fields where its template's default
        // reads the template's (`Parser::TV_FIELD`), as a construction site's default does.
        let mut default = self.field_default_code(d_nr, a_nr);
        // The two shapes `object_init` treats apart, treated the same: a struct-enum unit
        // variant builds in a work-ref of its own, every other default reads `$` as the record.
        if let Some(own) = Self::variant_default_ref(&default) {
            let fresh = self.vars.work_refs(&a_type, &mut self.lexer);
            default = Self::rehome_variant_default(default, own, fresh, &Value::Var(self_var));
        } else {
            default = Self::replace_record_ref(default, &Value::Var(self_var));
        }
        if let Value::Call(d, args) = &default
            && args.len() < self.data.attributes(*d)
        {
            let (d, mut actual) = (*d, args.clone());
            let mut types = vec![Type::Unknown(0); actual.len()];
            self.add_defaults(d, &mut actual, &mut types);
            default = Value::Call(d, actual);
        }
        let write = self.set_field_no_check(d_nr, a_nr, 0, Value::Var(self_var), default);
        // `finish_body`, not a cascade's finish: a default that calls a function returning a
        // heap value takes a return buffer, a work-ref this body minted, and `finish_body` is
        // what declares the body's work-refs and work-texts at its entry.
        self.finish_body(v_block(vec![write], Type::Void, "block"), Type::Void);
        let built = std::mem::replace(&mut self.vars, outer_vars);
        self.data.set_body(f_nr, built);
        self.context = outer_context;
        self.data.def_used(f_nr);
    }

    /// `@FR-L-Upgrade-Routine`, @PLN196 step 9 — every `upgrade` routine the program wrote:
    /// `fn upgrade(from: Release, old: O, item: T)`, with `O` and `T` structs.  A store older
    /// than the program's release runs it on each record of `T` it converts.  Several, one
    /// per `T`, are an overload set.
    #[must_use]
    pub fn upgrade_routine_defs(data: &crate::data::Data) -> Vec<UpgradeRoutineDef> {
        // One routine is a plain function; several are an overload set, which joins its
        // members to `Release` as methods and is keyed by the bare name.
        let mut candidates = data.overload_routines("upgrade");
        let single = data.def_nr("n_upgrade");
        if single != u32::MAX && !candidates.contains(&single) {
            candidates.push(single);
        }
        let strukt = |t: &Type| match t.base() {
            Type::Reference(d, _) if data.def_type(*d) == DefType::Struct => Some(*d),
            _ => None,
        };
        let mut out = Vec::new();
        for r in candidates {
            let def = data.def(r);
            if def.def_type() != DefType::Function || !matches!(def.returned().base(), Type::Void) {
                continue;
            }
            let [from, old, item] = def.attributes() else {
                continue;
            };
            let (Some(version), Some(old), Some(item)) = (
                strukt(&from.typedef),
                strukt(&old.typedef),
                strukt(&item.typedef),
            ) else {
                continue;
            };
            let fields: Vec<&str> = data
                .def(version)
                .attributes()
                .iter()
                .filter(|a| !matches!(a.typedef.base(), Type::Routine(_)))
                .map(|a| a.name.as_str())
                .collect();
            if data.def(version).name() != "Release" || fields != ["major", "minor", "patch"] {
                continue;
            }
            out.push(UpgradeRoutineDef {
                routine: r,
                version,
                old,
                item,
            });
        }
        out
    }

    /// Each `upgrade` routine by the record type it converts, as the store layer takes them:
    /// the converter on a load, `loft layout upgrade`, and a live rebuild's world check.
    #[must_use]
    pub fn upgrade_routines(data: &crate::data::Data) -> crate::database::Routines {
        Self::upgrade_routine_defs(data)
            .into_iter()
            .map(|r| {
                let kt = |d: u32| data.def(d).known_type();
                (
                    kt(r.item),
                    crate::database::Routine {
                        old: kt(r.old),
                        version: kt(r.version),
                        name: crate::upgrade_names::routine_name(data, r.item),
                    },
                )
            })
            .collect()
    }

    /// Give each `upgrade` routine its wrapper ([`crate::upgrade_names::routine_name`]), which takes
    /// the three records as the drain and the host hand them over and calls the routine.
    pub(crate) fn synth_upgrade_routines(&mut self) {
        for r in Self::upgrade_routine_defs(&self.data) {
            self.synth_upgrade_routine(&r);
        }
    }

    fn synth_upgrade_routine(&mut self, r: &UpgradeRoutineDef) {
        let name = crate::upgrade_names::routine_name(&self.data, r.item);
        let key = format!("n_{name}");
        if self.data.def_nr(&key) != u32::MAX {
            return;
        }
        let pos = *self.data.def(r.routine).position();
        let f_nr = self.data.add_def(&key, &pos, DefType::Function);
        self.data.set_returned(f_nr, Type::Void);
        let params = [("from", r.version), ("old", r.old), ("item", r.item)]
            .map(|(n, d)| (n, Type::Reference(d, crate::data::Deps::none())));
        for (n, t) in &params {
            let _ = self.data.add_attribute(&mut self.lexer, f_nr, n, t.clone());
        }
        let mut vars = Function::new(&name, pos.file.as_str());
        let mut args = Vec::new();
        for (n, t) in &params {
            let v = vars.add_variable(VarName::written(n), t, &mut self.lexer);
            vars.become_argument(v);
            vars.defined(v);
            args.push(Value::Var(v));
        }
        let outer_vars = std::mem::replace(&mut self.vars, vars);
        let outer_context = self.context;
        self.context = f_nr;
        let call = Value::Call(r.routine, args);
        self.finish_body(v_block(vec![call], Type::Void, "block"), Type::Void);
        let built = std::mem::replace(&mut self.vars, outer_vars);
        self.data.set_body(f_nr, built);
        self.context = outer_context;
        self.data.def_used(f_nr);
        self.data.def_used(r.routine);
    }

    /// `fn __upgrade_register()`: tell the store layer each `upgrade` routine's types
    /// (`store_upgrade_routine`), so the converting load it precedes knows which records owe
    /// one.  `u32::MAX` when the program wrote none.
    fn synth_upgrade_register(&mut self) -> u32 {
        let routines = Self::upgrade_routine_defs(&self.data);
        if routines.is_empty() {
            return u32::MAX;
        }
        let native = self.data.def_nr("n_store_upgrade_routine");
        let pos = *self.data.def(self.data.def_nr("n_store_load")).position();
        let f_nr = self
            .data
            .add_made_def("n___upgrade_register", &pos, DefType::Function);
        self.data.set_returned(f_nr, Type::Void);
        let vars = Function::new("__upgrade_register", pos.file.as_str());
        let outer_vars = std::mem::replace(&mut self.vars, vars);
        let outer_context = self.context;
        self.context = f_nr;
        let tp = |d: u32| Value::Int(i32::from(self.data.def(d).known_type()));
        let body: Vec<Value> = routines
            .iter()
            .map(|r| Value::Call(native, vec![tp(r.item), tp(r.old), tp(r.version)]))
            .collect();
        self.finish_body(v_block(body, Type::Void, "block"), Type::Void);
        let built = std::mem::replace(&mut self.vars, outer_vars);
        self.data.set_body(f_nr, built);
        self.context = outer_context;
        self.data.def_used(f_nr);
        f_nr
    }

    /// @PLN196 step 8 — a `store_load` of a file written under an older layout converts it
    /// (open question 3) — as do the two URL loaders — and an
    /// added field whose default the program must compute is left owed
    /// (`Stores::owed_next`).  So every call of one of them is wrapped in
    /// `__upgrade_drain(call)`, which fills each owed field through its fill function
    /// ([`Self::synth_upgrade_fills`]) and then finishes the call (`Stores::owed_finish`).
    /// A program that calls none of them gets no drain.
    fn synth_upgrade_drain(&mut self) {
        // A default whose value the first pass could not read yet (`P.parse(…)`) was laid out as a
        // field with none.
        for (d_nr, a_nr) in self.computed_defaults() {
            let tp = self.data.def(d_nr).known_type();
            let name = self.data.attr_name(d_nr, a_nr);
            self.database.set_field_computed(tp, &name);
        }
        self.read_ahead();
        let loads: Vec<u32> = (0..self.data.definitions())
            .filter(|&d| {
                self.data.def_type(d) == DefType::Function
                    && crate::upgrade_names::is_loader(self.data.def(d))
            })
            .collect();
        if loads.is_empty() {
            return;
        }
        let mut drain = self.data.made_nr("n___upgrade_drain");
        let find = |data: &crate::data::Data, drain: u32| -> Vec<u32> {
            (0..data.definitions())
                .filter(|&d| d != drain && Self::calls_unwrapped(&data.body(d).code, &loads, drain))
                .collect()
        };
        let mut callers = find(&self.data, drain);
        // A function placed from a header has no code here: its file says whether it calls a
        // loader (`headers::Header::loads`), and its own build wraps the call.
        if callers.is_empty() && !self.data.loads_elsewhere {
            return;
        }
        if drain == u32::MAX {
            self.synth_upgrade_fills();
            self.synth_upgrade_routines();
            // A default may itself read a text or load a store.
            self.read_ahead();
            drain = self.synth_drain_fn();
            callers = find(&self.data, drain);
        }
        let mut register = self.data.made_nr("n___upgrade_register");
        if register == u32::MAX {
            register = self.synth_upgrade_register();
        }
        for d in callers {
            let mut code = std::mem::replace(&mut self.data.bodies[d as usize].code, Value::Null);
            Self::wrap_loads(&mut code, &loads, drain, register);
            self.data.bodies[d as usize].code = code;
        }
    }

    /// `@FR-F-Default-Field` — `text as T` and `T.parse(…)` where the text can leave out a field
    /// whose default the program computes: the read becomes a call the drain wraps, as a
    /// `store_load` is, and the cast answers the record it made
    /// (`Stores::parse_ahead`, `Stores::take_parsed`).
    ///
    /// ```text
    /// OpCastVectorFromText(if store_parse_ahead(t, <T>, checked) { "" } else { "" }, <T>, checked + 2)
    /// ```
    fn read_ahead(&mut self) {
        let (cast, json) = (
            self.data.def_nr("OpCastVectorFromText"),
            self.data.def_nr("n_struct_from_jsonvalue"),
        );
        if !self.database.any_computed() {
            return;
        }
        let asked = std::cell::RefCell::new(HashMap::new());
        let database = &self.database;
        let leaves = |t: u16| {
            *asked
                .borrow_mut()
                .entry(t)
                .or_insert_with(|| database.leaves_computed(t))
        };
        let ahead = [
            self.data.def_nr("n_store_parse_ahead"),
            self.data.def_nr("n_store_parse_ahead_json"),
        ];
        let owes = |v: &Value| match v {
            Value::Call(d, args) if *d == cast || *d == json => {
                matches!(args.get(1).map(Value::unspan), Some(Value::Int(t))
                    if u16::try_from(*t).is_ok_and(leaves))
                    && !matches!(args.get(2).map(Value::unspan), Some(Value::Int(c)) if c & 2 != 0)
            }
            _ => false,
        };
        for d in 0..self.data.definitions() as usize {
            if !self.data.bodies[d].code.any_node(&mut |v| owes(v)) {
                continue;
            }
            let mut code = std::mem::replace(&mut self.data.bodies[d].code, Value::Null);
            Self::cast_after_read(&mut code, &owes, cast, ahead);
            self.data.bodies[d].code = code;
        }
    }

    fn cast_after_read(v: &mut Value, owes: &impl Fn(&Value) -> bool, cast: u32, ahead: [u32; 2]) {
        v.for_each_child_mut(&mut |c| Self::cast_after_read(c, owes, cast, ahead));
        if !owes(v) {
            return;
        }
        let Value::Call(d, args) = v else { return };
        let mut args = std::mem::take(args);
        let tp = args[1].clone();
        let checked = matches!(args.get(2).map(Value::unspan), Some(Value::Int(1)));
        let read = if *d == cast {
            args[2] = Value::Boolean(checked);
            Value::Call(ahead[0], args)
        } else {
            Value::Call(ahead[1], args)
        };
        let none = || Value::Text(String::new());
        *v = Value::Call(
            cast,
            vec![
                v_if(read, none(), none()),
                tp,
                Value::Int(2 + i32::from(checked)),
            ],
        );
    }

    /// Does `v` call one of `loads` outside a `drain` call?
    fn calls_unwrapped(v: &Value, loads: &[u32], drain: u32) -> bool {
        match v {
            Value::Call(d, _) if *d == drain => false,
            Value::Call(d, _) if loads.contains(d) => true,
            _ => {
                let mut found = false;
                v.for_each_child(&mut |c| found |= Self::calls_unwrapped(c, loads, drain));
                found
            }
        }
    }

    /// Wrap every call of one of `loads` in `v` that is not wrapped yet in `drain(call)`, or,
    /// when the program wrote `upgrade` routines, in `drain({register(); call})`.
    fn wrap_loads(v: &mut Value, loads: &[u32], drain: u32, register: u32) {
        match v {
            Value::Call(d, _) if *d == drain => {}
            Value::Call(d, args) if loads.contains(d) => {
                for a in args.iter_mut() {
                    Self::wrap_loads(a, loads, drain, register);
                }
                let call = std::mem::replace(v, Value::Null);
                let arg = if register == u32::MAX {
                    call
                } else {
                    v_block(
                        vec![Value::Call(register, Vec::new()), call],
                        Type::Boolean,
                        "block",
                    )
                };
                *v = Value::Call(drain, vec![arg]);
            }
            _ => v.for_each_child_mut(&mut |c| Self::wrap_loads(c, loads, drain, register)),
        }
    }

    /// `fn __upgrade_drain(ok: boolean) -> boolean`: take each owed fill and call the fill
    /// function its key names, then finish the call it follows.
    ///
    /// ```text
    /// loop {
    ///   k = store_upgrade_owed_next();
    ///   if k < 0 { break }
    ///   if k == <key of T.f> { __fill_T__f(store_upgrade_owed_record()) } else if …
    /// }
    /// if store_upgrade_owed_finish() { ok } else { false }
    /// ```
    fn synth_drain_fn(&mut self) -> u32 {
        let natives = [
            "n_store_upgrade_owed_next",
            "n_store_upgrade_owed_record",
            "n_store_upgrade_owed_finish",
        ]
        .map(|n| self.data.def_nr(n));
        let [next, record, finish] = natives;
        let pos = *self.data.def(self.data.def_nr("n_store_load")).position();
        let f_nr = self
            .data
            .add_made_def("n___upgrade_drain", &pos, DefType::Function);
        self.data.set_returned(f_nr, Type::Boolean);
        let _ = self
            .data
            .add_attribute(&mut self.lexer, f_nr, "ok", Type::Boolean);
        let mut vars = Function::new("__upgrade_drain", pos.file.as_str());
        let ok = vars.add_variable(VarName::written("ok"), &Type::Boolean, &mut self.lexer);
        vars.become_argument(ok);
        let k = vars.add_variable(VarName::written("k"), &crate::data::I64, &mut self.lexer);
        vars.defined(k);
        let outer_vars = std::mem::replace(&mut self.vars, vars);
        let outer_context = self.context;
        self.context = f_nr;
        // Every fill, by the key the converter owes it under (`database::owed_key`).
        let mut arms = Value::Null;
        for (key, fill) in self.upgrade_fill_keys().into_iter().rev() {
            let lit = i32::try_from(key).map_or(Value::Long(key), Value::Int);
            let test = self.cl("OpEqInt", &[Value::Var(k), lit]);
            let call = Value::Call(fill, vec![Value::Call(record, Vec::new())]);
            arms = v_if(test, call, arms);
        }
        // Every routine, by `database::routine_key`: its release, its old fields, its record.
        let (owed_from, owed_old) = (
            self.data.def_nr("n_store_upgrade_owed_from"),
            self.data.def_nr("n_store_upgrade_owed_old"),
        );
        for r in Self::upgrade_routine_defs(&self.data) {
            let wrapper = self.data.def_nr(&format!(
                "n_{}",
                crate::upgrade_names::routine_name(&self.data, r.item)
            ));
            let key = crate::database::routine_key(self.data.def(r.item).known_type());
            let lit = i32::try_from(key).map_or(Value::Long(key), Value::Int);
            let test = self.cl("OpEqInt", &[Value::Var(k), lit]);
            let call = Value::Call(
                wrapper,
                vec![
                    Value::Call(owed_from, Vec::new()),
                    Value::Call(owed_old, Vec::new()),
                    Value::Call(record, Vec::new()),
                ],
            );
            arms = v_if(test, call, arms);
        }
        let done = self.cl("OpLtInt", &[Value::Var(k), Value::Int(0)]);
        let step = vec![
            crate::data::v_set(k, Value::Call(next, Vec::new())),
            v_if(done, Value::Break(0), Value::Null),
            arms,
        ];
        let body = vec![
            crate::data::v_loop(step, "upgrade drain"),
            v_if(
                Value::Call(finish, Vec::new()),
                Value::Var(ok),
                Value::Boolean(false),
            ),
        ];
        self.finish_body(v_block(body, Type::Boolean, "block"), Type::Boolean);
        let built = std::mem::replace(&mut self.vars, outer_vars);
        self.data.set_body(f_nr, built);
        self.context = outer_context;
        self.data.def_used(f_nr);
        f_nr
    }

    /// Each fill function [`Self::synth_upgrade_fills`] made, with the key the converter owes
    /// its field under: the record's type and the field's position in it.
    fn upgrade_fill_keys(&self) -> Vec<(i64, u32)> {
        let mut keys = Vec::new();
        for d_nr in 0..self.data.definitions() {
            let kt = self.data.def(d_nr).known_type();
            if !Self::has_upgrade_fills(&self.data, d_nr) || kt == u16::MAX {
                continue;
            }
            let (crate::database::Parts::Struct(fields)
            | crate::database::Parts::EnumValue(_, fields)) =
                &self.database.types[kt as usize].parts
            else {
                continue;
            };
            for a_nr in 0..self.data.def(d_nr).attributes().len() {
                let fill = self.data.def_nr(&format!(
                    "n_{}",
                    crate::upgrade_names::fill_name(&self.data, d_nr, a_nr)
                ));
                let name = &self.data.def(d_nr).attributes()[a_nr].name;
                if fill == u32::MAX {
                    continue;
                }
                if let Some(i) = fields.iter().position(|f| &f.name == name) {
                    keys.push((crate::database::owed_key(kt, i as u16), fill));
                }
            }
        }
        keys
    }

    /// The `self` parameter type of a type's cascade — a struct-enum carries its
    /// discriminator, so its cascade must be typed as the ENUM and not as a bare record.
    fn cascade_self_type(&self, t: u32) -> Type {
        match self.data.def_type(t) {
            DefType::Enum => Type::Enum(t, true, crate::data::Deps::none()),
            // D-heap-13 — a COLLECTION's cascade takes the collection itself, so the call
            // names no wrapper record: a `vector<T>` binding's address IS the wrapper's on
            // native and is not on the interpreter (`@1,8` against `@1,12`), and one IR has
            // to serve both.
            DefType::Vector => self.data.def(t).returned().without_deps(),
            _ => Type::Reference(t, crate::data::Deps::none()),
        }
    }

    /// @PLN139 stage D — the variants of `e_nr` that own a droppable, each with the
    /// DISCRIMINATOR value that selects it: the 1-based position of the variant's name in
    /// the enum's attribute list, the same numbering `fill_database` writes at construction.
    ///
    /// A variant with nothing to release gets no arm at all, so a unit-only enum synthesizes
    /// no cascade and an enum with one droppable variant tests once rather than per variant.
    fn cascade_variants(&self, e_nr: u32) -> Vec<(u32, i32)> {
        self.cascade_variants_for(Hook::Drop, e_nr)
    }

    /// `@FR-H-Drop`, `@FR-L-CapOwn` — does a struct or an enum variant own something its drop
    /// cascade releases: a droppable field, a vector, a shared or keyed collection, a capture
    /// slot, or a fn field's closure record?  The one test both for giving the record a
    /// cascade and for an enum dispatching to the variant's (loft#2873).
    fn record_releases_members(&self, d_nr: u32) -> bool {
        self.data.def(d_nr).known_type() != u16::MAX
            && (!self.cascade_fields(d_nr).is_empty()
                || !self.cascade_vectors(d_nr).is_empty()
                || !self.cascade_shared_vectors(d_nr).is_empty()
                || !self.cascade_keyed(d_nr).is_empty()
                || !self.cascade_captures(d_nr).is_empty()
                || !self.cascade_fn_fields(d_nr).is_empty())
    }

    /// [`Self::cascade_variants`] for either hook.
    fn cascade_variants_for(&self, hook: Hook, e_nr: u32) -> Vec<(u32, i32)> {
        let mut out = Vec::new();
        for v in self.data.children_of(e_nr) {
            if self.data.def_type(v) != DefType::EnumValue
                || self.data.def(v).known_type() == u16::MAX
            {
                continue;
            }
            // A variant is dispatched to exactly when it has a cascade of its own: for a drop,
            // the test that selects the variant's cascade (a fn field's closure record counts
            // as a droppable field does, loft#2873).  `LOFT_NO_VARIANT_RELEASES_MEMBERS=1`
            // dispatches only to a variant with a droppable field or vector, which leaks what a
            // variant's closure captured: the switch the store records' checker is held to.
            let releases = match hook {
                Hook::Drop
                    if !crate::env_once!(
                        std::env::var_os("LOFT_NO_VARIANT_RELEASES_MEMBERS").is_some()
                    ) =>
                {
                    self.record_releases_members(v)
                }
                Hook::Drop | Hook::Copy => {
                    !self.cascade_fields_for(hook, v).is_empty()
                        || !self.cascade_vectors_for(hook, v).is_empty()
                }
            };
            if !releases {
                continue;
            }
            let vname = self.data.def(v).name().to_string();
            let Some(idx) = self
                .data
                .def(e_nr)
                .attributes()
                .iter()
                .position(|a| a.name == vname)
            else {
                continue;
            };
            out.push((v, i32::try_from(idx).unwrap_or(0) + 1));
        }
        out
    }

    /// Build the body of an ENUM's cascade: read the discriminator once, then release
    /// through the variant that is actually present.
    ///
    /// The variant's own cascade does the releasing, so this function is pure dispatch and a
    /// payload's nesting needs no special case here. `self` is a reference to the variant
    /// RECORD (the discriminator sits at its head), which is why the arm can hand `self`
    /// straight to a cascade whose parameter is typed as that variant.
    fn fill_enum_drop_cascade(&mut self, t: u32, c_nr: u32) {
        self.fill_enum_cascade(Hook::Drop, t, c_nr);
    }

    /// The enum cascade for either hook: the type's own hook, then the present variant's.
    fn fill_enum_cascade(&mut self, hook: Hook, t: u32, c_nr: u32) {
        let variants = self.cascade_variants_for(hook, t);
        let Some(&(first, _)) = variants.first() else {
            return;
        };
        let disc_pos = self
            .database
            .position(self.data.def(first).known_type(), "enum");
        let name = self.hook_cascade_name(hook, t);
        let file = self.data.def(t).position().file;
        let mut vars = Function::new(&name, file.as_str());
        let self_tp = self.cascade_self_type(t);
        let self_var = vars.add_variable(VarName::written("self"), &self_tp, &mut self.lexer);
        vars.become_argument(self_var);
        vars.defined(self_var);
        let outer_vars = std::mem::replace(&mut self.vars, vars);
        let outer_context = self.context;
        self.context = c_nr;

        let mut ops: Vec<Value> = Vec::new();
        let own = self.hook_own_nr(hook, t);
        if own != u32::MAX {
            ops.push(Value::Call(own, vec![Value::Var(self_var)]));
        }
        let get_enum = self.cl(
            "OpGetEnum",
            &[Value::Var(self_var), Value::Int(i32::from(disc_pos))],
        );
        let disc = self.cl("OpConvIntFromEnum", &[get_enum]);
        for (v, number) in variants {
            let target = self.hook_cascade_nr(hook, v);
            if target == u32::MAX {
                continue;
            }
            let test = self.cl("OpEqInt", &[disc.clone(), Value::Int(number)]);
            ops.push(v_if(
                test,
                Value::Call(target, vec![Value::Var(self_var)]),
                Value::Null,
            ));
        }

        let body = v_block(
            ops,
            Type::Void,
            match hook {
                Hook::Drop => "drop_cascade_enum",
                Hook::Copy => "copy_cascade_enum",
            },
        );
        let built = std::mem::replace(&mut self.vars, outer_vars);
        self.context = outer_context;
        self.data.bodies[c_nr as usize].code = body;
        self.data.set_body(c_nr, built);
        self.data.def_used(c_nr);
    }

    /// The definition an inline FIELD releases through, and the type to READ the field as.
    ///
    /// One home for the question [`Self::cascade_fields`] asks, because a field's declared
    /// type and the record its cascade must run on are not always the same spelling. Keeping
    /// it here is what makes the walk agree with [`Data::type_owns_droppable`]: that predicate
    /// decides *whether* a type owns a droppable and this decides *how to reach it*, so a
    /// member kind the predicate follows and this one does not is a type that answers "yes, I
    /// own a resource" and then releases nothing.
    ///
    /// `None` for a member that is not an inline sub-record: a collection field is
    /// [`Self::cascade_vectors`], a scalar owns nothing, and a `&τ` field is a LINK — the
    /// source frees the store (`@FR-B-Ref-Alias`), so releasing through it here would release
    /// what another owner still holds.
    ///
    /// `@FR-H-Drop` — a container's death releases what it holds, through the cascade.
    fn cascade_field_target(&self, tp: &Type) -> Option<(u32, Type)> {
        match tp {
            // `τ?` is a nullability bit over the same runtime shape (`@FR-N-Shape`), so the
            // wrapper is peeled here rather than at the call site: this answers for the type
            // it is handed, whichever spelling that is.
            Type::Optional(inner) => self.cascade_field_target(inner),
            // A dense inline sub-record, whose offset is the whole of what releasing it needs.
            Type::Reference(fd, _) => Some((*fd, tp.clone())),
            // A struct-enum releases through whichever variant it currently holds, so the read
            // keeps the ENUM spelling: `fill_enum_drop_cascade`'s body tests the discriminator
            // before it reaches a payload. This is also how a nullable struct field arrives —
            // `typedef::synth_nullable_struct_fields` rewrites `f: S?` to
            // `Enum(__nullable<S>, true)` — so absence is a variant with nothing to release
            // rather than a case this has to test for.
            Type::Enum(ed, true, _) => Some((*ed, tp.clone())),
            // `@FR-L-Tuple` makes a tuple a synthetic struct stored inline, so it is
            // released exactly as a nested struct field is: through `__tuple<…>`'s own cascade,
            // reached by a reference to the record at the field's offset. The lookup is the
            // read-only one — a shape that was never registered has no cascade to call either.
            Type::Tuple(_) => {
                let td = self.data.type_def_nr(tp);
                (td != u32::MAX).then(|| (td, Type::Reference(td, crate::data::Deps::none())))
            }
            // A generator handle (loft#1585) is released through a reference to its SLOT, the
            // way an inline record is, so `t_8iterator_OpDropAll` reads the handle out of it.
            Type::Iterator(..) => {
                let it = self.data.iterator_def();
                (it != u32::MAX).then(|| (it, Type::Reference(it, crate::data::Deps::none())))
            }
            _ => None,
        }
    }

    /// The DIRECT struct fields a stage-B cascade releases: `(byte offset, read type, field
    /// definition, out of line)` for each field whose own type owns a droppable, in declaration
    /// order.  An out-of-line field (`@FR-L-OutOfLine`: a nullable member on a size cycle, the
    /// record's own type included) holds the number of a child record, read through
    /// `out_of_line_read`; every other field holds its record in line at the offset.
    ///
    /// The inline sub-record kinds are [`Self::cascade_field_target`]'s; a collection field is
    /// stage E ([`Self::cascade_vectors`]). Between them they cover every member
    /// [`Data::type_owns_droppable`] follows, so `synth_drop_cascades` never declares a cascade
    /// it cannot fully fill — and never skips one it owed.
    fn cascade_fields(&self, d_nr: u32) -> Vec<(u16, Type, u32, bool)> {
        self.cascade_fields_for(Hook::Drop, d_nr)
    }

    /// [`Self::cascade_fields`] for either hook: the fields whose type `hook` reaches.
    fn cascade_fields_for(&self, hook: Hook, d_nr: u32) -> Vec<(u16, Type, u32, bool)> {
        let kt = self.data.def(d_nr).known_type();
        let mut out = Vec::new();
        for a_nr in 0..self.data.def(d_nr).attributes().len() {
            let a = &self.data.def(d_nr).attributes()[a_nr];
            // `@FR-L-CapOwn` — a closure record's OWNER slot (`add_capture_owner_slots`) is hidden
            // and holds the capture's whole record where the record owns it, so its DROP hooks
            // run here as a capture's do; a copy never duplicates what it owns.  Where it owns
            // nothing the scope pass strips the walk.
            let owner_of = a
                .name
                .strip_suffix("__own")
                .filter(|base| self.data.attr(d_nr, base) != usize::MAX);
            let owner_slot = owner_of.is_some();
            if a.hidden && !(owner_slot && matches!(hook, Hook::Drop)) {
                continue;
            }
            // A shared VECTOR parameter's owner slot (@C180) holds the store the caller handed
            // over, whose root is the caller's record, not an element: its elements' hooks are
            // `cascade_shared_vectors`' walk over the capture, and the slot itself is only freed.
            if owner_of.is_some_and(|base| {
                self.data
                    .closure_shared_vectors
                    .contains_key(&(d_nr, base.to_string()))
            }) {
                continue;
            }
            let Some((fd, read_tp)) = self.cascade_field_target(&a.typedef) else {
                continue;
            };
            // What another file's closure captured is released by the record's own release, which
            // the process that reads every file writes.
            if self.data.def(fd).label().starts_with(STAND_IN) {
                continue;
            }
            // A shared VECTOR capture wears its element's `Reference` spelling; it is walked by
            // `cascade_shared_vectors`, never released as one record.
            if self
                .data
                .closure_shared_vectors
                .contains_key(&(d_nr, self.data.attr_name(d_nr, a_nr)))
            {
                continue;
            }
            // A member of the record's own type, or of a type that reaches it, is out of line
            // (an inline one is refused as a size cycle), so the cascade follows it like any
            // other member: `@FR-H-Drop` runs every member's hooks, a child of its own type too.
            if !self.hook_wants_def(hook, fd) {
                continue;
            }
            let name = self.data.attr_name(d_nr, a_nr);
            let off = self.database.position(kt, &name);
            if off == u16::MAX {
                continue; // not laid out in this record — nothing to reach
            }
            out.push((off, read_tp, fd, self.data.field_is_out_of_line(d_nr, a_nr)));
        }
        out
    }

    /// @PLN139 stage E — the COLLECTION fields a cascade releases element by element:
    /// `(byte offset, vector type, element type, element definition)`.
    ///
    /// Owning a collection of droppables is owning the droppables, so the container's death
    /// releases every element. Only `Vector` — the keyed collections (`hash`/`sorted`/…) share
    /// their records with the collections they are indexed from, so releasing through one
    /// would release somebody else's element; they need the ownership question answered first
    /// and are deliberately out of stage E.
    fn cascade_vectors(&self, d_nr: u32) -> Vec<(u16, Type, Type, u32)> {
        self.cascade_vectors_for(Hook::Drop, d_nr)
    }

    /// [`Self::cascade_vectors`] for either hook.
    fn cascade_vectors_for(&self, hook: Hook, d_nr: u32) -> Vec<(u16, Type, Type, u32)> {
        let kt = self.data.def(d_nr).known_type();
        let mut out = Vec::new();
        for a_nr in 0..self.data.def(d_nr).attributes().len() {
            let a = &self.data.def(d_nr).attributes()[a_nr];
            if a.hidden {
                continue;
            }
            let Type::Vector(elm, _) = a.typedef.base() else {
                continue;
            };
            let Some((elm, ed)) = self.cascade_element_for(hook, (**elm).clone()) else {
                continue;
            };
            if !self.hook_wants_type(hook, &elm) {
                continue;
            }
            let name = self.data.attr_name(d_nr, a_nr);
            let off = self.database.position(kt, &name);
            if off == u16::MAX {
                continue;
            }
            out.push((off, a.typedef.base().clone(), elm, ed));
        }
        out
    }

    /// `@FR-L-CapOwn` — a CLOSURE record's captures that hold a STORE: the byte offset of
    /// each 12-byte `DbRef` slot a struct, collection or boxed-scalar capture is shared
    /// through (`closure_attr_type`, a `Reference` with the share marker).  The record's
    /// cascade RELEASES each one; the scope pass then removes the release of every capture
    /// the record only BORROWS (`strip_borrowed_capture_walk`), so the cascade releases
    /// exactly what the record adopted.  A generator handle is not one: its frame is given
    /// back by its own hook (`@FR-G-Hold`).
    /// `@FR-L-CapOwn` — a struct's fn FIELDS whose closure record has something to release:
    /// `(byte offset of the field's child record, closure record)`.  The record is built in
    /// the host's own store (`OpChildRec`, `@FR-L-Escape`), so it lives and dies with the host and
    /// the host's cascade runs the record's.  One lambda per field (`assigned_lambda_d_nr`),
    /// so the record's type is known here.
    ///
    /// @C75 — the struct owns what its closures adopted: its drop cascade releases their records.
    pub(crate) fn cascade_fn_fields(&self, d_nr: u32) -> Vec<(u16, u32)> {
        let def = self.data.def(d_nr);
        if def.label().starts_with("__closure_") {
            return Vec::new();
        }
        let kt = def.known_type();
        if kt == u16::MAX {
            return Vec::new();
        }
        let mut out = Vec::new();
        for a in def.attributes() {
            let Some(record) = self.data.fn_field_record(a) else {
                continue;
            };
            let off = self
                .database
                .position(kt, &format!("{}__closure_rec", a.name));
            if off != u16::MAX {
                out.push((off, record));
            }
        }
        out
    }

    pub(crate) fn cascade_captures(&self, d_nr: u32) -> Vec<u16> {
        self.cascade_captures_held(d_nr)
            .into_iter()
            .map(|(off, _, _)| off)
            .collect()
    }

    /// [`Self::cascade_captures`] with the definition each slot's store holds.
    fn cascade_captures_held(&self, d_nr: u32) -> Vec<(u16, u32, String)> {
        let def = self.data.def(d_nr);
        if def.def_type != DefType::Struct || !def.label().starts_with("__closure_") {
            return Vec::new();
        }
        let kt = def.known_type();
        if kt == u16::MAX {
            return Vec::new();
        }
        let mut out = Vec::new();
        for a in def.attributes() {
            if let Type::Reference(held, deps) = a.typedef.base()
                && !deps.is_empty()
            {
                let off = self.database.position(kt, &a.name);
                if off != u16::MAX {
                    out.push((off, *held, a.name.clone()));
                }
            }
        }
        out
    }

    /// A CLOSURE record's shared vector captures (loft#1606): `(byte offset, vector type,
    /// element type, element definition)` for each attribute [`Data::closure_shared_vectors`]
    /// names whose elements own a droppable.  The attribute holds the captured vector's own
    /// `DbRef`, so the walk reads it with `OpGetDbRef` where [`Self::cascade_vectors`] reads an
    /// inline field.
    fn cascade_shared_vectors(&self, d_nr: u32) -> Vec<(u16, Type, Type, u32)> {
        let kt = self.data.def(d_nr).known_type();
        let mut out = Vec::new();
        for a_nr in 0..self.data.def(d_nr).attributes().len() {
            let name = self.data.attr_name(d_nr, a_nr);
            let Some(vec_tp) = self.data.closure_shared_vectors.get(&(d_nr, name.clone())) else {
                continue;
            };
            let Type::Vector(elm, _) = vec_tp.base() else {
                continue;
            };
            let Some((elm, ed)) = self.cascade_element((**elm).clone()) else {
                continue;
            };
            if !self.data.type_owns_droppable_anywhere(&elm) {
                continue;
            }
            let off = self.database.position(kt, &name);
            if off == u16::MAX {
                continue;
            }
            out.push((off, vec_tp.clone(), elm, ed));
        }
        out
    }

    /// The per-element release loop for one collection field — see [`Self::cascade_vectors`].
    ///
    /// Shaped check-then-read rather than the read-then-check a `for` loop lowers to, because
    /// there is no user body that could shrink the vector mid-walk: a drop receives only
    /// `self`. The length is still re-read each iteration rather than hoisted, so the loop
    /// cannot outrun a vector that changed under it.
    ///
    /// The element variable is `skip_free`: it is a VIEW into the container's own storage, and
    /// the container's cascade runs immediately before the free that releases that storage.
    /// Freeing it here would release the container's block one element at a time.
    /// The walk a cascade runs over one collection: `field` is the collection itself — a
    /// vector FIELD of the record for a struct's cascade, and `self` for a collection's own
    /// (D-heap-13).  Taking the value rather than an offset is what lets the two share this
    /// body: a collection cascade has no record to offset from.
    fn drop_elements_loop(
        &mut self,
        field: &Value,
        idx: usize,
        elem_tp: &Type,
        target: u32,
    ) -> Value {
        self.elements_loop_from(field, idx, elem_tp, target, Value::Int(0), None)
    }

    /// [`Self::drop_elements_loop`] from element `start` on — the copy tail's walk.  With `at`
    /// (an except cascade's argument), the element whose reference equals `at` is skipped: a
    /// closure took the store over through that element and runs its hooks itself.
    fn elements_loop_from(
        &mut self,
        field: &Value,
        idx: usize,
        elem_tp: &Type,
        target: u32,
        start: Value,
        at: Option<u16>,
    ) -> Value {
        let int_tp = self
            .data
            .def(self.data.def_nr("integer"))
            .returned()
            .clone();
        let i_var = self.vars.add_variable(
            VarName::made(&format!("__dc_i{idx}")),
            &int_tp,
            &mut self.lexer,
        );
        let e_var = self.vars.add_variable(
            VarName::made(&format!("__dc_e{idx}")),
            elem_tp,
            &mut self.lexer,
        );
        self.vars.set_skip_free(e_var);
        let len = self.cl("OpLengthVector", std::slice::from_ref(field));
        let past_end = self.cl("OpLeInt", &[len, Value::Var(i_var)]);
        let stride = self.vector_elem_iter_stride(elem_tp);
        let vec_def = self.data.type_def_nr(elem_tp);
        let db_tp = self.data.def(vec_def).known_type();
        let read = if self.database.is_linked(db_tp) {
            self.cl("OpVectorRefNullable", &[field.clone(), Value::Var(i_var)])
        } else {
            self.cl(
                "OpGetVectorNullable",
                &[
                    field.clone(),
                    Value::Int(i32::from(stride)),
                    Value::Var(i_var),
                ],
            )
        };
        let live = self.cl("OpConvBoolFromRef", &[Value::Var(e_var)]);
        let step = self.cl("OpAddInt", &[Value::Var(i_var), Value::Int(1)]);
        let mut release = Value::Call(target, vec![Value::Var(e_var)]);
        if let Some(at) = at {
            let taken = self.cl("OpEqRef", &[Value::Var(e_var), Value::Var(at)]);
            release = v_if(taken, Value::Null, release);
        }

        let body = vec![
            v_if(
                past_end,
                v_block(vec![Value::Break(0)], Type::Void, "break"),
                Value::Null,
            ),
            crate::data::v_set(e_var, read),
            v_if(live, release, Value::Null),
            crate::data::v_set(i_var, step),
        ];
        v_block(
            vec![
                crate::data::v_set(i_var, start),
                crate::data::v_loop(body, "drop_elements"),
            ],
            Type::Void,
            "drop_elements_block",
        )
    }

    /// `@FR-H-Drop` / D-heap-13 — the element type of the `vector<T>` def `d_nr`, when that element owns a
    /// droppable and so gives the collection something to release.  `None` for every other
    /// def, which is what keeps a `vector<integer>` from earning a cascade.
    fn collection_elem_cascade(&self, d_nr: u32) -> Option<(Type, u32)> {
        self.collection_elem_cascade_for(Hook::Drop, d_nr)
    }

    /// [`Self::collection_elem_cascade`] for either hook.
    fn collection_elem_cascade_for(&self, hook: Hook, d_nr: u32) -> Option<(Type, u32)> {
        let Type::Vector(elm, _) = self.data.def(d_nr).returned().base() else {
            return None;
        };
        let (elm, ed) = self.cascade_element_for(hook, (**elm).clone())?;
        self.hook_wants_type(hook, &elm).then_some((elm, ed))
    }

    /// loft#1601 — the KEYED collection fields of `d_nr` whose records hold a generator, as
    /// (offset, field type): the struct's death runs each one's frames walk.
    fn cascade_keyed(&self, d_nr: u32) -> Vec<(u16, Type)> {
        let kt = self.data.def(d_nr).known_type();
        let mut out = Vec::new();
        for a_nr in 0..self.data.def(d_nr).attributes().len() {
            let a = &self.data.def(d_nr).attributes()[a_nr];
            if a.hidden || !self.data.keyed_holds_generator(&a.typedef) {
                continue;
            }
            let name = self.data.attr_name(d_nr, a_nr);
            let off = self.database.position(kt, &name);
            if off != u16::MAX {
                out.push((off, a.typedef.base().without_deps()));
            }
        }
        out
    }

    /// Every keyed collection type the program holds a generator in (loft#1601) — a record's
    /// field or a function's local — once each, in definition order.
    fn keyed_generator_types(&self) -> Vec<Type> {
        let mut out: Vec<Type> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut take = |data: &crate::data::Data, tp: &Type, out: &mut Vec<Type>| {
            if data.keyed_holds_generator(tp) && seen.insert(data.keyed_frames_name(tp)) {
                out.push(tp.base().without_deps());
            }
        };
        for d_nr in 0..self.data.definitions() {
            let def = self.data.def(d_nr);
            let def_body = self.data.body(d_nr);
            for a in def.attributes() {
                take(&self.data, &a.typedef, &mut out);
            }
            if matches!(def.def_type, DefType::Function) {
                for v in 0..def_body.variables.count() {
                    take(&self.data, def_body.variables.tp(v), &mut out);
                }
            }
        }
        out
    }

    /// The body of a keyed collection type's frames walk (loft#1601): `self` is the
    /// collection, and each record releases the generator frames it holds.
    fn fill_keyed_frames(&mut self, w_nr: u32, tp: &Type) {
        let name = self.data.def(w_nr).name.clone();
        let file = self.data.def(w_nr).position().file;
        let mut vars = Function::new(&name, file.as_str());
        let self_var = vars.add_variable(VarName::written("self"), tp, &mut self.lexer);
        vars.become_argument(self_var);
        vars.defined(self_var);
        let outer_vars = std::mem::replace(&mut self.vars, vars);
        let outer_context = self.context;
        self.context = w_nr;
        let mut ops = Vec::new();
        if !self.keyed_frame_release(&Value::Var(self_var), tp, &mut ops) {
            ops.clear();
        }
        self.finish_drop_cascade(w_nr, ops, outer_vars, outer_context);
    }

    /// A collection element a cascade walks: the type its per-element read takes and the
    /// definition whose cascade releases it.  A record or struct-enum element is its own; a
    /// generator handle (loft#1585) is read as a reference to its SLOT and released by
    /// `t_8iterator_OpDropAll`.
    fn cascade_element(&self, elm: Type) -> Option<(Type, u32)> {
        self.cascade_element_for(Hook::Drop, elm)
    }

    /// [`Self::cascade_element`] for either hook.  A generator handle has no copy — a copy that
    /// reaches one is refused (`@FR-H-Copy-Refuse`) — so the copy cascade never walks one.
    fn cascade_element_for(&self, hook: Hook, elm: Type) -> Option<(Type, u32)> {
        match elm.base() {
            Type::Iterator(..) | Type::Tuple(_) if hook == Hook::Copy => None,
            Type::Reference(ed, _) | Type::Enum(ed, true, _) => {
                let ed = *ed;
                Some((elm, ed))
            }
            Type::Iterator(..) => {
                let it = self.data.iterator_def();
                (it != u32::MAX).then(|| (Type::Reference(it, crate::data::Deps::none()), it))
            }
            // A tuple element is the record of its members: what they own — a record with a hook,
            // a generator handle (loft#1585) — is released through that record's cascade.
            // `LOFT_NO_TUPLE_ELEMENT_CASCADE=1` releases a tuple of handles alone.
            Type::Tuple(elems)
                if !crate::env_once!(
                    std::env::var_os("LOFT_NO_TUPLE_ELEMENT_CASCADE").is_some()
                ) || elems.iter().any(|e| matches!(e.base(), Type::Iterator(..)))
                    && elems.iter().all(|e| {
                        matches!(e.base(), Type::Iterator(..))
                            || !self.data.type_owns_droppable_anywhere(e)
                    }) =>
            {
                let td = self.data.type_def_nr(&elm);
                (td != u32::MAX).then(|| (Type::Reference(td, crate::data::Deps::none()), td))
            }
            // A VECTOR element (@FR-H-Drop): released through its own collection's cascade —
            // the `vector<T>` def's walk of its elements — read as the vector the element's
            // slot holds, as `v[i]` reads it.  A vector of vectors released nothing.
            Type::Vector(inner, _) if self.hook_wants_type(hook, inner) => {
                let cd = self.data.collection_def_nr(inner);
                (cd != u32::MAX).then(|| (elm.clone(), cd))
            }
            _ => None,
        }
    }

    /// The body of `t_8iterator_OpDropAll(self)` — loft#1585, @FR-G-Hold: `self` is the SLOT a record
    /// field or a collection element keeps a generator handle in, and the release frees the
    /// generator that handle names (`OpFreeRef` routes a handle to its coroutine).  A slot
    /// holding the null handle frees nothing.
    fn fill_handle_release(&mut self, t: u32, c_nr: u32) {
        let name = Self::drop_cascade_name(&self.data, t);
        let file = self.data.def(t).position().file;
        let mut vars = Function::new(&name, file.as_str());
        let self_tp = self.cascade_self_type(t);
        let self_var = vars.add_variable(VarName::written("self"), &self_tp, &mut self.lexer);
        vars.become_argument(self_var);
        vars.defined(self_var);
        let outer_vars = std::mem::replace(&mut self.vars, vars);
        let outer_context = self.context;
        self.context = c_nr;
        let handle = self.cl("OpGetDbRef", &[Value::Var(self_var), Value::Int(0)]);
        let ops = vec![self.cl("OpFreeRef", &[handle])];
        self.finish_drop_cascade(c_nr, ops, outer_vars, outer_context);
    }

    /// Build the body of the cascade declared for `t` — see [`Self::synth_drop_cascades`].
    /// With `except`, the body of `t`'s `OpDropAllExcept(self, skip, depth, at)`
    /// ([`Data::drop_cascade_except_nr`](crate::data::Data::drop_cascade_except_nr)): the same
    /// releases, less the member the path names ([`Self::skip_member`]), and an embedded
    /// record the path runs through released by its own except cascade.
    fn fill_drop_cascade(&mut self, t: u32, c_nr: u32, except: bool) {
        let name = if except {
            self.data.drop_cascade_key(t, "OpDropAllExcept")
        } else {
            Self::drop_cascade_name(&self.data, t)
        };
        let file = self.data.def(t).position().file;
        let mut vars = Function::new(&name, file.as_str());
        // The declaration's own answer, so the body and the signature cannot disagree about
        // what `self` is — a collection's cascade takes the collection (D-heap-13).
        let self_tp = self.cascade_self_type(t);
        let self_var = vars.add_variable(VarName::written("self"), &self_tp, &mut self.lexer);
        vars.become_argument(self_var);
        vars.defined(self_var);
        let path = except.then(|| {
            let mut arg = |n: &str| {
                let v = vars.add_variable(VarName::written(n), &crate::data::I32, &mut self.lexer);
                vars.become_argument(v);
                vars.defined(v);
                v
            };
            let (skip, depth) = (arg("skip"), arg("depth"));
            // `at` names the one ELEMENT the closure captured (`mk(vs[0])`), by reference: an
            // element walk skips it; a path-only except is handed the null reference.
            let at = vars.add_variable(
                VarName::written("at"),
                &Self::except_at_type(&self.data),
                &mut self.lexer,
            );
            vars.become_argument(at);
            vars.defined(at);
            (skip, depth, at)
        });
        // Build the body with the cascade's OWN table current, so anything `get_val` mints
        // for a field read lands in the function that will hold the code.
        let outer_vars = std::mem::replace(&mut self.vars, vars);
        let outer_context = self.context;
        self.context = c_nr;

        let mut ops: Vec<Value> = Vec::new();
        // D-heap-13 — a COLLECTION's cascade is one walk of `self`: no own hook (a vector
        // type declares none), no fields, and the element read starts from the collection
        // rather than from a field of a record.
        if let Some((elem_tp, ed)) = self.collection_elem_cascade(t) {
            let target = self.data.drop_cascade_nr(ed);
            if target != u32::MAX {
                ops.push(self.drop_elements_loop(&Value::Var(self_var), 0, &elem_tp, target));
            }
            self.finish_drop_cascade(c_nr, ops, outer_vars, outer_context);
            return;
        }
        let own = self.data.drop_hook_nr(t);
        if own != u32::MAX {
            ops.push(Value::Call(own, vec![Value::Var(self_var)]));
        }
        for (n, (off, vec_tp, elem_tp, ed)) in self.cascade_vectors(t).into_iter().enumerate().rev()
        {
            let target = self.data.drop_cascade_nr(ed);
            if target == u32::MAX {
                continue;
            }
            let field = self.get_val(
                &vec_tp,
                false,
                u32::from(off),
                Value::Var(self_var),
                u32::MAX,
            );
            let at = path.map(|(_, _, at)| at);
            let loop_code = self.elements_loop_from(&field, n, &elem_tp, target, Value::Int(0), at);
            let loop_code = self.skip_member(path, off, loop_code);
            ops.push(loop_code);
        }
        let inline = self.cascade_vectors(t).len();
        for (n, (off, _, elem_tp, ed)) in
            self.cascade_shared_vectors(t).into_iter().enumerate().rev()
        {
            let target = self.data.drop_cascade_nr(ed);
            if target == u32::MAX {
                continue;
            }
            let field = self.cl(
                "OpGetDbRef",
                &[Value::Var(self_var), Value::Int(i32::from(off))],
            );
            let live = self.cl("OpConvBoolFromRef", std::slice::from_ref(&field));
            let at = path.map(|(_, _, at)| at);
            let walk =
                self.elements_loop_from(&field, inline + n, &elem_tp, target, Value::Int(0), at);
            let release = self.skip_member(path, off, v_if(live, walk, Value::Null));
            ops.push(release);
        }
        // loft#1601 — a keyed field's records release the generator frames they hold, and
        // only those (`@FR-H-Drop-Not` keeps their hooks out).
        for (off, ktp) in self.cascade_keyed(t).into_iter().rev() {
            let walk = self.data.def_nr(&self.data.keyed_frames_name(&ktp));
            if walk == u32::MAX {
                continue;
            }
            let field = self.get_val(&ktp, false, u32::from(off), Value::Var(self_var), u32::MAX);
            let release = self.skip_member(path, off, Value::Call(walk, vec![field]));
            ops.push(release);
        }
        self.push_field_releases(t, self_var, path, &mut ops);
        self.push_closure_releases(t, self_var, path, &mut ops);

        self.finish_drop_cascade(c_nr, ops, outer_vars, outer_context);
    }

    /// The record a cascade member names: read in line at `off`, or for an out-of-line member
    /// (`@FR-L-OutOfLine`) the child record its number names — null where there is no child,
    /// which the cascade's liveness guard reads as an absent member.
    fn cascade_member(
        &mut self,
        ftype: &Type,
        off: u16,
        self_var: u16,
        out_of_line: bool,
    ) -> Value {
        if out_of_line {
            return self.out_of_line_read(ftype, u32::from(off), Value::Var(self_var));
        }
        self.get_val(ftype, false, u32::from(off), Value::Var(self_var), u32::MAX)
    }

    /// The releases of `t`'s embedded and pointer record fields, last declared first: each
    /// field's cascade, guarded on the field being written — and in an except cascade (`path`),
    /// less the member the path names, through the except of a record it runs through.
    fn push_field_releases(
        &mut self,
        t: u32,
        self_var: u16,
        path: Option<(u16, u16, u16)>,
        ops: &mut Vec<Value>,
    ) {
        // A child of the record's own type is released LAST of the members (`(H-Drop)` runs the
        // record's hook and then its members', in no order among them): the self-call is then
        // the cascade's tail, which `@FR-R-TailSelf` makes a jump, so a list of any length
        // releases with no frame per link.
        let mut fields: Vec<_> = self.cascade_fields(t).into_iter().rev().collect();
        fields.sort_by_key(|(_, _, fd, out_of_line)| *out_of_line && *fd == t);
        for (off, ftype, fd, out_of_line) in fields {
            let target = self.data.drop_cascade_nr(fd);
            if target == u32::MAX {
                continue;
            }
            let field = self.cascade_member(&ftype, off, self_var, out_of_line);
            // Guarded for the same reason the scope-exit call is: the free is null-tolerant
            // and a drop is not, so a field on a record that was never written must not run
            // the author's release against a record that does not exist.
            let live = self.cl("OpConvBoolFromRef", std::slice::from_ref(&field));
            let mut call = Value::Call(target, vec![field.clone()]);
            let pointer =
                matches!(ftype.base(), Type::Reference(_, deps) if deps.is_pointer_marker());
            // `@FR-H-RefHome` — a stored `reference<T>` names a record the holder owns only
            // when it lies in the holder's own store (a literal or call result built there);
            // a record of another store has an owner of its own, whose end releases it, so
            // the holder's end runs none of its hooks (loft#2597).
            // A CLOSURE record's capture is not such a field: the capture it releases is one
            // it owns, in whatever store it adopted (`@FR-L-CapOwn`), so that release stays
            // unconditional.
            if pointer && !self.data.def(t).label().starts_with("__closure_") {
                let elsewhere = self.cl("OpDistinctStore", &[field.clone(), Value::Var(self_var)]);
                call = Value::If(Box::new(elsewhere), Box::new(Value::Null), Box::new(call));
            }
            let mut release = Value::If(
                Box::new(live.clone()),
                Box::new(call),
                Box::new(Value::Null),
            );
            if let Some(path) = path
                && !pointer
            {
                release = self.except_descend(path, (off, fd), field, live, release);
            }
            let release = self.skip_member(path, off, release);
            ops.push(release);
        }
    }

    /// `@FR-L-CapOwn` — the releases a record type's cascade owes for closures: a fn field's
    /// closure record, built in the record's own store, runs its cascade; a closure record
    /// itself releases the stores it adopted — last, after every walk over what they hold,
    /// and by nothing in the store runtime.
    fn push_closure_releases(
        &mut self,
        t: u32,
        self_var: u16,
        path: Option<(u16, u16, u16)>,
        ops: &mut Vec<Value>,
    ) {
        // `@FR-L-CapOwn` — a fn field's closure record, built in this record's store: its
        // cascade releases what it adopted, before the store that holds it goes.
        for (off, record) in self.cascade_fn_fields(t) {
            let target = self.data.drop_cascade_nr(record);
            if target == u32::MAX {
                continue;
            }
            let field = self.cl(
                "OpGetField",
                &[
                    Value::Var(self_var),
                    Value::Int(i32::from(off)),
                    Value::Int(0),
                ],
            );
            let child = self.cl("OpRefFromChildRec", &[field]);
            let live = self.cl("OpConvBoolFromRef", std::slice::from_ref(&child));
            let release = v_if(live, Value::Call(target, vec![child]), Value::Null);
            let release = self.skip_member(path, off, release);
            ops.push(release);
        }
        // `@FR-L-CapOwn` — last, after every walk over what they hold: the stores the record
        // adopted are released by its cascade, and by nothing in the store runtime.
        let kt = self.data.def(t).known_type();
        for (off, held, name) in self.cascade_captures_held(t) {
            let slot = self.cl(
                "OpGetDbRef",
                &[Value::Var(self_var), Value::Int(i32::from(off))],
            );
            let live = self.cl("OpConvBoolFromRef", std::slice::from_ref(&slot));
            let free = self.cl("OpFreeRef", std::slice::from_ref(&slot));
            // loft#1869 — an adopted closure RECORD (a captured fn-ref's) releases what it
            // adopted first: through its own cascade where the lambda is known, and where it is
            // a run-time fact through the d_nr beside it, as a fn-ref local's release is.
            let mut release = vec![];
            if self.data.def(held).label().starts_with("__closure_") {
                let inner = self.data.drop_cascade_nr(held);
                if inner != u32::MAX {
                    release.push(Value::Call(inner, vec![slot.clone()]));
                }
            } else if self.data.def(held).name == crate::parser::vectors::FN_RECORD
                // `<p>__clos`, a captured fn-ref's record, or `<p>__own`, a captured fn-ref
                // PARAMETER's owner slot (@C180): either way `<p>` holds the d_nr.
                && let Some(base) = name
                    .strip_suffix("__clos")
                    .or_else(|| name.strip_suffix("__own"))
                && let a = self.data.attr(t, base)
                && a != usize::MAX
                // A function another file's closure captured is a plain number where that file
                // is not read (`field_fills`): the program's own file writes its release.
                && matches!(self.data.attr_type(t, a).base(), Type::Function(..))
                && let dnr_off = self.database.position(kt, base)
                && dnr_off != u16::MAX
                && self.data.any_closure_drop()
            {
                let fn_tp = self.data.attr_type(t, a);
                let tmp =
                    self.vars
                        .add_variable(VarName::made("__held_fn"), &fn_tp, &mut self.lexer);
                // `@FR-H-FreeTwice` — `__held_fn` only NAMES the slot's record, which this
                // release frees; as a fn-ref local it would take a scope-end release of its own,
                // a second `OpDropFnRef` + `OpFreeRef` of the same record (loft#1869's `rebound`).
                if crate::keys::held_fn_skip_free() {
                    self.vars.set_skip_free(tmp);
                }
                let read_dnr = self.cl(
                    "OpGetInt4",
                    &[Value::Var(self_var), Value::Int(i32::from(dnr_off))],
                );
                let pair = v_block(vec![read_dnr, slot.clone()], fn_tp, "fn_ref_field_read");
                release.push(crate::data::v_set(tmp, pair));
                release.push(self.cl("OpDropFnRef", &[Value::Var(tmp)]));
            }
            release.push(free);
            ops.push(v_if(
                live,
                v_block(release, Type::Void, "release"),
                Value::Null,
            ));
        }
    }

    /// In an except cascade, the release of the embedded record `fd` at offset `off` where the
    /// path runs THROUGH it (`depth > 1`, `skip` inside its bytes): its own except cascade, with
    /// the path below it; `release` elsewhere.  A record without an except cascade owns no
    /// member a path can name, so its release is returned as it is.
    fn except_descend(
        &mut self,
        (skip, depth, elem): (u16, u16, u16),
        (off, fd): (u16, u32),
        field: Value,
        live: Value,
        release: Value,
    ) -> Value {
        let inner = self.data.drop_cascade_except_nr(fd);
        if inner == u32::MAX {
            return release;
        }
        let size = i32::from(self.database.size(self.data.def(fd).known_type()));
        let at = Value::Int(i32::from(off));
        let end = Value::Int(i32::from(off) + size);
        let below = self.cl("OpLtInt", &[Value::Int(1), Value::Var(depth)]);
        let from = self.cl("OpLeInt", &[at.clone(), Value::Var(skip)]);
        let before = self.cl("OpLtInt", &[Value::Var(skip), end]);
        let within = v_if(
            below,
            v_if(from, before, Value::Boolean(false)),
            Value::Boolean(false),
        );
        let rest = self.cl("OpMinInt", &[Value::Var(skip), at]);
        let up = self.cl("OpMinInt", &[Value::Var(depth), Value::Int(1)]);
        let part = v_if(
            live,
            Value::Call(inner, vec![field, rest, up, Value::Var(elem)]),
            Value::Null,
        );
        v_if(within, part, release)
    }

    /// In an except cascade (`path` holds its `skip` and `depth` arguments), the release of the
    /// member at offset `off` runs unless the path names that member: one level down
    /// (`depth == 1`) at that offset.  Without a path the release is returned as it is.
    fn skip_member(&mut self, path: Option<(u16, u16, u16)>, off: u16, release: Value) -> Value {
        let Some((skip, depth, _)) = path else {
            return release;
        };
        let level = self.cl("OpEqInt", &[Value::Var(depth), Value::Int(1)]);
        let at = self.cl("OpEqInt", &[Value::Var(skip), Value::Int(i32::from(off))]);
        v_if(v_if(level, at, Value::Boolean(false)), Value::Null, release)
    }

    /// Install a cascade's built body and restore the parser's table — the tail both shapes
    /// of [`Self::fill_drop_cascade`] end with (a record's, and a collection's).
    fn finish_drop_cascade(
        &mut self,
        c_nr: u32,
        ops: Vec<Value>,
        outer_vars: Function,
        outer_context: u32,
    ) {
        let body = v_block(ops, Type::Void, "drop_cascade");
        let built = std::mem::replace(&mut self.vars, outer_vars);
        self.context = outer_context;
        self.data.bodies[c_nr as usize].code = body;
        self.data.set_body(c_nr, built);
        self.data.def_used(c_nr);
    }
}

/// Visit every variable index a constant's initialiser carries, in place.
///
/// Returns `false` on the first node whose variable numbering this walker cannot
/// account for.  A caller re-pointing a pasted constant onto a fresh buffer has to
/// rewrite ALL of the numbering or none of it — a half-rewritten block would read one
/// buffer and write another.  The `match` is exhaustive on purpose: a new IR variant
/// that carries a variable makes this fail to compile rather than silently paste
/// numbering that is only valid where it was parsed.
pub(crate) fn visit_constant_vars(val: &mut Value, f: &mut dyn FnMut(&mut u16)) -> bool {
    match val {
        // The two forms that name a variable a constant's initialiser owns.
        Value::Var(v) => {
            f(v);
            true
        }
        Value::Set(v, inner) => {
            f(v);
            visit_constant_vars(inner, f)
        }

        // No variable of their own — recurse.  The `u16` on `Break`/`Continue` is a
        // loop level, not a variable, so it is left alone.
        Value::Span(b) => visit_constant_vars(&mut b.1, f),
        Value::Call(_, args) | Value::Insert(args) | Value::Tuple(args) | Value::Parallel(args) => {
            args.iter_mut().all(|a| visit_constant_vars(a, f))
        }
        Value::Block(bl) | Value::Loop(bl) => {
            bl.operators.iter_mut().all(|o| visit_constant_vars(o, f))
        }
        Value::Return(b) | Value::Drop(b) | Value::Yield(b) => visit_constant_vars(b, f),
        Value::If(c, t, e) => {
            visit_constant_vars(c, f) && visit_constant_vars(t, f) && visit_constant_vars(e, f)
        }
        Value::Null
        | Value::Line(_)
        | Value::Int(_)
        | Value::Enum(..)
        | Value::Boolean(_)
        | Value::Float(_)
        | Value::Long(_)
        | Value::Single(_)
        | Value::Text(_)
        | Value::Break(_)
        | Value::Continue(_)
        | Value::RawExpr(_) => true,

        // These carry a variable too, in a form no constant initialiser takes.  Refuse
        // rather than guess at the rewrite.
        Value::CallRef(..)
        | Value::Iter(..)
        | Value::Keys(_)
        | Value::TupleGet(..)
        | Value::TuplePut(..)
        | Value::FnRef(..)
        | Value::FnRefDnr(_) => false,
    }
}

/// @PLN196 step 9 — one `upgrade(from: Release, old: O, item: T)` routine
/// ([`Parser::upgrade_routine_defs`]).
#[derive(Clone, Copy, Debug)]
pub struct UpgradeRoutineDef {
    /// The routine.
    pub routine: u32,
    /// The stdlib `Release` struct.
    pub version: u32,
    /// `O`: the stored fields it reads.
    pub old: u32,
    /// `T`: the record type it converts.
    pub item: u32,
}

/// Where a stored default is replayed, which is what decides the variables it may name.
///
/// A default is always lowered in one frame and replayed in another, so the two sites
/// differ only in which names survive the crossing — and that is exactly what
/// [`default_replayable_in_place`] has to be told.
#[derive(Clone, Copy)]
pub(crate) enum DefaultSite {
    /// A struct field, replayed by `object_init` inside whatever function builds the
    /// record.  It rewrites `Var(0)` to that record and re-homes the block it builds by
    /// hand, so `Var(0)` survives — but only when the default actually read `$`, since
    /// `Var(0)` is also the first work-ref the struct's empty table hands out.
    Field {
        reads_record: bool,
        /// The field's declared type is a struct or a struct enum, so a default that BUILDS rather than
        /// calls or names is a nested struct literal — and its field writes carry the
        /// NESTED struct's offsets, which `object_init`'s `Var(0)` rewrite then applies
        /// to the record (`@FR-F-Default-Field`).  Read from the declared TYPE, not from the IR:
        /// the shape differs between passes — pass 1 has an offset-less `Insert`, pass 2
        /// an `Object` block — and the verdict may not, because a function that first
        /// appears in pass 2 is exactly what H5 rejects.
        struct_typed: bool,
    },
    /// A function parameter, replayed at every CALL site by `add_defaults`, which
    /// transplants `Var(i)` for each EARLIER parameter `i` into the caller's actual
    /// argument (`substitute_param_refs`).  So those indices survive and nothing else
    /// does — including `Var(count)`, the destination the default was parsed against.
    Parameter { count: u16 },
}

/// `@FR-F-Default`, `@FR-F-Default-Field` — can this default be replayed at its replay site
/// AS IT STANDS?
///
/// A default is lowered in a context that has no frame of its own (a struct, or a
/// signature) and replayed in one that does (a construction site, or a call site).  So
/// the question is what variables the default names, and whether the replay site can
/// give each of them a meaning — see [`DefaultSite`] for the two answers.  For a field:
///
/// * a literal (`= 7`, `= "hi"`, `= []`) names no variable at all — always replayable;
/// * `reads_record` says the default read `$`, which IS `Var(0)` — so `= $.x + 1` is
///   replayable, and that is the only thing `Var(0)` may legitimately be;
/// * an `Object` block builds the nested struct IN PLACE through `Var(0)`, so pointing it
///   at the record is exactly right — that is how `= P { px: 1, py: 2 }` works;
/// * an `EnumUnitLit` block is re-homed to a fresh work-ref by `object_init`;
/// * either build standing INSIDE a call (`= P { n: 3 }.n`, `= sum([1, 2])`) is not the
///   field's value, so the record is no place for it: it wants a temporary of its own;
/// * anything else naming a variable wanted its OWN temporary, and the struct's table is
///   discarded before replay, so the index resolves against the construction site's
///   locals.  `= "a" + "b"` used the record as a text buffer (`OpClearText` on the
///   struct — a SIGSEGV), `= [1, 2]` re-allocated it mid-construction (a hang), and
///   `= mk()` handed the callee the RECORD as its return buffer (a hang) — that last one
///   survived an earlier index-based check, because a call's return buffer is the FIRST
///   work-ref the struct's empty table hands out and so lands on `Var(0)`, the very index
///   that check read as "the record, therefore safe".
///
/// A PARAMETER's replay site is a call, which re-homes nothing: the only names it can
/// give a meaning to are the earlier parameters, so a `Block` of any kind and the
/// statement sequence a collection literal builds (`Insert`) both have to move.  That is
/// what `= []` needs — an empty `Insert` names no variable, but it is a build-into-a-
/// destination, not a value, and a call site has no destination to build into.
///
/// Which is why this is a WHITELIST and returns `false` for anything it does not
/// recognise: an unrecognised shape gets lowered into a function of its own, which is
/// always sound, where guessing it replayable is silent corruption.  The match is
/// exhaustive on purpose — a new IR variant has to be classified here rather than
/// inheriting whichever answer happened to be the fallback.
pub(crate) fn default_replayable_in_place(value: &crate::data::Value, site: DefaultSite) -> bool {
    use crate::data::Value;
    let every = |vs: &[Value]| vs.iter().all(|v| default_replayable_in_place(v, site));
    // A value a call or a test reads: one that is BUILT there has no place in the field.
    // (A variant pass 1 knows no row of may be a record pass 2 builds: `osh(Dot)`.)
    let operand = |v: &Value| {
        let built = match v.unspan() {
            Value::Block(b) => b.name != crate::parser::Parser::TV_FIELD,
            Value::Insert(_) | Value::Enum(_, u16::MAX) => true,
            _ => false,
        };
        !built && default_replayable_in_place(v, site)
    };
    // Is this index a name the replay site can still give a meaning to?
    let legit = |v: u16| match site {
        DefaultSite::Field { reads_record, .. } => v == 0 && reads_record,
        DefaultSite::Parameter { count } => v < count,
    };
    let is_field = matches!(site, DefaultSite::Field { .. });
    // `@FR-F-Default-Field` — a nested struct literal builds THROUGH the record, at the nested
    // struct's own offsets: `A { x, p: P = P { … } }` wrote `px` over `x`, and with `p`
    // first the writes landed right but the supplied sibling was lost.  Hoisting is what
    // gets the offsets right, because then the CALLER writes the field and applies its
    // own `pos + fld`.  Both build shapes are refused for a struct-typed field, so the
    // two passes agree.
    let builds_struct = matches!(
        site,
        DefaultSite::Field {
            struct_typed: true,
            ..
        }
    );
    match value.unspan() {
        // A generic struct's field read, deferred to each instance (@PLN165,
        // `Parser::TV_FIELD`): a pure read of its receiver, as the call it becomes.
        Value::Block(b) if b.name == crate::parser::Parser::TV_FIELD => every(&b.operators),
        // The block `object_init` re-homes by hand — `EnumUnitLit` goes to a fresh
        // work-ref, so it never writes through the record at all.
        Value::Block(b) => {
            is_field && (b.name == "EnumUnitLit" || (b.name == "Object" && !builds_struct))
        }

        Value::Var(v) => legit(*v),
        Value::Set(v, inner) => legit(*v) && default_replayable_in_place(inner, site),

        // Operands carry the variables; the callee/branch structure itself carries none.
        Value::Call(_, args) => args.iter().all(operand),
        // A statement sequence writes into a destination this frame owns — which a
        // construction site supplies (the record) and a call site does not.
        Value::Insert(items) => is_field && !builds_struct && every(items),
        Value::Tuple(items) | Value::Parallel(items) => every(items),
        Value::If(c, t, e) => {
            operand(c)
                && default_replayable_in_place(t, site)
                && default_replayable_in_place(e, site)
        }
        Value::Return(b) | Value::Drop(b) | Value::Yield(b) => default_replayable_in_place(b, site),

        // Literals name nothing.
        Value::Null
        | Value::Line(_)
        | Value::Int(_)
        | Value::Enum(..)
        | Value::Boolean(_)
        | Value::Float(_)
        | Value::Long(_)
        | Value::Single(_)
        | Value::Text(_)
        | Value::Break(_)
        | Value::Continue(_)
        | Value::RawExpr(_) => true,

        // Each names a variable in a form whose meaning cannot be recovered here, or is
        // not something a default is built from at all.  Lower it into its own function.
        Value::Loop(_)
        | Value::CallRef(..)
        | Value::Iter(..)
        | Value::Keys(_)
        | Value::TupleGet(..)
        | Value::TuplePut(..)
        | Value::FnRef(..)
        | Value::FnRefDnr(_) => false,

        // `unspan` above already peeled the outer wrapper; peel any nested one too.
        Value::Span(b) => default_replayable_in_place(&b.1, site),
    }
}

impl Parser {
    /// A lifetime-bearing tuple return, boxed as the synthetic `__tuple<…>` record.
    ///
    /// The one rule for a declared `-> (a, b)` whose elements carry a lifetime concern — a
    /// text, a record, a collection: the function returns the synthetic struct loft already
    /// registers for stored tuples, so the whole `ref_return` / `text_return` delivery
    /// machinery applies and every element is COPIED out.  A pure-value tuple keeps Rust's
    /// tuple ABI (`has_lifetime_concern` says no for it) and is returned unchanged.
    ///
    /// Named functions took this at their declaration; a LAMBDA declared the same way did
    /// not, so its tail `(q.items, q.nm)` was handed up as the bare tuple its arms yield —
    /// the vector element a view of the argument's field, and the caller's bind aliased it
    /// while the named twin copied (loft#1349, @FR-F-Ret).  Both lambda forms now box
    /// through this, at the same point on both passes.
    /// `@FR-T-Ref-Rep`, `@FR-B-RefType-Return` — the declared type of a `-> &(…)` return: the
    /// `__tuple<…>` RECORD the call names, whatever its members, as `q = &h.p` links one.
    /// [`Self::boxed_tuple_return`] boxes a BY-VALUE tuple return only when a member has a
    /// lifetime to keep, and asked for a place it left an all-scalar tuple a bare stack tuple,
    /// so `fn pair(h: Holder) -> &(integer, integer) { h.p }` named no place and was refused
    /// (@PLN236 P2-G3).  A tuple the record cannot lay out (`ref_tuple_is_record`) keeps the
    /// by-value form and its refusal; `LOFT_NO_TUPLE_PLACE_RETURN=1` boxes as a value again.
    pub(crate) fn place_tuple_return(&mut self, result: Type) -> Type {
        // `.base()`: a tuple has no `τ?` (`@FR-T-Absent`), so the peel changes nothing it can
        // meet; it keeps the shape question asked as `@FR-N-Shape` asks every one.
        let Type::Tuple(elems) = result.base() else {
            return result;
        };
        if crate::env_once!(std::env::var_os("LOFT_NO_TUPLE_PLACE_RETURN").is_some())
            || !crate::data::ref_tuple_is_record(elems)
        {
            return self.boxed_tuple_return(result);
        }
        let elems = elems.clone();
        let d = self.data.tuple_def(&mut self.lexer, &elems);
        if d == u32::MAX {
            return result;
        }
        Type::Reference(d, crate::data::Deps::none())
    }

    pub(crate) fn boxed_tuple_return(&mut self, result: Type) -> Type {
        let Type::Tuple(elems) = &result else {
            return result;
        };
        if !elems.iter().any(crate::data::has_lifetime_concern) {
            return result;
        }
        let elems = elems.clone();
        let synthetic_d_nr = self.data.tuple_def(&mut self.lexer, &elems);
        // No record while a member is unresolved (`Data::tuple_def`).  The return stays the
        // tuple it was declared as, which is what the between-passes check reads: a member
        // declared later in the file is refused there with its cure, an undefined one is
        // reported as undefined.  Boxed as `Reference(u32::MAX)` it reached neither, and the
        // first read of the result dereferenced no definition — an internal compiler error.
        if synthetic_d_nr == u32::MAX {
            return result;
        }
        Type::Reference(synthetic_d_nr, crate::data::Deps::none())
    }
}

/// One variable a generic header declares ([`Parser::parse_type_var_header`]).
pub(crate) struct HeaderVar {
    /// The spelling the source wrote.
    pub(crate) name: String,
    /// The interface names bounding it, unresolved.
    pub(crate) bounds: Vec<String>,
    /// Where it is written.
    pub(crate) at: crate::lexer::Position,
}

/// Which of the two hooks the compiler calls on its own a cascade serves: `OpDrop` at a
/// structure's death, `OpCopy` on the new structure a copy makes (`@FR-H-Copy-Lease`).  The
/// member walks are shared; only what they ask of a member differs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hook {
    Drop,
    Copy,
}
